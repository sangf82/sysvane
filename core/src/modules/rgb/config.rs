//! The RGB module's settings in `rgb.toml`, and the checks on profile names. A name comes from the UI or
//! from a folder listing, so it is checked here before it becomes a path.

use super::conflicts::DYNAMIC_LIGHTING;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_NAME: usize = 64;
const MAX_PROFILES: usize = 64;
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Which lighting the core applies: one setting for all devices, each controller's own, or a `.orp` profile.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    All,
    PerDevice,
    Profile,
}

/// One controller OpenRGB listed at the last scan, with its own setting.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct SavedDevice {
    pub index: u8,
    pub name: String,
    pub modes: Vec<String>,
    pub mode: String,
    pub color: String,
    pub brightness: u8,
}

/// Off by default: nothing is applied until the owner turns it on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub enabled: bool,
    /// The `.orp` profile last chosen, by name (no extension). Empty until one is picked.
    pub profile: String,
    /// Services SysVane stopped under "Take control", kept so a revert works after a restart.
    pub stopped_services: Vec<String>,
    /// True only when SysVane turned Windows Dynamic Lighting off (it was on before).
    pub disabled_dynamic_lighting: bool,
    pub scope: Scope,
    pub all_mode: String,
    pub all_color: String,
    pub all_brightness: u8,
    /// Detected controllers in the order OpenRGB listed them; `index` is the number `--device` takes.
    pub devices: Vec<SavedDevice>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            profile: String::new(),
            stopped_services: Vec::new(),
            disabled_dynamic_lighting: false,
            scope: Scope::All,
            all_mode: "static".to_owned(),
            all_color: "3ECF8E".to_owned(),
            all_brightness: 100,
            devices: Vec::new(),
        }
    }
}

impl Config {
    /// What SysVane holds, comma-separated, for the UI; empty when it holds nothing.
    pub fn held_summary(&self) -> String {
        let mut names = self.stopped_services.clone();
        if self.disabled_dynamic_lighting {
            names.push(DYNAMIC_LIGHTING.to_owned());
        }
        names.join(",")
    }
}

/// `RRGGBB` in uppercase; a leading `#` is accepted. Anything else is refused.
pub fn valid_hex_color(s: &str) -> Result<String, String> {
    let t = s.trim();
    let hex = t.strip_prefix('#').unwrap_or(t);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(hex.to_ascii_uppercase())
    } else {
        Err(format!(
            "not a colour: {s:?}; use six hex digits such as 3ECF8E"
        ))
    }
}

/// A mode name OpenRGB can take: 1 to 32 bytes of letters, digits, spaces, `-` or `_`, never a leading `-`
/// (so a flag such as `--evil` cannot reach the command line).
pub fn valid_mode(s: &str) -> Result<String, String> {
    let m = s.trim();
    let ok = (1..=32).contains(&m.len())
        && !m.starts_with('-')
        && m.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'_'));
    if ok {
        Ok(m.to_owned())
    } else {
        Err(format!("not a mode name: {s:?}"))
    }
}

pub fn valid_brightness(v: i64) -> Result<u8, String> {
    match u8::try_from(v) {
        Ok(b @ 0..=100) => Ok(b),
        _ => Err(format!("brightness is 0 to 100, not {v}")),
    }
}

fn parse_brightness(s: &str) -> Result<u8, String> {
    let v: i64 = s
        .trim()
        .parse()
        .map_err(|_| format!("brightness is not a number: {s:?}"))?;
    valid_brightness(v)
}

/// `<mode>,<RRGGBB>,<brightness>`, the value of `ControlId::RgbAll`.
pub fn parse_all(text: &str) -> Result<(String, String, u8), String> {
    let parts: Vec<&str> = text.split(',').collect();
    let &[mode, color, brightness] = parts.as_slice() else {
        return Err("expected mode,colour,brightness".to_owned());
    };
    Ok((
        valid_mode(mode)?,
        valid_hex_color(color)?,
        parse_brightness(brightness)?,
    ))
}

/// `<index>,<mode>,<RRGGBB>,<brightness>`, the value of `ControlId::RgbDevice`.
pub fn parse_device(text: &str) -> Result<(u8, String, String, u8), String> {
    let parts: Vec<&str> = text.split(',').collect();
    let &[index, mode, color, brightness] = parts.as_slice() else {
        return Err("expected index,mode,colour,brightness".to_owned());
    };
    let index: u8 = index
        .trim()
        .parse()
        .map_err(|_| format!("not a device number: {index:?}"))?;
    Ok((
        index,
        valid_mode(mode)?,
        valid_hex_color(color)?,
        parse_brightness(brightness)?,
    ))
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
    fn held_summary_lists_services_then_dynamic_lighting() {
        let mut cfg = Config::default();
        assert_eq!(cfg.held_summary(), "");
        cfg.stopped_services = vec!["AsusAuraSvc".into(), "LightingService".into()];
        cfg.disabled_dynamic_lighting = true;
        assert_eq!(
            cfg.held_summary(),
            "AsusAuraSvc,LightingService,Windows Dynamic Lighting"
        );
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

    #[test]
    fn a_v1_file_keeps_its_profile_and_gets_the_new_defaults() {
        let cfg: Config = toml::from_str("enabled = true\nprofile = \"a\"\n").unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.profile, "a");
        assert_eq!(cfg.scope, Scope::All);
        assert_eq!(
            (
                cfg.all_mode.as_str(),
                cfg.all_color.as_str(),
                cfg.all_brightness
            ),
            ("static", "3ECF8E", 100)
        );
        assert!(cfg.devices.is_empty());
    }

    #[test]
    fn a_saved_device_list_round_trips() {
        let mut cfg = Config::default();
        cfg.devices.push(SavedDevice {
            index: 1,
            name: "RAM".into(),
            modes: vec!["Static".into()],
            mode: "Static".into(),
            color: "00FF00".into(),
            brightness: 40,
        });
        let text = toml::to_string(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn colours_modes_brightness_and_device_numbers_are_checked() {
        assert_eq!(valid_hex_color("#3ecf8e").unwrap(), "3ECF8E");
        for bad in ["3ECF8G", "3ECF8", "3ECF8EE", "--evil", "", "##3ECF8E"] {
            assert!(valid_hex_color(bad).is_err(), "{bad}");
        }
        for ok in ["Static", "Spectrum Cycle", "a_b-c", "Off"] {
            assert_eq!(valid_mode(ok).unwrap(), ok);
        }
        for bad in ["--evil", "-x", "", "a,b", "a;b", &"x".repeat(33)] {
            assert!(valid_mode(bad).is_err(), "{bad}");
        }
        assert_eq!(valid_brightness(0), Ok(0));
        assert_eq!(valid_brightness(100), Ok(100));
        assert!(valid_brightness(101).is_err());
        assert!(valid_brightness(-1).is_err());
    }

    #[test]
    fn all_and_device_values_parse_or_refuse() {
        assert_eq!(
            parse_all("static,3ECF8E,100").unwrap(),
            ("static".into(), "3ECF8E".into(), 100)
        );
        assert!(parse_all("--evil,3ECF8E,100").is_err());
        assert!(parse_all("static,3ECF8E").is_err());
        assert!(parse_all("static,3ECF8E,101").is_err());
        assert_eq!(
            parse_device("0,static,3ECF8E,80").unwrap(),
            (0, "static".into(), "3ECF8E".into(), 80)
        );
        assert!(parse_device("256,static,3ECF8E,80").is_err());
        assert!(parse_device("-1,static,3ECF8E,80").is_err());
        assert!(parse_device("x,static,3ECF8E,80").is_err());
        assert!(parse_device("0,--evil,3ECF8E,80").is_err());
    }
}
