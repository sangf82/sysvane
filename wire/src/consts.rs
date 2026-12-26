use std::path::PathBuf;
use std::time::Duration;

pub const PIPE_NAME: &str = r"\\.\pipe\sysvane-core";
/// UI to core, one JSON `Command` per line. The core never answers on it: the result shows in the next snapshot.
pub const COMMAND_PIPE_NAME: &str = r"\\.\pipe\sysvane-core-cmd";
/// The data and command pipes of the GPUI UI and its stand-in core. A debug build takes another
/// pair from `SYSVANE_TEST_PIPE`, to run beside a real core; a release build ignores it.
pub fn ui_pipes() -> (String, String) {
    let test = std::env::var("SYSVANE_TEST_PIPE").ok();
    pipes_for(test.filter(|_| cfg!(debug_assertions)).as_deref())
}

fn pipes_for(test: Option<&str>) -> (String, String) {
    match test.filter(|name| !name.is_empty()) {
        // Always under the local pipe prefix: the variable cannot point the UI at another machine.
        Some(name) => (format!(r"\\.\pipe\{name}"), format!(r"\\.\pipe\{name}-cmd")),
        None => (PIPE_NAME.into(), COMMAND_PIPE_NAME.into()),
    }
}

/// A command line longer than this is refused and its client dropped.
pub const MAX_COMMAND_BYTES: usize = 512;
pub const CORE_EXE: &str = "sysvane-core.exe";
pub const UI_EXE: &str = "sysvane-ui.exe";
/// The scheduled task that starts the core with administrator rights.
pub const CORE_TASK: &str = "SysVane Core";
/// Opens the UI as the small tray flyout. Without it the UI opens the dashboard.
pub const FLYOUT_ARG: &str = "--flyout";

/// Version of the pipe protocol: the snapshot and, later, the commands. Raise it when either changes
/// shape. The UI refuses to talk to a core that reports another number.
pub const PROTOCOL: u32 = 13;

/// Exit codes for `sysvane-core.exe --register-task`, shared between core and UI.
pub const REGISTER_EXIT_ERROR: i32 = 1;
pub const REGISTER_EXIT_DATA_DIR: i32 = 2;
pub const REGISTER_EXIT_UNSAFE_EXE: i32 = 3;

/// Time between snapshots. The UI keeps a fixed number of them, so its "2 minutes" labels depend on this.
pub const TICK: Duration = Duration::from_secs(1);

/// Data folder for the core: `%ProgramData%\SysVane` when elevated, `%LOCALAPPDATA%\SysVane` when not,
/// so a dev/unelevated run never creates or claims the admin-only `%ProgramData%\SysVane`.
pub fn data_dir(elevated: bool) -> PathBuf {
    let non_empty = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    data_dir_from(
        elevated,
        non_empty("ProgramData"),
        non_empty("LOCALAPPDATA"),
        std::env::temp_dir(),
    )
}

pub fn data_dir_from(
    elevated: bool,
    program_data: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    temp_dir: PathBuf,
) -> PathBuf {
    let base = if elevated {
        program_data.unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
    } else {
        local_app_data.unwrap_or(temp_dir)
    };
    base.join("SysVane")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_pipe_name_replaces_both_pipes() {
        let real = (PIPE_NAME.to_string(), COMMAND_PIPE_NAME.to_string());
        assert_eq!(pipes_for(None), real);
        assert_eq!(pipes_for(Some("")), real);
        assert_eq!(
            pipes_for(Some("t1")),
            (r"\\.\pipe\t1".to_string(), r"\\.\pipe\t1-cmd".to_string())
        );
    }

    #[test]
    fn elevated_and_unelevated_use_separate_data_dirs() {
        let pd = PathBuf::from(r"C:\ProgramData");
        let la = PathBuf::from(r"C:\Users\me\AppData\Local");
        let tmp = PathBuf::from(r"C:\Temp");
        assert_eq!(
            data_dir_from(true, Some(pd.clone()), Some(la.clone()), tmp.clone()),
            pd.join("SysVane")
        );
        assert_eq!(
            data_dir_from(false, Some(pd.clone()), Some(la.clone()), tmp.clone()),
            la.join("SysVane")
        );
        assert_eq!(
            data_dir_from(false, Some(pd), None, tmp.clone()),
            tmp.join("SysVane")
        );
        assert_eq!(
            data_dir_from(true, None, Some(la), tmp),
            PathBuf::from(r"C:\ProgramData").join("SysVane")
        );
    }
}
