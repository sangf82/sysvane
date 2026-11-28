//! `%ProgramData%\SysVane\config\fan.toml`. No `[[fans]]` means BIOS Q-Fan on every header. A malformed or
//! invalid file gives that default with one log line, never a curve.

use super::Header;
use super::curve::{Curve, CurvePoint};
use super::safety::FanKind;
use crate::modules::config as store;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct FanConfig {
    pub fans: Vec<FanSetting>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FanSetting {
    pub header: u8,
    pub kind: FanKind,
    /// Absent: BIOS Q-Fan keeps this header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<Vec<CurvePoint>>,
}

pub fn path() -> PathBuf {
    store::dir().join("fan.toml")
}

/// The validated config, or the BIOS default when the file is malformed or any curve is invalid. The whole
/// file is refused on one bad curve, so a partial curve is never applied.
pub fn load(path: &Path) -> FanConfig {
    let cfg: FanConfig = store::load(path);
    match cfg.headers() {
        Ok(_) => cfg,
        Err(e) => {
            crate::system::log::error(&format!(
                "{}: {e}; fan control stays with BIOS",
                path.display()
            ));
            FanConfig::default()
        }
    }
}

impl FanConfig {
    /// Checks every header and curve. Nothing is returned unless the whole file is valid.
    pub fn headers(&self) -> Result<Vec<Header>, String> {
        let mut out: Vec<Header> = Vec::new();
        for s in &self.fans {
            if out.iter().any(|h| h.id == s.header) {
                return Err(format!("header {} is listed twice", s.header));
            }
            let curve = s
                .curve
                .as_deref()
                .map(|points| Curve::new(s.kind, points))
                .transpose()?;
            out.push(Header {
                id: s.header,
                kind: s.kind,
                curve,
            });
        }
        Ok(out)
    }

    /// Validates first, so an invalid config is never written. The write itself is atomic.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.headers()?;
        store::save(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::fan::safety::FanKind;

    fn parse(text: &str) -> Result<FanConfig, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn empty_and_corrupt_files_give_the_bios_default() {
        assert_eq!(parse("").unwrap(), FanConfig::default());
        for corrupt in [
            "fans = [ {",
            "fans = \"loud\"",
            "[[fans]]\nheader = 1\nkind = \"gpu\"",
        ] {
            let cfg = parse(corrupt).unwrap_or_default();
            assert_eq!(cfg, FanConfig::default(), "{corrupt:?}");
            assert!(cfg.headers().unwrap().iter().all(|h| h.curve.is_none()));
        }
    }

    #[test]
    fn unknown_keys_fail_the_parse() {
        assert!(parse("[[fans]]\nheader = 1\nkind = \"pump\"\nduty = 100").is_err());
        assert!(parse("[[fans]]\nheader = 1\nkind = \"pump\"\n[fans.extra]").is_err());
    }

    #[test]
    fn valid_curve_is_accepted() {
        let cfg = parse(
            "[[fans]]\nheader = 1\nkind = \"pump\"\ncurve = [{ temp_c = 30.0, duty = 60 }, { temp_c = 80.0, duty = 100 }]",
        )
        .unwrap();
        let headers = cfg.headers().unwrap();
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].kind, FanKind::Pump);
        assert!(headers[0].curve.is_some());
    }

    #[test]
    fn an_invalid_curve_refuses_the_whole_file() {
        let below_floor = parse(
            "[[fans]]\nheader = 1\nkind = \"pump\"\ncurve = [{ temp_c = 30.0, duty = 0 }, { temp_c = 80.0, duty = 100 }]",
        )
        .unwrap();
        assert!(below_floor.headers().is_err());
        let nan = parse(
            "[[fans]]\nheader = 1\nkind = \"chassis_fan\"\ncurve = [{ temp_c = nan, duty = 30 }, { temp_c = 80.0, duty = 100 }]",
        )
        .unwrap();
        assert!(nan.headers().is_err());
    }

    #[test]
    fn a_header_listed_twice_is_refused() {
        let cfg = parse(
            "[[fans]]\nheader = 1\nkind = \"chassis_fan\"\n[[fans]]\nheader = 1\nkind = \"pump\"",
        )
        .unwrap();
        assert!(cfg.headers().unwrap_err().contains("listed twice"));
    }

    #[test]
    fn save_refuses_an_invalid_config_and_writes_nothing() {
        let dir = std::env::temp_dir().join(format!("sysvane-fan-save-{}", std::process::id()));
        let path = dir.join("fan.toml");
        let bad = FanConfig {
            fans: vec![FanSetting {
                header: 1,
                kind: FanKind::Pump,
                curve: Some(vec![
                    CurvePoint {
                        temp_c: 30.0,
                        duty: 0,
                    },
                    CurvePoint {
                        temp_c: 80.0,
                        duty: 100,
                    },
                ]),
            }],
        };
        assert!(bad.save(&path).is_err());
        assert!(!path.exists());
    }
}
