//! Readings that must not live in the core process run in a child of this exe: NVML leaks about
//! 20 MB it never gives back, and the PawnIO driver can hang. A child of an elevated core is
//! elevated too, so no separate helper is needed. The child writes one JSON line per tick on
//! stdout (`null` when unreadable); the core keeps the newest one and starts the child again if it dies.
//!
//! The fan worker also takes lines on stdin, and leaves by itself when that closes: it may hold the fan
//! chip unlocked, so it is given time to finish before it is killed.

use crate::sensors::latest::Latest;
use crate::system::mode::Mode;
use crate::system::win::hidden;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::Write;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};
use sysvane_wire::TICK;

/// A worker that keeps dying is not started more often than this.
const RESPAWN_EVERY: Duration = Duration::from_secs(10);
/// How long a worker that was told to leave gets before it is killed.
const GRACE: Duration = Duration::from_secs(2);

/// Worker side. Returns when the parent goes away and the pipe breaks.
pub fn run<T: Serialize>(read: impl FnMut() -> Option<T>) {
    run_while(|| true, read);
}

/// `run`, also returning when `go` says no.
pub fn run_while<T: Serialize>(go: impl Fn() -> bool, mut read: impl FnMut() -> Option<T>) {
    let mut out = std::io::stdout();
    while go() {
        let line = serde_json::to_string(&read()).expect("a reading serializes");
        if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
            return;
        }
        std::thread::sleep(TICK);
    }
}

/// Core side. Dropping it kills the worker.
pub struct Worker<T> {
    mode: Mode,
    child: Child,
    started: Instant,
    latest: Latest<T>,
    /// Lines for the child's stdin; dropping it closes the pipe.
    input: Option<SyncSender<String>>,
}

fn spawn<T: Clone + DeserializeOwned + Send + 'static>(
    mode: Mode,
    latest: &Latest<T>,
) -> Option<(Child, Option<SyncSender<String>>)> {
    let listens = mode == Mode::FanWorker;
    let mut child = hidden(std::env::current_exe().ok()?)
        .arg(mode.flag())
        .stdin(if listens {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    let slot = latest.clone();
    std::thread::spawn(move || slot.follow(out, || true));
    let input = child.stdin.take().map(feed);
    Some((child, input))
}

/// Writes on a thread of its own, so a child that stopped reading never blocks the core.
fn feed(mut pipe: ChildStdin) -> SyncSender<String> {
    let (input, lines) = sync_channel::<String>(1);
    std::thread::spawn(move || {
        for line in lines {
            if writeln!(pipe, "{line}").is_err() {
                return;
            }
        }
    });
    input
}

/// Ends a child: one that listens is told by closing its stdin and given `grace` to leave.
fn stop(child: &mut Child, input: Option<SyncSender<String>>, grace: Duration) {
    if input.is_some() {
        drop(input);
        let start = Instant::now();
        while start.elapsed() < grace {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

impl<T: Clone + DeserializeOwned + Send + 'static> Worker<T> {
    pub fn start(mode: Mode) -> Option<Self> {
        let latest = Latest::new();
        let (child, input) = spawn(mode, &latest)?;
        Some(Self {
            mode,
            child,
            started: Instant::now(),
            latest,
            input,
        })
    }

    /// A line for the worker's stdin; dropped when the worker is not taking them.
    pub fn send(&self, line: String) {
        if let Some(input) = &self.input {
            let _ = input.try_send(line);
        }
    }

    /// The newest fresh reading. A worker that died is started again, at most once per `RESPAWN_EVERY`.
    pub fn latest(&mut self) -> Option<T> {
        let died = self.child.try_wait().ok().flatten().is_some();
        if died
            && self.started.elapsed() >= RESPAWN_EVERY
            && let Some((child, input)) = spawn(self.mode, &self.latest)
        {
            crate::system::log::info(&format!(
                "worker {} died; started a new one",
                self.mode.flag()
            ));
            self.child = child;
            self.input = input;
            self.started = Instant::now();
        }
        self.latest.get()
    }
}

impl<T> Drop for Worker<T> {
    fn drop(&mut self) {
        stop(&mut self.child, self.input.take(), GRACE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn child(command: &str) -> (Child, SyncSender<String>) {
        let mut child = hidden("cmd")
            .args(["/c", command])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let input = feed(child.stdin.take().unwrap());
        (child, input)
    }

    #[test]
    fn a_listening_worker_leaves_by_itself_and_one_that_will_not_is_killed() {
        let (mut polite, input) = child("findstr x >nul");
        stop(&mut polite, Some(input), Duration::from_secs(10));
        // 1: findstr found nothing; a kill would say otherwise too, but not this fast and this way.
        assert_eq!(polite.wait().unwrap().code(), Some(1));

        let (mut deaf, input) = child("ping -n 30 127.0.0.1 >nul");
        let start = Instant::now();
        stop(&mut deaf, Some(input), Duration::from_millis(200));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(deaf.try_wait().unwrap().is_some());
    }
}
