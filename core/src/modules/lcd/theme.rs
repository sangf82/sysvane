//! A theme is data: a background (solid, gradient, still image or GIF; no video) and overlay cards. It is
//! read from `theme.toml` plus image files inside the theme folder and validated here; the renderer
//! never sees an unchecked theme. Built-in themes are TOML strings parsed by the same code.

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

pub const MAX_CARDS: usize = 32;
const MAX_TOML: u64 = 64 * 1024;
const MAX_TEXT: usize = 64;
/// shortcut: image files up to 8 MB, 4096 px a side, GIFs up to 300 frames; raise if a real theme needs more.
pub const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_SIDE: u32 = 4096;
pub const MAX_GIF_FRAMES: usize = 300;

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub name: String,
    pub background: Background,
    #[serde(default)]
    pub cards: Vec<Card>,
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum BgKind {
    Solid,
    Gradient,
    Image,
    Gif,
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Background {
    pub kind: BgKind,
    /// `#rrggbb`: the solid colour, or the top of a gradient.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Bottom of a gradient.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color2: Option<String>,
    /// Image or GIF, relative to the theme folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    Value,
    Text,
    Clock,
    Date,
    Weekday,
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    CpuUsage,
    CpuTemp,
    GpuUsage,
    GpuTemp,
    RamUsage,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::CpuUsage => "cpu_usage",
            Self::CpuTemp => "cpu_temp",
            Self::GpuUsage => "gpu_usage",
            Self::GpuTemp => "gpu_temp",
            Self::RamUsage => "ram_usage",
        }
    }
}

impl CardKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Text => "text",
            Self::Clock => "clock",
            Self::Date => "date",
            Self::Weekday => "weekday",
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub kind: CardKind,
    /// Value cards only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// Text cards: the text. Value cards: a prefix such as "CPU".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub x: i32,
    pub y: i32,
    pub size: f32,
    pub color: String,
}

/// A theme and, for image and GIF backgrounds, the file inside its folder.
#[derive(Clone)]
pub struct Loaded {
    pub theme: Theme,
    pub file: Option<PathBuf>,
}

pub fn parse_color(s: &str) -> Result<[u8; 3], String> {
    let h = s.strip_prefix('#').filter(|h| h.len() == 6);
    let n = h.and_then(|h| u32::from_str_radix(h, 16).ok());
    let n = n.ok_or_else(|| format!("colour '{s}' is not #rrggbb"))?;
    Ok([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

impl Theme {
    /// Parses and validates; never panics on bad input.
    pub fn parse(toml: &str) -> Result<Self, String> {
        let t: Theme = toml::from_str(toml).map_err(|e| format!("theme: {}", e.message()))?;
        t.validate()?;
        Ok(t)
    }

    /// A copy with one card moved, and resized if `size` is given, checked like a theme file.
    pub fn with_card_at(
        &self,
        card: usize,
        x: i32,
        y: i32,
        size: Option<f32>,
    ) -> Result<Self, String> {
        let mut t = self.clone();
        let c = t.cards.get_mut(card).ok_or("no such card")?;
        (c.x, c.y) = (x, y);
        if let Some(s) = size {
            c.size = s;
        }
        t.validate()?;
        Ok(t)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() || self.name.len() > MAX_TEXT {
            return Err("theme: name must be 1 to 64 characters".into());
        }
        let b = &self.background;
        let colour = |c: &Option<String>, what: &str| {
            parse_color(
                c.as_deref()
                    .ok_or(format!("theme: background needs {what}"))?,
            )
        };
        match b.kind {
            BgKind::Solid => drop(colour(&b.color, "color")?),
            BgKind::Gradient => {
                colour(&b.color, "color")?;
                colour(&b.color2, "color2")?;
            }
            BgKind::Image | BgKind::Gif => {
                if b.file.as_deref().is_none_or(str::is_empty) {
                    return Err("theme: background needs file".into());
                }
            }
        }
        if self.cards.len() > MAX_CARDS {
            return Err(format!("theme: more than {MAX_CARDS} cards"));
        }
        for c in &self.cards {
            parse_color(&c.color)?;
            if !(8.0..=400.0).contains(&c.size) {
                return Err("theme: card size is 8 to 400".into());
            }
            if !(-2000..=4000).contains(&c.x) || !(-2000..=4000).contains(&c.y) {
                return Err("theme: card position is out of range".into());
            }
            if c.text
                .as_deref()
                .is_some_and(|t| t.chars().count() > MAX_TEXT)
            {
                return Err("theme: card text is longer than 64 characters".into());
            }
            match (c.kind, c.source) {
                (CardKind::Value, None) => return Err("theme: a value card needs a source".into()),
                (CardKind::Value, Some(_)) => {}
                (_, Some(_)) => return Err("theme: only value cards take a source".into()),
                _ => {}
            }
        }
        Ok(())
    }
}

/// `rel` must stay inside `dir`: no `..`, no absolute path, no drive, and no link that leads out.
pub fn inside(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let ok = Path::new(rel)
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    if !ok || rel.contains(':') {
        return Err(format!("theme: file '{rel}' is outside the theme folder"));
    }
    let root = dir
        .canonicalize()
        .map_err(|e| format!("theme folder: {e}"))?;
    let file = root
        .join(rel)
        .canonicalize()
        .map_err(|e| format!("theme file '{rel}': {e}"))?;
    if !file.starts_with(&root) {
        return Err(format!("theme: file '{rel}' is outside the theme folder"));
    }
    Ok(file)
}

/// Reads `dir/theme.toml` and the background file it names.
pub fn load(dir: &Path) -> Result<Loaded, String> {
    let toml = inside(dir, "theme.toml")?;
    let len = std::fs::metadata(&toml).map_err(|e| e.to_string())?.len();
    if len > MAX_TOML {
        return Err("theme: theme.toml is larger than 64 KB".into());
    }
    let theme = Theme::parse(&std::fs::read_to_string(&toml).map_err(|e| e.to_string())?)?;
    let file = match theme.background.kind {
        BgKind::Image | BgKind::Gif => {
            let f = inside(dir, theme.background.file.as_deref().unwrap_or_default())?;
            if std::fs::metadata(&f).map_err(|e| e.to_string())?.len() > MAX_IMAGE_BYTES {
                return Err("theme: background file is larger than 8 MB".into());
            }
            Some(f)
        }
        _ => None,
    };
    Ok(Loaded { theme, file })
}

const DARK: &str = r##"
name = "Dark"
[background]
kind = "solid"
color = "#0b0f14"
[[cards]]
kind = "value"
source = "cpu_usage"
text = "CPU"
x = 100
y = 90
size = 120
color = "#4fc3f7"
[[cards]]
kind = "value"
source = "gpu_usage"
text = "GPU"
x = 100
y = 270
size = 120
color = "#81c784"
[[cards]]
kind = "value"
source = "ram_usage"
text = "RAM"
x = 100
y = 450
size = 120
color = "#ffb74d"
[[cards]]
kind = "clock"
x = 1180
y = 90
size = 120
color = "#ffffff"
[[cards]]
kind = "value"
source = "cpu_temp"
text = "CPU"
x = 1180
y = 300
size = 64
color = "#b0bec5"
[[cards]]
kind = "value"
source = "gpu_temp"
text = "GPU"
x = 1180
y = 390
size = 64
color = "#b0bec5"
"##;

const AURORA: &str = r##"
name = "Aurora"
[background]
kind = "gradient"
color = "#1a1040"
color2 = "#06303a"
[[cards]]
kind = "value"
source = "cpu_usage"
text = "CPU"
x = 120
y = 140
size = 150
color = "#ffffff"
[[cards]]
kind = "value"
source = "gpu_usage"
text = "GPU"
x = 120
y = 340
size = 150
color = "#ffffff"
[[cards]]
kind = "value"
source = "ram_usage"
text = "RAM"
x = 860
y = 140
size = 150
color = "#ffffff"
[[cards]]
kind = "weekday"
x = 860
y = 360
size = 90
color = "#c5cae9"
[[cards]]
kind = "date"
x = 860
y = 470
size = 90
color = "#c5cae9"
"##;

const MONO: &str = r##"
name = "Mono"
[background]
kind = "solid"
color = "#000000"
[[cards]]
kind = "clock"
x = 475
y = 120
size = 300
color = "#f5f5f5"
[[cards]]
kind = "date"
x = 620
y = 470
size = 70
color = "#9e9e9e"
[[cards]]
kind = "value"
source = "cpu_temp"
text = "CPU"
x = 120
y = 600
size = 56
color = "#9e9e9e"
[[cards]]
kind = "value"
source = "gpu_temp"
text = "GPU"
x = 1000
y = 600
size = 56
color = "#9e9e9e"
"##;

/// Three small themes with no image files.
pub fn builtin() -> Vec<Theme> {
    [DARK, AURORA, MONO]
        .iter()
        .filter_map(|t| {
            Theme::parse(t)
                .inspect_err(|e| crate::system::log::error(&format!("built-in {e}")))
                .ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(extra: &str) -> String {
        format!("name = \"x\"\n[background]\nkind = \"solid\"\ncolor = \"#000000\"\n{extra}")
    }

    #[test]
    fn built_in_themes_parse() {
        assert_eq!(builtin().len(), 3);
    }

    #[test]
    fn malformed_themes_are_rejected_not_panicked_on() {
        let card = |c: &str| {
            with(&format!(
                "[[cards]]\nx = 0\ny = 0\nsize = 40\ncolor = \"#ffffff\"\n{c}"
            ))
        };
        for bad in [
            "".to_owned(),
            "name = ".to_owned(),
            "name = \"x\"\n[background]\nkind = \"video\"\n".to_owned(),
            "name = \"x\"\n[background]\nkind = \"solid\"\n".to_owned(),
            "name = \"x\"\n[background]\nkind = \"gradient\"\ncolor = \"#000000\"\n".to_owned(),
            "name = \"x\"\n[background]\nkind = \"image\"\n".to_owned(),
            with("extra = 1\n"),
            card("kind = \"gauge\""),
            card("kind = \"value\""),
            card("kind = \"clock\"\nsource = \"cpu_usage\""),
            card("kind = \"text\"\ntext = \"a\"\nsize = 9000"),
            card("kind = \"clock\"\ncolor = \"red\""),
            card("kind = \"text\"\ntext = \"a\"\ncolor = \"#ffffff\"\nx = 99999"),
        ] {
            assert!(Theme::parse(&bad).is_err(), "accepted: {bad}");
        }
    }

    #[test]
    fn a_theme_cannot_reach_outside_its_folder() {
        let root = std::env::temp_dir().join(format!("sysvane-theme-{}", std::process::id()));
        let dir = root.join("t");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(root.join("secret.png"), b"x").unwrap();
        let theme =
            |file: &str| format!("name = \"x\"\n[background]\nkind = \"image\"\nfile = {file:?}\n");
        for file in [
            "../secret.png",
            "..\\secret.png",
            "C:\\Windows\\win.ini",
            "/etc/passwd",
            "",
        ] {
            std::fs::write(dir.join("theme.toml"), theme(file)).unwrap();
            assert!(load(&dir).is_err(), "accepted {file}");
        }
        std::fs::write(dir.join("bg.png"), b"x").unwrap();
        std::fs::write(dir.join("theme.toml"), theme("bg.png")).unwrap();
        assert!(load(&dir).unwrap().file.is_some());
        std::fs::write(dir.join("theme.toml"), vec![b'#'; 70_000]).unwrap();
        assert!(load(&dir).is_err(), "huge theme.toml");
        let _ = std::fs::remove_dir_all(root);
    }
}
