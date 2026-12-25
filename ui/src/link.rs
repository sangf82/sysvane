//! The data pipe: connect, read one JSON snapshot per line, reconnect when the core goes away.
//! It runs on its own thread; the window only receives `Event`s.

use futures::channel::mpsc::UnboundedSender;
use serde::Deserialize;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::time::Duration;
use sysvane_wire::{PIPE_NAME, PROTOCOL, Snapshot};

pub enum Event {
    Up,
    Down,
    Snapshot(Box<Snapshot>),
    Mismatch(u32),
    Bad(String),
}

/// The protocol is checked first: a newer core may send a shape this UI cannot parse.
pub fn parse(line: &str) -> Event {
    #[derive(Deserialize)]
    struct Head {
        protocol: u32,
    }
    match serde_json::from_str::<Head>(line) {
        Ok(h) if h.protocol != PROTOCOL => Event::Mismatch(h.protocol),
        _ => match serde_json::from_str(line) {
            Ok(s) => Event::Snapshot(Box::new(s)),
            Err(e) => Event::Bad(e.to_string()),
        },
    }
}

/// Returns when the window is gone. Starting a missing core is not done here.
pub fn run(tx: UnboundedSender<Event>) {
    loop {
        if let Ok(pipe) = File::open(PIPE_NAME) {
            if tx.unbounded_send(Event::Up).is_err() {
                return;
            }
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                if tx.unbounded_send(parse(&line)).is_err() {
                    return;
                }
            }
        }
        if tx.unbounded_send(Event::Down).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_told_apart() {
        let good = serde_json::to_string(&sysvane_wire::sample()).unwrap();
        assert!(matches!(parse(&good), Event::Snapshot(_)));
        // A future shape still reads as a mismatch, not as garbage.
        assert!(matches!(parse(r#"{"protocol":999}"#), Event::Mismatch(999)));
        assert!(matches!(parse("{"), Event::Bad(_)));
        let short = format!(r#"{{"protocol":{PROTOCOL}}}"#);
        assert!(matches!(parse(&short), Event::Bad(_)));
    }
}
