//! The RGB module's settings in `rgb.toml`, and the checks on profile names. A name comes from the UI or
//! from a folder listing, so it is checked here before it becomes a path.

use super::conflicts::DYNAMIC_LIGHTING;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use sysvane_wire::{RgbDirection, RgbModeCaps, RgbZone};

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

/// On-disk per-zone setting inside `rgb.toml`. Uses `#[serde(default)]` without `deny_unknown_fields`
/// so missing future fields or older configs never wipe `stopped_services` or `disabled_dynamic_lighting`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct SavedZone {
    pub index: u8,
    pub name: String,
    pub led_count: u16,
    pub mode: String,
    pub color: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<RgbDirection>,
    pub brightness: u8,
}

impl SavedZone {
    pub fn to_wire(&self) -> RgbZone {
        RgbZone {
            index: self.index,
            name: self.name.clone(),
            led_count: self.led_count,
            mode: self.mode.clone(),
            color: self.color.clone(),
            speed: self.speed,
            direction: self.direction,
            brightness: self.brightness,
        }
    }
}

fn ignore_mode_caps<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<RgbModeCaps>, D::Error> {
    let _ = serde::de::IgnoredAny::deserialize(d)?;
    Ok(Vec::new())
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<RgbDirection>,
    /// Probed capability metadata kept in memory only; legacy values in `rgb.toml` are ignored on read
    /// and never written back.
    #[serde(skip_serializing, deserialize_with = "ignore_mode_caps", default)]
    pub mode_caps: Vec<RgbModeCaps>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<SavedZone>,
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

pub fn valid_speed(v: i64) -> Result<u8, String> {
    match u8::try_from(v) {
        Ok(s @ 0..=100) => Ok(s),
        _ => Err(format!("speed is 0 to 100, not {v}")),
    }
}

pub fn valid_direction(s: &str) -> Result<RgbDirection, String> {
    match s.trim() {
        "forward" => Ok(RgbDirection::Forward),
        "backward" => Ok(RgbDirection::Backward),
        "left" => Ok(RgbDirection::Left),
        "right" => Ok(RgbDirection::Right),
        "up" => Ok(RgbDirection::Up),
        "down" => Ok(RgbDirection::Down),
        "clockwise" => Ok(RgbDirection::Clockwise),
        "counter_clockwise" => Ok(RgbDirection::CounterClockwise),
        other => Err(format!("not a direction: {other:?}")),
    }
}

/// Validated payload of `ControlId::RgbZone`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneUpdate {
    pub device_index: u8,
    pub zone_index: u8,
    pub mode: String,
    pub color: String,
    pub brightness: u8,
    pub speed: Option<u8>,
    pub direction: Option<RgbDirection>,
}

/// `<device_index>,<zone_index>,<mode>,<RRGGBB>,<brightness>,<speed>,<direction>`.
/// `speed` and `direction` may be empty when unsupported by the mode.
pub fn parse_zone(text: &str) -> Result<ZoneUpdate, String> {
    let parts: Vec<&str> = text.split(',').collect();
    let &[
        device_index,
        zone_index,
        mode,
        color,
        brightness,
        speed,
        direction,
    ] = parts.as_slice()
    else {
        return Err(
            "expected device_index,zone_index,mode,colour,brightness,speed,direction".to_owned(),
        );
    };
    let device_index: u8 = device_index
        .trim()
        .parse()
        .map_err(|_| format!("not a device number: {device_index:?}"))?;
    let zone_index: u8 = zone_index
        .trim()
        .parse()
        .map_err(|_| format!("not a zone number: {zone_index:?}"))?;
    let speed = if speed.trim().is_empty() {
        None
    } else {
        let v: i64 = speed
            .trim()
            .parse()
            .map_err(|_| format!("speed is not a number: {speed:?}"))?;
        Some(valid_speed(v)?)
    };
    let direction = if direction.trim().is_empty() {
        None
    } else {
        Some(valid_direction(direction)?)
    };
    Ok(ZoneUpdate {
        device_index,
        zone_index,
        mode: valid_mode(mode)?,
        color: valid_hex_color(color)?,
        brightness: parse_brightness(brightness)?,
        speed,
        direction,
    })
}

/// Checks a zone update against the device's declared modes and mode capabilities.
/// When a mode has no capability record, non-empty `speed` and `direction` are rejected.
pub fn validate_zone_caps(
    modes: &[String],
    caps: &[RgbModeCaps],
    update: &ZoneUpdate,
) -> Result<(), String> {
    if !modes.iter().any(|m| m.eq_ignore_ascii_case(&update.mode)) {
        return Err(format!(
            "mode {} is not supported by this device",
            update.mode
        ));
    }
    let Some(cap) = caps
        .iter()
        .find(|c| c.mode.eq_ignore_ascii_case(&update.mode))
    else {
        if update.speed.is_some() {
            return Err(format!(
                "mode {} does not declare speed capability",
                update.mode
            ));
        }
        if update.direction.is_some() {
            return Err(format!(
                "mode {} does not declare direction capability",
                update.mode
            ));
        }
        return Ok(());
    };
    if !cap.per_zone {
        return Err(format!(
            "mode {} does not support per-zone control",
            update.mode
        ));
    }
    if update.speed.is_some() && !cap.speed {
        return Err(format!("mode {} does not support speed", update.mode));
    }
    if update.direction.is_some() && !cap.direction {
        return Err(format!("mode {} does not support direction", update.mode));
    }
    Ok(())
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

/// Validated payload of `ControlId::RgbDevice` (4-part or 6-part form).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceUpdate {
    pub index: u8,
    pub mode: String,
    pub color: String,
    pub brightness: u8,
    pub speed: Option<u8>,
    pub direction: Option<RgbDirection>,
}

fn parse_optional_speed(s: &str) -> Result<Option<u8>, String> {
    if s.trim().is_empty() {
        Ok(None)
    } else {
        let v: i64 = s
            .trim()
            .parse()
            .map_err(|_| format!("speed is not a number: {s:?}"))?;
        Ok(Some(valid_speed(v)?))
    }
}

fn parse_optional_direction(s: &str) -> Result<Option<RgbDirection>, String> {
    if s.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(valid_direction(s)?))
    }
}

/// `<index>,<mode>,<RRGGBB>,<brightness>` or
/// `<index>,<mode>,<RRGGBB>,<brightness>,<speed>,<direction>`, the value of `ControlId::RgbDevice`.
pub fn parse_device(text: &str) -> Result<DeviceUpdate, String> {
    let parts: Vec<&str> = text.split(',').collect();
    let (index, mode, color, brightness, speed, direction) = match *parts.as_slice() {
        [index, mode, color, brightness] => (index, mode, color, brightness, None, None),
        [index, mode, color, brightness, speed, direction] => (
            index,
            mode,
            color,
            brightness,
            parse_optional_speed(speed)?,
            parse_optional_direction(direction)?,
        ),
        _ => {
            return Err("expected index,mode,colour,brightness[,speed,direction]".to_owned());
        }
    };
    let index: u8 = index
        .trim()
        .parse()
        .map_err(|_| format!("not a device number: {index:?}"))?;
    Ok(DeviceUpdate {
        index,
        mode: valid_mode(mode)?,
        color: valid_hex_color(color)?,
        brightness: parse_brightness(brightness)?,
        speed,
        direction,
    })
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
            speed: None,
            direction: None,
            mode_caps: vec![RgbModeCaps {
                mode: "Static".into(),
                color: true,
                speed: false,
                direction: false,
                brightness: true,
                per_zone: true,
            }],
            zones: vec![SavedZone {
                index: 0,
                name: "DIMM".into(),
                led_count: 10,
                mode: "Static".into(),
                color: "00FF00".into(),
                speed: None,
                direction: None,
                brightness: 40,
            }],
        });
        let text = toml::to_string(&cfg).unwrap();
        assert!(!text.contains("mode_caps"), "mode_caps is not persisted");
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.devices[0].zones, cfg.devices[0].zones);
        assert!(back.devices[0].mode_caps.is_empty());
    }

    #[test]
    fn zone_updates_and_capabilities_are_validated() {
        let u = parse_zone("0,1,Rainbow,3ECF8E,80,50,clockwise").unwrap();
        assert_eq!(
            u,
            ZoneUpdate {
                device_index: 0,
                zone_index: 1,
                mode: "Rainbow".into(),
                color: "3ECF8E".into(),
                brightness: 80,
                speed: Some(50),
                direction: Some(RgbDirection::Clockwise),
            }
        );
        let static_u = parse_zone("0,1,Static,FFFFFF,100,,").unwrap();
        assert_eq!(static_u.speed, None);
        assert_eq!(static_u.direction, None);
        for bad in [
            "0,1,Static,FFFFFF,100",
            "0,1,Static,FFFFFF,101,,",
            "0,1,Static,FFFFFF,80,101,",
            "0,1,Static,FFFFFF,80,-1,",
            "0,1,Static,FFFFFF,80,50,diagonal",
            "0,256,Static,FFFFFF,80,,",
            "0,1,--evil,FFFFFF,80,,",
        ] {
            assert!(parse_zone(bad).is_err(), "{bad}");
        }
        let caps = [
            RgbModeCaps {
                mode: "Static".into(),
                color: true,
                speed: false,
                direction: false,
                brightness: true,
                per_zone: true,
            },
            RgbModeCaps {
                mode: "Autonomous".into(),
                color: false,
                speed: false,
                direction: false,
                brightness: false,
                per_zone: false,
            },
        ];
        let modes = ["Static".to_owned(), "Autonomous".to_owned()];
        assert!(validate_zone_caps(&modes, &caps, &static_u).is_ok());
        assert!(
            validate_zone_caps(
                &modes,
                &caps,
                &parse_zone("0,1,Static,FFFFFF,80,50,").unwrap()
            )
            .is_err()
        );
        assert!(
            validate_zone_caps(
                &modes,
                &caps,
                &parse_zone("0,1,Static,FFFFFF,80,,left").unwrap()
            )
            .is_err()
        );
        assert!(
            validate_zone_caps(
                &modes,
                &caps,
                &parse_zone("0,1,Autonomous,FFFFFF,80,,").unwrap()
            )
            .is_err()
        );
        assert!(
            validate_zone_caps(&modes, &caps, &parse_zone("0,1,Bogus,FFFFFF,80,,").unwrap())
                .is_err(),
            "mode not declared by device"
        );
        assert!(
            validate_zone_caps(
                &modes,
                &[],
                &parse_zone("0,1,Static,FFFFFF,80,50,").unwrap()
            )
            .is_err(),
            "speed without mode_caps entry"
        );
        assert!(
            validate_zone_caps(
                &modes,
                &[],
                &parse_zone("0,1,Static,FFFFFF,80,,left").unwrap()
            )
            .is_err(),
            "direction without mode_caps entry"
        );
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
            DeviceUpdate {
                index: 0,
                mode: "static".into(),
                color: "3ECF8E".into(),
                brightness: 80,
                speed: None,
                direction: None,
            }
        );
        assert!(parse_device("256,static,3ECF8E,80").is_err());
        assert!(parse_device("-1,static,3ECF8E,80").is_err());
        assert!(parse_device("x,static,3ECF8E,80").is_err());
        assert!(parse_device("0,--evil,3ECF8E,80").is_err());
    }

    #[test]
    fn rgb_device_accepts_six_part_form() {
        assert_eq!(
            parse_device("0,Static,3ECF8E,80,,").unwrap(),
            DeviceUpdate {
                index: 0,
                mode: "Static".into(),
                color: "3ECF8E".into(),
                brightness: 80,
                speed: None,
                direction: None,
            }
        );
        assert_eq!(
            parse_device("0,Rainbow,3ECF8E,80,50,clockwise").unwrap(),
            DeviceUpdate {
                index: 0,
                mode: "Rainbow".into(),
                color: "3ECF8E".into(),
                brightness: 80,
                speed: Some(50),
                direction: Some(RgbDirection::Clockwise),
            }
        );
        for bad in [
            "0,Rainbow,3ECF8E,80,50",
            "0,Rainbow,3ECF8E,80,101,clockwise",
            "0,Rainbow,3ECF8E,80,50,diagonal",
            "0,Rainbow,3ECF8E,80,50,clockwise,extra",
        ] {
            assert!(parse_device(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rgb_toml_omits_mode_caps_and_empty_zones_and_tolerates_missing_zone_fields() {
        let mut cfg = Config::default();
        cfg.devices.push(SavedDevice {
            index: 0,
            name: "Board".into(),
            modes: vec!["Static".into()],
            mode: "Static".into(),
            color: "3ECF8E".into(),
            brightness: 100,
            speed: None,
            direction: None,
            mode_caps: vec![RgbModeCaps {
                mode: "Static".into(),
                color: true,
                speed: false,
                direction: false,
                brightness: true,
                per_zone: true,
            }],
            zones: Vec::new(),
        });
        let text = toml::to_string(&cfg).unwrap();
        assert!(!text.contains("mode_caps"), "{text}");
        assert!(!text.contains("zones"), "{text}");

        let partial = r#"
stopped_services = ["LightingService"]
disabled_dynamic_lighting = true

[[devices]]
index = 0
name = "Board"
modes = ["Static"]
mode = "Static"
color = "3ECF8E"
brightness = 100

[[devices.zones]]
index = 1
mode = "Static"
color = "FFFFFF"
"#;
        let loaded: Config = toml::from_str(partial).unwrap();
        assert_eq!(loaded.stopped_services, vec!["LightingService"]);
        assert!(loaded.disabled_dynamic_lighting);
        assert_eq!(loaded.devices[0].zones.len(), 1);
    }

    #[test]
    fn rgb_toml_ignores_legacy_mode_caps_and_keeps_held_services() {
        for caps in [
            "mode_caps = []",
            "[[devices.mode_caps]]\nmode = \"Static\"\ncolor = true\nspeed = false\ndirection = false\nbrightness = true\nper_zone = true",
        ] {
            let text = format!(
                r#"
stopped_services = ["AsusAuraSvc", "LightingService"]
disabled_dynamic_lighting = true

[[devices]]
index = 0
name = "Board"
modes = ["Static"]
mode = "Static"
color = "3ECF8E"
brightness = 100
{caps}
"#
            );
            let loaded: Config = toml::from_str(&text).unwrap();
            assert_eq!(
                loaded.stopped_services,
                vec!["AsusAuraSvc", "LightingService"]
            );
            assert!(loaded.disabled_dynamic_lighting);
            assert!(loaded.devices[0].mode_caps.is_empty());
            let written = toml::to_string(&loaded).unwrap();
            assert!(!written.contains("mode_caps"), "{written}");
        }
    }
}
