//! `sysvane start`: opens the core next to this program with administrator rights, through UAC.

use crate::{connect, next, parse};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null;
use std::time::{Duration, Instant};
use sysvane_wire::CORE_EXE;
use windows_sys::Win32::Foundation::ERROR_CANCELLED;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// The core detects its devices before it opens the pipe.
const START_LIMIT: Duration = Duration::from_secs(20);

pub fn start(pipe: &str) -> Result<String, String> {
    if let Ok(admin) = is_admin(pipe) {
        return if admin {
            Ok("the core is already running, as administrator".into())
        } else {
            Err(
                "the core is already running without administrator rights; quit it from the tray first"
                    .into(),
            )
        };
    }
    let core = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(CORE_EXE);
    if !core.is_file() {
        return Err(format!(
            "{} is missing; build it with: cargo build -p sysvane-core",
            core.display()
        ));
    }
    run_as_admin(&core)?;
    let since = Instant::now();
    loop {
        match is_admin(pipe) {
            Ok(true) => return Ok("the core is running, as administrator".into()),
            Ok(false) => return Err("the core started without administrator rights".into()),
            Err(why) if since.elapsed() > START_LIMIT => {
                return Err(format!(
                    "the core did not answer in {} s: {why}",
                    START_LIMIT.as_secs()
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

fn is_admin(pipe: &str) -> Result<bool, String> {
    Ok(parse(&next(&connect(pipe)?)?)?.host.admin)
}

/// Returns once the person has answered the UAC prompt.
fn run_as_admin(exe: &Path) -> Result<(), String> {
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("runas".as_ref()), wide(exe.as_os_str()));
    // SAFETY: both strings end in NUL and outlive the call; the other pointers may be null.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            null(),
            null(),
            SW_HIDE,
        )
    } as isize;
    // Above 32 is success, by the documentation.
    if code > 32 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
        return Err("administrator rights were refused in the UAC prompt".into());
    }
    Err(format!("cannot start the core: {error}"))
}
