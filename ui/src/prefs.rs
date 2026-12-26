//! What the window remembers between runs: `%LOCALAPPDATA%\SysVane\ui.json`.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// Columns hidden by default on the Processes page when `ui.json` has no `hidden_columns` key.
pub const DEFAULT_HIDDEN_COLUMNS: [&str; 2] = ["ppid", "virt"];

#[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Prefs {
    /// `Scheme::name`.
    pub theme: String,
    /// `Lang::name`.
    pub lang: String,
    /// Column names the Processes page hides. `None` means unset (use defaults); `Some([])` means show all.
    pub hidden_columns: Option<Vec<String>>,
    /// Quarantined data folder name whose notice the user dismissed.
    pub dismissed_quarantined: Option<String>,
}

pub fn path() -> Option<PathBuf> {
    // Empty would make the path relative to the current folder.
    let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(Path::new(&base).join("SysVane").join("ui.json"))
}

impl Prefs {
    /// The saved hidden columns, or the default `["ppid", "virt"]` when unset.
    pub fn effective_hidden_columns(&self) -> Vec<String> {
        self.hidden_columns.clone().unwrap_or_else(|| {
            DEFAULT_HIDDEN_COLUMNS
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        })
    }

    /// A missing or broken file means the defaults. Each field is parsed independently so one
    /// invalid field never discards the others.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(&bytes) else {
            return Self::default();
        };
        let theme = map
            .get("theme")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let lang = map
            .get("lang")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let hidden_columns = map.get("hidden_columns").and_then(|v| {
            let items = v.as_array()?;
            items
                .iter()
                .map(|x| x.as_str().map(String::from))
                .collect::<Option<Vec<String>>>()
        });
        let dismissed_quarantined = map
            .get("dismissed_quarantined")
            .and_then(|v| v.as_str())
            .map(String::from);
        Self {
            theme,
            lang,
            hidden_columns,
            dismissed_quarantined,
        }
    }

    /// Written beside the file and renamed over it, so a crash leaves the old one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&temp, path)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{DEFAULT_HIDDEN_COLUMNS, Prefs};

    #[test]
    fn saved_choices_come_back_and_a_broken_file_is_the_default() {
        let dir = std::env::temp_dir().join(format!("sysvane-prefs-{}", std::process::id()));
        let file = dir.join("SysVane").join("ui.json");
        assert_eq!(Prefs::load(&file), Prefs::default());
        assert_eq!(
            Prefs::load(&file).effective_hidden_columns(),
            DEFAULT_HIDDEN_COLUMNS
        );
        let prefs = Prefs {
            theme: "dark".into(),
            lang: "vi".into(),
            hidden_columns: Some(vec!["pid".into()]),
            dismissed_quarantined: Some("SysVane.old-1".into()),
        };
        prefs.save(&file).unwrap();
        prefs.save(&file).unwrap();
        assert_eq!(Prefs::load(&file), prefs);
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
        // Unset hidden_columns uses defaults; explicit [] keeps all columns shown.
        std::fs::write(&file, br#"{"theme":"dark","lang":"vi"}"#).unwrap();
        let unset = Prefs::load(&file);
        assert_eq!(unset.hidden_columns, None);
        assert_eq!(unset.effective_hidden_columns(), DEFAULT_HIDDEN_COLUMNS);
        std::fs::write(
            &file,
            br#"{"theme":"dark","lang":"vi","hidden_columns":[]}"#,
        )
        .unwrap();
        let all_shown = Prefs::load(&file);
        assert_eq!(all_shown.hidden_columns, Some(vec![]));
        assert!(all_shown.effective_hidden_columns().is_empty());
        // A malformed field keeps the other fields intact.
        for bad in [
            br#"{"theme":"dark","lang":"vi","hidden_columns":null}"#.as_slice(),
            br#"{"theme":"dark","lang":"vi","hidden_columns":"pid"}"#.as_slice(),
            br#"{"theme":"dark","lang":"vi","hidden_columns":["pid",123]}"#.as_slice(),
        ] {
            std::fs::write(&file, bad).unwrap();
            let loaded = Prefs::load(&file);
            assert_eq!(loaded.theme, "dark");
            assert_eq!(loaded.lang, "vi");
            assert_eq!(loaded.hidden_columns, None);
        }
        // A malformed dismissed_quarantined keeps theme, lang and hidden_columns intact.
        std::fs::write(
            &file,
            br#"{"theme":"dark","lang":"vi","hidden_columns":["pid"],"dismissed_quarantined":5}"#,
        )
        .unwrap();
        let loaded = Prefs::load(&file);
        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.lang, "vi");
        assert_eq!(loaded.hidden_columns, Some(vec!["pid".into()]));
        assert_eq!(loaded.dismissed_quarantined, None);
        std::fs::write(&file, b"{\"theme\":").unwrap();
        assert_eq!(Prefs::load(&file), Prefs::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
