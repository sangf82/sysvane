//! Talks to the core from a terminal, to test the core without building a UI.

mod render;
mod send;
mod start;

use std::fs::File;
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;
use sysvane_wire::{PROTOCOL, Snapshot};

const USAGE: &str = "\
Usage: sysvane <command>

  start    Start the core as administrator (asks through UAC)
  status   Show one snapshot and exit (1 when the core cannot be read)
  watch    Show every snapshot until Ctrl+C; waits for a core that is not running

  scan [device]
           Look for monitors again, or `lcd` themes, or `rgb` lights and profiles
  set <device> <control> <value>
           Change one thing and say what the core reports after it. Names are as in
           status: sysvane set monitor:0 brightness 60
           Quote a value with commas or spaces: sysvane set rgb rgb_all \"static,3ECF8E,100\"

  --json   With status and watch: print snapshots as the core sent them, one per line";

/// Longer than any real snapshot, which is well under 1 MiB.
const MAX_LINE: u64 = 8 << 20;
/// The core samples once a second; a longer silence means it hangs.
const SILENCE: Duration = Duration::from_secs(10);
/// The core starts sampling when a client connects: rates and the GPU worker need a few ticks.
const WARM_UP: usize = 4;
const ERROR_PIPE_BUSY: i32 = 231;

#[derive(Debug, PartialEq)]
enum Mode {
    Start,
    Status { json: bool },
    Watch { json: bool },
    Set([String; 3]),
}

fn parse_args(args: &[String]) -> Option<Mode> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let set = |d: &str, c: &str, v: &str| Mode::Set([d.into(), c.into(), v.into()]);
    Some(match args[..] {
        ["start"] => Mode::Start,
        ["status"] => Mode::Status { json: false },
        ["watch"] => Mode::Watch { json: false },
        ["status", "--json"] | ["--json", "status"] => Mode::Status { json: true },
        ["watch", "--json"] | ["--json", "watch"] => Mode::Watch { json: true },
        ["scan"] => set("core", "scan", "true"),
        ["scan", device] => set(device, "scan", "true"),
        ["set", device, control, value] => set(device, control, value),
        _ => return None,
    })
}

/// Reads the protocol first: a core of another version may send a shape this build cannot parse.
fn parse(line: &str) -> Result<Snapshot, String> {
    let bad = |e: serde_json::Error| format!("unreadable snapshot: {e}");
    let value: serde_json::Value = serde_json::from_str(line).map_err(bad)?;
    match value["protocol"].as_u64() {
        Some(p) if p == u64::from(PROTOCOL) => serde_json::from_value(value).map_err(bad),
        Some(p) => Err(format!(
            "the core speaks protocol {p}, this CLI speaks {PROTOCOL}"
        )),
        None => Err("unreadable snapshot: no protocol number".into()),
    }
}

/// Lines from the pipe, read on a thread so a silent core cannot hang the caller.
fn connect(pipe: &str) -> Result<mpsc::Receiver<Result<String, String>>, String> {
    let mut tries = 0;
    let file = loop {
        match File::open(pipe) {
            Ok(file) => break file,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err("the core is not running; start it with: sysvane start".into());
            }
            Err(e) => return Err(format!("cannot open the core's pipe: {e}")),
        }
    };
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut reader = BufReader::new(file);
        loop {
            let mut line = String::new();
            let read = match reader.by_ref().take(MAX_LINE).read_line(&mut line) {
                Ok(0) => return,
                Ok(_) if !line.ends_with('\n') => Err("the core sent an incomplete line".into()),
                Ok(_) => Ok(line),
                Err(e) => Err(format!("cannot read the core's pipe: {e}")),
            };
            let end = read.is_err();
            if tx.send(read).is_err() || end {
                return;
            }
        }
    });
    Ok(rx)
}

fn next(rx: &mpsc::Receiver<Result<String, String>>) -> Result<String, String> {
    rx.recv_timeout(SILENCE).map_err(|e| match e {
        mpsc::RecvTimeoutError::Timeout => {
            format!("the core sent nothing for {} s", SILENCE.as_secs())
        }
        mpsc::RecvTimeoutError::Disconnected => "the core closed the connection".into(),
    })?
}

/// Exits quietly when the reader of our output is gone, as in `sysvane watch | head`.
fn print(text: &str) {
    let mut out = io::stdout().lock();
    if out
        .write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .is_err()
    {
        std::process::exit(0);
    }
}

fn show(line: &str, json: bool, clear: bool) -> Result<(), String> {
    let snapshot = parse(line)?;
    if json {
        print(line);
    } else {
        let home = if clear { "\x1b[H\x1b[J" } else { "" };
        print(&format!("{home}{}\n", render::text(&snapshot)));
    }
    Ok(())
}

fn status(pipe: &str, json: bool) -> Result<(), String> {
    let rx = connect(pipe)?;
    let mut line = next(&rx)?;
    for _ in 1..WARM_UP {
        parse(&line)?;
        line = next(&rx)?;
    }
    show(&line, json, false)
}

fn watch(pipe: &str, json: bool) -> ! {
    let clear = !json && io::stdout().is_terminal();
    let mut told = String::new();
    loop {
        let end = connect(pipe).and_then(|rx| {
            loop {
                show(&next(&rx)?, json, clear)?;
                told.clear();
            }
        });
        // `end` is always an error; the same one is told once, not every second.
        if let Err::<(), _>(why) = end
            && why != told
        {
            eprintln!("{why}; trying again");
            told = why;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(
        args.first().map(String::as_str),
        Some("help" | "--help" | "-h")
    ) {
        print(&format!("{USAGE}\n"));
        return ExitCode::SUCCESS;
    }
    let Some(mode) = parse_args(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let (pipe, command_pipe) = sysvane_wire::ui_pipes();
    let tell = |told: String| print(&format!("{told}\n"));
    let done = match mode {
        Mode::Start => start::start(&pipe).map(tell),
        Mode::Status { json } => status(&pipe, json),
        Mode::Watch { json } => watch(&pipe, json),
        Mode::Set([device, control, value]) => {
            send::set(&pipe, &command_pipe, &device, &control, &value).map(tell)
        }
    };
    if let Err(why) = done {
        eprintln!("{why}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Option<Mode> {
        parse_args(
            &line
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn only_known_arguments_are_taken() {
        assert_eq!(args("start"), Some(Mode::Start));
        assert_eq!(args("status"), Some(Mode::Status { json: false }));
        assert_eq!(args("--json watch"), Some(Mode::Watch { json: true }));
        assert_eq!(args("scan"), args("set core scan true"));
        assert_eq!(args("scan rgb"), args("set rgb scan true"));
        for bad in [
            "",
            "--json",
            "status watch",
            "set lcd enable",
            "status --jsn",
            "start --json",
        ] {
            assert_eq!(args(bad), None, "{bad}");
        }
    }

    #[test]
    fn another_protocol_is_named_even_when_the_shape_changed() {
        let good = serde_json::to_string(&sysvane_wire::sample()).unwrap();
        assert!(parse(&good).is_ok());
        assert!(
            parse(r#"{"protocol":999,"new":1}"#)
                .unwrap_err()
                .contains("999")
        );
        assert!(
            parse(&format!(r#"{{"protocol":{PROTOCOL}}}"#))
                .unwrap_err()
                .contains("unreadable")
        );
        assert!(parse("not json").is_err());
    }
}
