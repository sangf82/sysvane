//! The two pipes. Data: one JSON snapshot per line, read on its own thread. Commands: one JSON
//! line per connection, written on another thread. The window never does pipe I/O itself.

use serde::Deserialize;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::mem::discriminant;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use sysvane_wire::{Command, MAX_COMMAND_BYTES, PROTOCOL, Snapshot};

/// A snapshot line longer than this is not a snapshot; a real one is well under 1 MiB.
const MAX_SNAPSHOT_BYTES: u64 = 8 << 20;
/// Events waiting for the window before the reader stops reading.
const BACKLOG: usize = 16;
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_PIPE_BUSY: i32 = 231;
/// Busy tries, 50 ms apart, before the window is told.
const BUSY_TRIES: u32 = 20;

#[derive(Debug)]
pub enum Event {
    /// The data pipe opened.
    Up,
    /// The open pipe closed.
    Down,
    /// There is no pipe to open; the count of tries in a row.
    Absent(u32),
    Busy,
    Denied,
    Snapshot(Box<Snapshot>),
    Mismatch(u32),
    Bad(String),
}

/// A newer core may send a shape this UI cannot parse, so a failed parse still reads the protocol.
pub fn parse(line: &[u8]) -> Event {
    #[derive(Deserialize)]
    struct Head {
        protocol: u32,
    }
    match serde_json::from_slice::<Snapshot>(line) {
        Ok(s) if s.protocol == PROTOCOL => Event::Snapshot(Box::new(s)),
        Ok(s) => Event::Mismatch(s.protocol),
        Err(e) => match serde_json::from_slice::<Head>(line) {
            Ok(h) if h.protocol != PROTOCOL => Event::Mismatch(h.protocol),
            _ => Event::Bad(e.to_string()),
        },
    }
}

/// Bounded queue from the reader to the window. An event replaces the one before it of the same
/// kind, so a slow window gets the newest snapshot and never loses a change of state.
#[derive(Clone)]
pub struct Sender {
    queue: Arc<Mutex<VecDeque<Event>>>,
    wake: async_channel::Sender<()>,
}

pub struct Receiver {
    queue: Arc<Mutex<VecDeque<Event>>>,
    wake: async_channel::Receiver<()>,
}

pub fn mailbox() -> (Sender, Receiver) {
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let (tx, rx) = async_channel::bounded(1);
    (
        Sender {
            queue: queue.clone(),
            wake: tx,
        },
        Receiver { queue, wake: rx },
    )
}

impl Sender {
    /// False when the window is gone.
    pub fn send(&self, event: Event) -> bool {
        let mut event = Some(event);
        while let Some(e) = event.take() {
            if self.wake.is_closed() {
                return false;
            }
            let mut q = self.queue.lock().unwrap_or_else(|p| p.into_inner());
            let same = q
                .back()
                .is_some_and(|last| discriminant(last) == discriminant(&e));
            if same {
                q.pop_back();
            }
            if q.len() < BACKLOG {
                q.push_back(e);
            } else {
                event = Some(e);
                drop(q);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // A full wake channel already means "look at the queue".
        let _ = self.wake.try_send(());
        true
    }
}

impl Receiver {
    pub fn try_recv(&self) -> Option<Event> {
        self.queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
    }

    pub async fn recv(&self) -> Option<Event> {
        loop {
            if let Some(event) = self.try_recv() {
                return Some(event);
            }
            self.wake.recv().await.ok()?;
        }
    }
}

/// Reads until the pipe closes. False when the window is gone.
fn read_lines(reader: &mut impl BufRead, tx: &Sender) -> bool {
    let mut line = Vec::new();
    loop {
        line.clear();
        let limit = MAX_SNAPSHOT_BYTES + 1;
        let n = match reader.by_ref().take(limit).read_until(b'\n', &mut line) {
            Ok(n) => n,
            Err(e) => return tx.send(Event::Bad(e.to_string())),
        };
        if n == 0 {
            return true;
        }
        if line.last() != Some(&b'\n') {
            // Shorter than the limit: a closing core cut the line.
            return n as u64 != limit || tx.send(Event::Bad("a line is over 8 MiB".into()));
        }
        if !tx.send(parse(&line)) {
            return false;
        }
    }
}

/// Returns when the window is gone. Starting a missing core is not done here.
/// shortcut: a read blocked on a silent core is only ended by process exit, which is enough while
/// one `Store` lives as long as the app; use `CancelSynchronousIo` if that changes.
pub fn run(pipe: &str, tx: Sender) {
    let (mut absent, mut busy) = (0, 0);
    loop {
        let event = match File::open(pipe) {
            Ok(file) => {
                (absent, busy) = (0, 0);
                if !tx.send(Event::Up) || !read_lines(&mut BufReader::new(file), &tx) {
                    return;
                }
                Event::Down
            }
            Err(e) => match e.raw_os_error() {
                // Every instance is taken for a moment: the core is there.
                Some(ERROR_PIPE_BUSY) => {
                    busy += 1;
                    std::thread::sleep(Duration::from_millis(50));
                    if busy < BUSY_TRIES {
                        continue;
                    }
                    Event::Busy
                }
                Some(ERROR_ACCESS_DENIED) => Event::Denied,
                _ => {
                    absent += 1;
                    Event::Absent(absent)
                }
            },
        };
        if !tx.send(event) {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

pub type Reply = async_channel::Receiver<Result<(), String>>;

/// One thread writes the commands, so they reach the core in the order pages sent them.
pub struct Commands(mpsc::SyncSender<(Command, async_channel::Sender<Result<(), String>>)>);

impl Commands {
    pub fn start(pipe: &'static str) -> Self {
        let (tx, rx) = mpsc::sync_channel::<(Command, async_channel::Sender<_>)>(32);
        std::thread::spawn(move || {
            for (command, reply) in rx {
                let _ = reply.try_send(write_command(pipe, &command));
            }
        });
        Self(tx)
    }

    pub fn queue(&self, command: Command) -> Result<Reply, String> {
        let (reply, result) = async_channel::bounded(1);
        self.0
            .try_send((command, reply))
            .map_err(|_| "Too many commands are waiting.".to_string())?;
        Ok(result)
    }
}

/// Same wire behaviour as the Tauri app: connect, write one line, close. The core answers in its
/// next snapshot.
fn write_command(pipe: &str, command: &Command) -> Result<(), String> {
    let mut line = serde_json::to_vec(command).map_err(|e| e.to_string())?;
    if line.len() > MAX_COMMAND_BYTES {
        return Err(format!("The command is over {MAX_COMMAND_BYTES} bytes."));
    }
    line.push(b'\n');
    let mut tries = 0;
    let mut file = loop {
        match File::options().write(true).open(pipe) {
            Ok(file) => break file,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < BUSY_TRIES => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(describe(&e)),
        }
    };
    file.write_all(&line).map_err(|e| describe(&e))
}

fn describe(e: &io::Error) -> String {
    format!("The command did not reach the core: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use sysvane_wire::{ControlId, ControlValue, DeviceId};

    fn good() -> Vec<u8> {
        serde_json::to_vec(&sysvane_wire::sample()).unwrap()
    }

    #[test]
    fn lines_are_told_apart() {
        assert!(matches!(parse(&good()), Event::Snapshot(_)));
        // A future shape still reads as a mismatch, not as garbage.
        assert!(matches!(
            parse(br#"{"protocol":999}"#),
            Event::Mismatch(999)
        ));
        assert!(matches!(parse(b"{"), Event::Bad(_)));
        let short = format!(r#"{{"protocol":{PROTOCOL}}}"#);
        assert!(matches!(parse(short.as_bytes()), Event::Bad(_)));
    }

    fn events(input: Vec<u8>) -> Vec<Event> {
        let (tx, rx) = mailbox();
        assert!(read_lines(&mut Cursor::new(input), &tx));
        std::iter::from_fn(|| rx.try_recv()).collect()
    }

    #[test]
    fn a_bad_line_is_reported_and_is_not_the_end() {
        assert!(events(Vec::new()).is_empty(), "EOF is not an error");
        let mut input = b"\xff\xfe\n".to_vec();
        input.extend(good());
        input.push(b'\n');
        let got = events(input);
        assert!(matches!(got[..], [Event::Bad(_), Event::Snapshot(_)]));
    }

    #[test]
    fn an_endless_line_is_bounded() {
        let got = events(vec![b'x'; MAX_SNAPSHOT_BYTES as usize * 2]);
        assert!(matches!(&got[..], [Event::Bad(e)] if e.contains("8 MiB")));
    }

    #[test]
    fn a_slow_window_keeps_every_change_of_state_and_the_newest_snapshot() {
        let (tx, rx) = mailbox();
        let mut newest = sysvane_wire::sample();
        newest.host.uptime_s = 7;
        tx.send(Event::Up);
        tx.send(Event::Snapshot(Box::new(sysvane_wire::sample())));
        tx.send(Event::Snapshot(Box::new(newest)));
        tx.send(Event::Down);
        let got: Vec<_> = std::iter::from_fn(|| rx.try_recv()).collect();
        assert!(matches!(
            &got[..],
            [Event::Up, Event::Snapshot(s), Event::Down] if s.host.uptime_s == 7
        ));
        drop(rx);
        assert!(!tx.send(Event::Up));
    }

    fn command(text: &str) -> Command {
        Command {
            protocol: PROTOCOL,
            device: DeviceId::Rgb,
            control: ControlId::Enable,
            value: ControlValue::Text(text.into()),
        }
    }

    #[test]
    fn a_command_is_one_limited_line() {
        let path = std::env::temp_dir().join(format!("sysvane-gpui-cmd-{}", std::process::id()));
        File::create(&path).unwrap();
        let pipe = path.to_str().unwrap();
        let long = "x".repeat(MAX_COMMAND_BYTES);
        assert!(write_command(pipe, &command(&long)).is_err());
        assert!(std::fs::read(&path).unwrap().is_empty());
        write_command(pipe, &command("a")).unwrap();
        let sent = std::fs::read_to_string(&path).unwrap();
        assert!(sent.ends_with('\n'));
        assert_eq!(
            serde_json::from_str::<Command>(&sent).unwrap(),
            command("a")
        );
        std::fs::remove_file(&path).unwrap();
        assert!(write_command(pipe, &command("a")).is_err());
    }
}
