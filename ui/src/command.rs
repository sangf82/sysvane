//! The command pipe: one connection for as long as the core session lasts, written by one thread,
//! so the core reads commands in the order pages sent them. No open or write waits forever.

use crate::i18n::{t, tf};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use sysvane_wire::{Command, MAX_COMMAND_BYTES};
use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_BUSY, GetLastError, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, WriteFile};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// The longest one open or one write may take, and the longest a command waits for its turn.
const LIMIT: Duration = Duration::from_secs(3);
const WAITING: usize = 32;

pub type Reply = async_channel::Receiver<Result<(), String>>;

enum Job {
    Write {
        session: u64,
        line: Vec<u8>,
        queued: Instant,
        reply: async_channel::Sender<Result<(), String>>,
    },
    /// Drop the connection of a session that ended.
    Close,
}

pub struct Commands {
    jobs: mpsc::SyncSender<Job>,
    session: Arc<AtomicU64>,
}

impl Commands {
    pub fn start(pipe: impl Into<String>) -> Self {
        Self::with_limit(pipe.into(), LIMIT)
    }

    fn with_limit(pipe: String, limit: Duration) -> Self {
        let (jobs, rx) = mpsc::sync_channel(WAITING);
        let session = Arc::new(AtomicU64::new(0));
        let current = session.clone();
        std::thread::spawn(move || write_jobs(&pipe, limit, &current, rx));
        Self { jobs, session }
    }

    pub fn queue(&self, command: &Command) -> Result<Reply, String> {
        let mut line = serde_json::to_vec(command).map_err(|e| e.to_string())?;
        if line.len() > MAX_COMMAND_BYTES {
            return Err(tf(
                "The command is over {n} bytes.",
                &[("n", &MAX_COMMAND_BYTES.to_string())],
            ));
        }
        line.push(b'\n');
        let (reply, result) = async_channel::bounded(1);
        self.jobs
            .try_send(Job::Write {
                session: self.session.load(Ordering::SeqCst),
                line,
                queued: Instant::now(),
                reply,
            })
            .map_err(|_| t("Too many commands are waiting.").to_string())?;
        Ok(result)
    }

    /// The core is gone or changed: what is still waiting is refused, never sent to the next one.
    pub fn end_session(&self) {
        self.session.fetch_add(1, Ordering::SeqCst);
        // If the queue is full, its first stale job closes the connection instead.
        let _ = self.jobs.try_send(Job::Close);
    }
}

fn write_jobs(pipe: &str, limit: Duration, session: &AtomicU64, jobs: mpsc::Receiver<Job>) {
    let mut open: Option<(u64, File)> = None;
    for job in jobs {
        let now = session.load(Ordering::SeqCst);
        if open.as_ref().is_some_and(|(s, _)| *s != now) {
            open = None;
        }
        let Job::Write {
            session: of,
            line,
            queued,
            reply,
        } = job
        else {
            continue;
        };
        let changed = t("The core connection changed; the command was not sent.");
        let result = (|| {
            if of != now {
                return Err(changed.to_string());
            }
            if queued.elapsed() > limit {
                return Err(t("The core is not taking commands.").to_string());
            }
            if open.is_none() {
                let alive = || session.load(Ordering::SeqCst) == of;
                match connect(pipe, limit, &alive) {
                    Ok(file) => open = Some((now, file)),
                    Err(_) if !alive() => return Err(changed.to_string()),
                    Err(e) => return Err(describe(e)),
                }
            }
            // Opening may have waited; the session is checked again right before writing.
            if session.load(Ordering::SeqCst) != of {
                return Err(changed.to_string());
            }
            let Some((_, file)) = open.as_ref() else {
                return Err(changed.to_string());
            };
            write(file, &line, limit).map_err(describe)
        })();
        if result.is_err() {
            open = None;
        }
        let _ = reply.try_send(result);
    }
}

fn describe(e: io::Error) -> String {
    tf(
        "The command did not reach the core: {why}",
        &[("why", &e.to_string())],
    )
}

/// Gives up at the deadline, or as soon as `alive` says the session ended.
fn connect(pipe: &str, limit: Duration, alive: &dyn Fn() -> bool) -> io::Result<File> {
    let name: Vec<u16> = std::ffi::OsStr::new(pipe)
        .encode_wide()
        .chain([0])
        .collect();
    let deadline = Instant::now() + limit;
    loop {
        let opened = OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(pipe);
        match opened {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() || !alive() {
                    return Err(e);
                }
                // SAFETY: `name` is NUL-terminated.
                unsafe { WaitNamedPipeW(name.as_ptr(), (left.as_millis() as u32).clamp(1, 100)) };
            }
            other => return other,
        }
    }
}

/// One overlapped write, cancelled when the core does not take it in time.
fn write(file: &File, line: &[u8], limit: Duration) -> io::Result<()> {
    // SAFETY: plain FFI; a null handle is checked before it is owned.
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh event handle, closed once by the owner.
    let _owner = unsafe { OwnedHandle::from_raw_handle(event.cast()) };
    let handle = file.as_raw_handle().cast();
    // SAFETY: all zeroes is a valid OVERLAPPED.
    let mut pending: OVERLAPPED = unsafe { std::mem::zeroed() };
    pending.hEvent = event;
    let mut written = 0;
    // SAFETY: `line` and `pending` outlive the operation: every path below waits until the
    // kernel is done with them (`GetOverlappedResult` with `bWait`).
    unsafe {
        let ok = WriteFile(
            handle,
            line.as_ptr(),
            line.len() as u32,
            std::ptr::null_mut(),
            &mut pending,
        );
        if ok == 0 && GetLastError() != ERROR_IO_PENDING {
            return Err(io::Error::last_os_error());
        }
        // Done at once when `ok`; otherwise wait for it, and cancel a late one.
        let late = ok == 0 && WaitForSingleObject(event, limit.as_millis() as u32) != WAIT_OBJECT_0;
        if late {
            CancelIoEx(handle, &pending);
        }
        if GetOverlappedResult(handle, &pending, &mut written, 1) == 0 {
            let error = io::Error::last_os_error();
            return Err(if late {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    t("the core did not take it in time"),
                )
            } else {
                error
            });
        }
    }
    if written as usize == line.len() {
        Ok(())
    } else {
        Err(io::ErrorKind::WriteZero.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use sysvane_wire::{ControlId, ControlValue, DeviceId, PROTOCOL};
    use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_INBOUND;
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    /// A pipe server of this test. `buffer` 0 makes a write wait until the server reads.
    fn server(name: &str, buffer: u32) -> impl FnOnce() -> File + use<> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated; the handle is checked and then owned by the File.
        let (handle, file) = unsafe {
            let handle = CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                0,
                buffer,
                0,
                std::ptr::null(),
            );
            assert!(handle != INVALID_HANDLE_VALUE);
            (handle, File::from_raw_handle(handle.cast()))
        };
        let handle = handle as usize;
        move || {
            // SAFETY: the handle lives in `file`, which this closure holds.
            let ok = unsafe { ConnectNamedPipe(handle as _, std::ptr::null_mut()) } != 0
                // SAFETY: reads thread-local error state.
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            assert!(ok);
            file
        }
    }

    fn name(test: &str) -> String {
        format!(r"\\.\pipe\sysvane-gpui-{test}-{}", std::process::id())
    }

    fn command(text: &str) -> Command {
        Command {
            protocol: PROTOCOL,
            device: DeviceId::Fake,
            control: ControlId::Level,
            value: ControlValue::Text(text.into()),
        }
    }

    fn answer(reply: Result<Reply, String>) -> Result<(), String> {
        reply.unwrap().recv_blocking().unwrap()
    }

    #[test]
    fn commands_share_one_connection_in_order() {
        let pipe = name("order");
        let accept = server(&pipe, 4096);
        let read = std::thread::spawn(move || {
            let mut lines = BufReader::new(accept()).lines();
            [lines.next(), lines.next()].map(|l| l.unwrap().unwrap())
        });
        let commands = Commands::with_limit(pipe, LIMIT);
        assert_eq!(answer(commands.queue(&command("a"))), Ok(()));
        assert_eq!(answer(commands.queue(&command("b"))), Ok(()));
        let got = read
            .join()
            .unwrap()
            .map(|l| serde_json::from_str::<Command>(&l).unwrap());
        assert_eq!(got, [command("a"), command("b")]);
    }

    #[test]
    fn a_long_command_is_refused_before_it_is_queued() {
        let commands = Commands::start(r"\\.\pipe\sysvane-test-no-such-pipe");
        let long = "x".repeat(MAX_COMMAND_BYTES);
        assert!(
            commands
                .queue(&command(&long))
                .unwrap_err()
                .contains("bytes")
        );
    }

    #[test]
    fn a_hung_core_times_out_and_never_wedges_the_writer() {
        let pipe = name("hung");
        let accept = server(&pipe, 0);
        let hung = std::thread::spawn(accept);
        let commands = Commands::with_limit(pipe, Duration::from_millis(300));
        let started = Instant::now();
        let first = commands.queue(&command("a"));
        // Let the first write get under way before the session ends.
        std::thread::sleep(Duration::from_millis(100));
        let waiting = commands.queue(&command("b"));
        commands.end_session();
        assert!(answer(first).unwrap_err().contains("in time"));
        // Queued for the old session: refused, not sent to whatever comes next.
        assert!(answer(waiting).unwrap_err().contains("connection changed"));
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(hung.join().unwrap());

        let accept = server(&name("hung"), 4096);
        let read = std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(accept()).read_line(&mut line).unwrap();
            line
        });
        assert_eq!(answer(commands.queue(&command("c"))), Ok(()));
        assert!(read.join().unwrap().contains(r#""c""#));
    }

    #[test]
    fn a_busy_pipe_is_given_up_at_the_limit_or_when_the_session_ends() {
        let pipe = name("busy");
        let wide: Vec<u16> = pipe.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is NUL-terminated; the handle is checked and then owned by the File.
        let _server = unsafe {
            let handle = CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_INBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                0,
                0,
                0,
                std::ptr::null(),
            );
            assert!(handle != INVALID_HANDLE_VALUE);
            File::from_raw_handle(handle.cast())
        };
        // Takes the only instance.
        let _first = OpenOptions::new().write(true).open(&pipe).unwrap();
        let limit = Duration::from_millis(300);
        let commands = Commands::with_limit(pipe.clone(), limit);
        let started = Instant::now();
        assert!(
            answer(commands.queue(&command("a")))
                .unwrap_err()
                .contains("did not reach")
        );
        assert!(started.elapsed() >= limit);

        let commands = Commands::with_limit(pipe, Duration::from_secs(30));
        let waiting = commands.queue(&command("b"));
        std::thread::sleep(Duration::from_millis(100));
        commands.end_session();
        assert!(answer(waiting).unwrap_err().contains("connection changed"));
    }
}
