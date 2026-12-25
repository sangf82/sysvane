//! The data pipe: one JSON snapshot per line, read on its own thread. Commands are `command.rs`.

use serde::Deserialize;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::mem::discriminant;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use sysvane_wire::{PROTOCOL, Snapshot};

/// A snapshot line longer than this is not a snapshot; a real one is well under 1 MiB.
const MAX_SNAPSHOT_BYTES: u64 = 8 << 20;
/// Events waiting for the window before the reader stops reading.
const BACKLOG: usize = 16;
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_PIPE_BUSY: i32 = 231;
/// Busy tries, 50 ms apart, before the window is told.
const BUSY_TRIES: u32 = 20;
/// Wait before asking a core of another version again; it samples for as long as the pipe is open.
const MISMATCH_WAIT: Duration = Duration::from_secs(4);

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
#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    space: Condvar,
}

#[derive(Default)]
struct State {
    events: VecDeque<Event>,
    closed: bool,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[derive(Clone)]
pub struct Sender {
    queue: Arc<Queue>,
    wake: async_channel::Sender<()>,
}

pub struct Receiver {
    queue: Arc<Queue>,
    wake: async_channel::Receiver<()>,
}

pub fn mailbox() -> (Sender, Receiver) {
    let queue = Arc::new(Queue::default());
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
    /// False when the window is gone. Sleeps while the queue is full.
    pub fn send(&self, event: Event) -> bool {
        let mut state = self.queue.lock();
        let same = |s: &State| {
            s.events
                .back()
                .is_some_and(|last| discriminant(last) == discriminant(&event))
        };
        while !state.closed && state.events.len() >= BACKLOG && !same(&state) {
            state = self
                .queue
                .space
                .wait(state)
                .unwrap_or_else(|p| p.into_inner());
        }
        if state.closed {
            return false;
        }
        if same(&state) {
            state.events.pop_back();
        }
        state.events.push_back(event);
        drop(state);
        // A full wake channel already means "look at the queue".
        let _ = self.wake.try_send(());
        true
    }
}

impl Receiver {
    pub fn try_recv(&self) -> Option<Event> {
        let event = self.queue.lock().events.pop_front();
        if event.is_some() {
            self.queue.space.notify_all();
        }
        event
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

impl Drop for Receiver {
    fn drop(&mut self) {
        self.queue.lock().closed = true;
        self.queue.space.notify_all();
    }
}

#[derive(PartialEq, Debug)]
enum End {
    Closed,
    /// Another protocol: nothing on this pipe is of any use.
    Mismatch,
    WindowGone,
}

/// Reads until the pipe closes or the core turns out to be of another version.
fn read_lines(reader: &mut impl BufRead, tx: &Sender) -> End {
    let sent = |ok: bool, end: End| if ok { end } else { End::WindowGone };
    let mut line = Vec::new();
    loop {
        line.clear();
        let limit = MAX_SNAPSHOT_BYTES + 1;
        let n = match reader.by_ref().take(limit).read_until(b'\n', &mut line) {
            Ok(n) => n,
            Err(e) => return sent(tx.send(Event::Bad(e.to_string())), End::Closed),
        };
        if n == 0 {
            return End::Closed;
        }
        if line.last() != Some(&b'\n') {
            // Shorter than the limit: a closing core cut the line.
            let ok = n as u64 != limit || tx.send(Event::Bad("a line is over 8 MiB".into()));
            return sent(ok, End::Closed);
        }
        let event = parse(&line);
        let mismatch = matches!(event, Event::Mismatch(_));
        if !tx.send(event) {
            return End::WindowGone;
        }
        if mismatch {
            return End::Mismatch;
        }
    }
}

/// Returns when the window is gone. Starting a missing core is not done here.
/// shortcut: a read blocked on a silent core is only ended by process exit, which is enough while
/// one `Store` lives as long as the app; use `CancelSynchronousIo` if that changes.
pub fn run(pipe: &str, tx: Sender) {
    let (mut absent, mut busy) = (0, 0);
    loop {
        let mut wait = Duration::from_secs(1);
        let event = match File::open(pipe) {
            Ok(file) => {
                (absent, busy) = (0, 0);
                if !tx.send(Event::Up) {
                    return;
                }
                match read_lines(&mut BufReader::new(file), &tx) {
                    End::WindowGone => return,
                    End::Mismatch => wait = MISMATCH_WAIT,
                    End::Closed => {}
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
        std::thread::sleep(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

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
        assert_eq!(read_lines(&mut Cursor::new(input), &tx), End::Closed);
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

    #[test]
    fn a_mismatch_ends_the_connection() {
        let (tx, rx) = mailbox();
        let mut input = b"{\"protocol\":999}\n".to_vec();
        input.extend(good());
        input.push(b'\n');
        assert_eq!(read_lines(&mut Cursor::new(input), &tx), End::Mismatch);
        assert!(matches!(rx.try_recv(), Some(Event::Mismatch(999))));
        assert!(rx.try_recv().is_none());
    }

    #[test]
    fn a_full_queue_waits_until_there_is_room() {
        let (tx, rx) = mailbox();
        for i in 0..BACKLOG {
            tx.send(if i % 2 == 0 { Event::Up } else { Event::Down });
        }
        let blocked = std::thread::spawn(move || tx.send(Event::Busy));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!blocked.is_finished());
        rx.try_recv();
        assert!(blocked.join().unwrap());
    }
}
