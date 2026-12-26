//! What the window remembers between runs: `%LOCALAPPDATA%\SysVane\ui.json`.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Prefs {
    /// `Scheme::name`.
    pub theme: String,
    /// `Lang::name`.
    pub lang: String,
    /// Column names the Processes page hides.
    pub hidden_columns: Vec<String>,
    /// Quarantined data folder name whose notice the user dismissed.
    pub dismissed_quarantined: Option<String>,
}

pub fn path() -> Option<PathBuf> {
    // Empty would make the path relative to the current folder.
    let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(Path::new(&base).join("SysVane").join("ui.json"))
}

impl Prefs {
    /// A missing or broken file means the defaults.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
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
    use super::Prefs;

    #[test]
    fn saved_choices_come_back_and_a_broken_file_is_the_default() {
        let dir = std::env::temp_dir().join(format!("sysvane-prefs-{}", std::process::id()));
        let file = dir.join("SysVane").join("ui.json");
        assert_eq!(Prefs::load(&file), Prefs::default());
        let prefs = Prefs {
            theme: "dark".into(),
            lang: "vi".into(),
            hidden_columns: vec!["pid".into()],
            dismissed_quarantined: Some("SysVane.old-1".into()),
        };
        prefs.save(&file).unwrap();
        prefs.save(&file).unwrap();
        assert_eq!(Prefs::load(&file), prefs);
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
        std::fs::write(&file, b"{\"theme\":").unwrap();
        assert_eq!(Prefs::load(&file), Prefs::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
