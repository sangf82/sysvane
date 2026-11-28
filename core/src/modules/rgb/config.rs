//! The RGB module's settings in `rgb.toml`, and the checks on profile names. A name comes from the UI or
//! from a folder listing, so it is checked here before it becomes a path.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_NAME: usize = 64;
const MAX_PROFILES: usize = 64;
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Off by default: nothing is run until the owner turns it on.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub enabled: bool,
    /// The `.orp` profile last chosen, by name (no extension). Empty until one is picked.
    pub profile: String,
}

/// A profile name is a plain file stem: no path parts, no Windows-illegal or reserved names.
pub fn valid_name(name: &str) -> Result<(), String> {
    let stem = name.split('.').next().unwrap_or(name);
    let bad = name.is_empty()
        || name.len() > MAX_NAME
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || name.contains("..")
        || name
            .chars()
            .any(|c| c.is_control() || "/\\:<>\"|?*".contains(c))
        || RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r));
    if bad {
        Err(format!("not a profile name: {name:?}"))
    } else {
        Ok(())
    }
}

/// The profile names in `folder`: plain `*.orp` files (links are skipped), sorted, at most `MAX_PROFILES`.
pub fn discover(folder: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("orp")))
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
        .filter(|n| valid_name(n).is_ok())
        .collect();
    names.sort();
    names.truncate(MAX_PROFILES);
    names
}

/// The file for a listed profile. The joined path is what OpenRGB gets; the canonical form is only used to
/// confirm the file still sits inside `folder` (a link with a valid name must not lead out).
pub fn profile_path(folder: &Path, name: &str) -> Result<PathBuf, String> {
    valid_name(name)?;
    let path = folder.join(format!("{name}.orp"));
    let real = path
        .canonicalize()
        .map_err(|_| format!("profile {name} is missing"))?;
    let dir = folder
        .canonicalize()
        .map_err(|_| "the profiles folder is missing".to_owned())?;
    if !real.starts_with(&dir) {
        return Err(format!("profile {name} is outside the profiles folder"));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_stems_only() {
        for ok in ["a", "Gaming 2", "a.b", "x".repeat(64).as_str()] {
            assert!(valid_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "..",
            "../a",
            "a/b",
            "a\\b",
            "c:",
            "a<b",
            "a>b",
            "a\"b",
            "a|b",
            "a?",
            "a*",
            "a\u{7}",
            "a.",
            "a ",
            ".hidden",
            "CON",
            "nul.txt",
            "com1",
            "x".repeat(65).as_str(),
        ] {
            assert!(valid_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_listed_orp_files_are_discovered() {
        let dir = std::env::temp_dir().join(format!("sysvane-rgb-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub.orp")).unwrap();
        std::fs::write(dir.join("b.orp"), b"x").unwrap();
        std::fs::write(dir.join("a.ORP"), b"x").unwrap();
        std::fs::write(dir.join("c.txt"), b"x").unwrap();
        std::fs::write(dir.join("NUL.orp"), b"x").unwrap();
        assert_eq!(discover(&dir), ["a", "b"]);
        assert!(discover(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_file_gives_the_default_off() {
        let dir = std::env::temp_dir().join(format!("sysvane-rgb-toml-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rgb.toml");
        std::fs::write(&path, "enabled = \"yes\"").unwrap();
        let cfg: Config = crate::modules::config::load(&path);
        assert_eq!(cfg, Config::default());
        assert!(!cfg.enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
