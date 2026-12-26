//! English is the source text and the key; `locales/vi.json` holds the Vietnamese, shared with the
//! React UI. `build.rs` turns it into a `match`, so nothing is parsed or allocated at run time.

use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

include!(concat!(env!("OUT_DIR"), "/vi.rs"));

static VIETNAMESE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Lang {
    /// Follows the Windows display language.
    #[default]
    Auto,
    En,
    Vi,
}

impl Lang {
    /// Anything unknown is `Auto`.
    pub fn parse(name: &str) -> Self {
        match name {
            "en" => Self::En,
            "vi" => Self::Vi,
            _ => Self::Auto,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::En => "en",
            Self::Vi => "vi",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::En,
            Self::En => Self::Vi,
            Self::Vi => Self::Auto,
        }
    }

    /// Language names are written in their own language.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => t("Auto"),
            Self::En => "English",
            Self::Vi => "Tiếng Việt",
        }
    }

    pub fn apply(self) {
        let vietnamese = match self {
            // SAFETY: no arguments; the low ten bits are the primary language, 0x2A Vietnamese.
            Self::Auto => (unsafe { GetUserDefaultUILanguage() } & 0x3ff) == 0x2a,
            Self::En => false,
            Self::Vi => true,
        };
        VIETNAMESE.store(vietnamese, Ordering::Relaxed);
        gpui_kit::component::set_locale(if vietnamese { "vi" } else { "en" });
    }
}

/// The text in the chosen language.
pub fn t(en: &'static str) -> &'static str {
    // Catches keys that reach here through a variable, which the source scan cannot see.
    debug_assert!(vi(en).is_some(), "not in locales/vi.json: {en:?}");
    if VIETNAMESE.load(Ordering::Relaxed) {
        vi(en).unwrap_or(en)
    } else {
        en
    }
}

/// Like `t`, for labels that may come from a device descriptor at run time.
pub fn t_str(en: &str) -> &str {
    if VIETNAMESE.load(Ordering::Relaxed) {
        vi(en).unwrap_or(en)
    } else {
        en
    }
}

/// `t` with `{name}` placeholders filled in.
pub fn tf(en: &'static str, values: &[(&str, &str)]) -> String {
    fill(t(en), values)
}

/// One pass, so a value holding braces is not filled again.
fn fill(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let found = values.iter().find(|(name, _)| {
            rest[1..]
                .strip_prefix(name)
                .is_some_and(|tail| tail.starts_with('}'))
        });
        match found {
            Some((name, value)) => {
                out.push_str(value);
                rest = &rest[name.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the list of pairs is large and `test` may be shadowed elsewhere.
    use super::{PAIRS, fill, vi};
    use crate::pages::PAGES;
    use crate::theme::Scheme;
    use std::path::Path;
    use sysvane_ui_logic::notice::Notice;

    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(name, _)| name))
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn a_translation_keeps_the_placeholders() {
        for (en, vi) in PAIRS {
            assert_eq!(placeholders(en), placeholders(vi), "{en}");
        }
    }

    /// The first argument of every `t(` and `tf(` call in `text`, when it is a literal.
    fn keys(text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for call in ["t(", "tf("] {
            for (at, _) in text.match_indices(call) {
                let before = text[..at].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let rest = text[at + call.len()..].trim_start();
                if let Some(literal) = rest.strip_prefix('"') {
                    out.push(unescape(literal));
                }
            }
        }
        out
    }

    /// A Rust string literal's text, from just after its opening quote to its closing one.
    fn unescape(literal: &str) -> String {
        let mut out = String::new();
        let mut chars = literal.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some(other) => out.push(other),
                    None => break,
                },
                c => out.push(c),
            }
        }
        out
    }

    #[test]
    fn a_key_with_quotes_is_read_whole() {
        assert_eq!(keys(r#"t("a \"b\" c")"#), [r#"a "b" c"#]);
    }

    #[test]
    fn every_key_has_a_translation() {
        fn walk(dir: &Path, missing: &mut Vec<String>, seen: &mut usize) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, missing, seen);
                } else if !path.ends_with("i18n.rs") {
                    for key in keys(&std::fs::read_to_string(&path).unwrap()) {
                        *seen += 1;
                        if vi(&key).is_none() {
                            missing.push(key);
                        }
                    }
                }
            }
        }
        let (mut missing, mut seen) = (Vec::new(), 0);
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut missing,
            &mut seen,
        );
        assert!(seen > 50, "the scan found only {seen} calls");
        // Keys that reach `t` through a variable.
        let pages = PAGES.iter().flat_map(|p| [p.label, p.group]);
        let schemes = [Scheme::System, Scheme::Light, Scheme::Dark].map(Scheme::label);
        for key in pages
            .chain(schemes)
            .chain([Notice::NoAdmin.text(), "CPU", "Memory", "Auto"])
        {
            if !key.is_empty() && vi(key).is_none() {
                missing.push(key.to_string());
            }
        }
        assert!(missing.is_empty(), "not in locales/vi.json: {missing:?}");
    }

    #[test]
    fn placeholders_are_filled_once() {
        let values = [("a", "{b}"), ("b", "2")];
        assert_eq!(fill("{a} of {b}, {c} {", &values), "{b} of 2, {c} {");
    }
}
