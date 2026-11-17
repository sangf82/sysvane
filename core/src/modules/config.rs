//! Per-module settings in `%ProgramData%\SysVane\config\<name>.toml`. The file is data from disk, so a
//! missing, unreadable or malformed one gives the default and a log line; modules still validate the values.

use serde::{Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

pub fn dir() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
    base.join("SysVane").join("config")
}

pub fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
            crate::system::log::error(&format!("{}: {e}; using defaults", path.display()));
            T::default()
        }),
        Err(_) => T::default(),
    }
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = toml::to_string(value).map_err(|e| e.to_string())?;
    write_atomic(path, text.as_bytes())
}

/// Writes a temporary file and renames it over `path`, so a crash leaves the old file or the new one.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(why) = crate::system::trust::refusal() {
        return Err(format!("the data folder is not trusted: {why}"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    // A stale or planted file (or link) of that name is removed, never written through.
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
    #[serde(deny_unknown_fields, default)]
    struct C {
        level: u8,
    }

    #[test]
    fn round_trips_and_falls_back_to_default() {
        let dir = std::env::temp_dir().join(format!("sysvane-config-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("x.toml");
        assert_eq!(load::<C>(&path), C::default(), "missing file");
        save(&path, &C { level: 7 }).unwrap();
        assert_eq!(load::<C>(&path), C { level: 7 });
        std::fs::write(&path, "level = \"loud\"").unwrap();
        assert_eq!(load::<C>(&path), C::default(), "malformed file");
        std::fs::write(&path, "level = 1\nrun = \"x\"").unwrap();
        assert_eq!(load::<C>(&path), C::default(), "unknown key");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_planted_tmp_name_is_replaced_or_refused_never_written_through() {
        let dir = std::env::temp_dir().join(format!("sysvane-config-tmp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = dir.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        // A folder link named like the temporary file: removing it fails, nothing goes through it.
        let tmp = dir.join("x.tmp");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&tmp)
            .arg(&target)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink needs no rights");
        assert!(write_atomic(&dir.join("x.toml"), b"new").is_err());
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        let _ = std::process::Command::new("cmd")
            .args(["/C", "rmdir"])
            .arg(&tmp)
            .output();
        // A stale file of that name is simply replaced.
        std::fs::write(&tmp, "stale").unwrap();
        write_atomic(&dir.join("x.toml"), b"new").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("x.toml")).unwrap(), "new");
        assert!(!tmp.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
