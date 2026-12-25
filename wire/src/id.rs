//! Validated, wire-safe identifiers shared between `sysvane-core` and UIs.
//! Custom `Deserialize` impls reject malformed strings right at the command-pipe boundary.

use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

/// Maximum length of a `StableId` in bytes.
pub const MAX_STABLE_ID_LEN: usize = 96;
/// Maximum length of a `SettingKey` in bytes.
pub const MAX_SETTING_KEY_LEN: usize = 64;

/// Deterministic 32-bit FNV-1a hash used only to avoid collisions when truncating long hardware serials.
fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// Device identifier that stays stable across restarts, port moves, and scan-order changes.
/// Allowed characters: ASCII letters, digits, and `: _ - . #`.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(transparent)]
pub struct StableId(String);

impl StableId {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let valid = !s.is_empty()
            && s.len() <= MAX_STABLE_ID_LEN
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.' | b'#')
            });
        if valid {
            Ok(Self(s))
        } else {
            Err(format!("invalid stable device id: {s:?}"))
        }
    }

    /// Creates a `StableId` from a known-valid literal. Panics only on programming bugs.
    pub fn new(raw: &str) -> Self {
        Self::parse(raw).expect("valid stable id")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Builds a safe lowercase ASCII segment from arbitrary hardware text (invalid chars become `-`).
    pub fn sanitize_segment(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut prev_dash = false;
        for b in raw.bytes() {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' {
                out.push((b as char).to_ascii_lowercase());
                prev_dash = false;
            } else if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        }
        while out.ends_with('-') {
            out.pop();
        }
        if out.is_empty() {
            "unknown".to_owned()
        } else {
            out
        }
    }

    /// Builds a `StableId` from untrusted hardware data (`prefix` + `segment`).
    /// Never panics: if the result exceeds `MAX_STABLE_ID_LEN`, it truncates `segment` and appends
    /// an 8-hex-digit hash suffix so distinct long serials remain distinct.
    pub fn from_parts(prefix: &str, segment: &str) -> Self {
        let clean_prefix = Self::sanitize_prefix(prefix);
        let clean_seg = Self::sanitize_segment(segment);
        let full = format!("{clean_prefix}:{clean_seg}");
        if full.len() <= MAX_STABLE_ID_LEN {
            return Self(full);
        }
        let hash = format!("-{:08x}", fnv1a_32(segment.as_bytes()));
        let keep = MAX_STABLE_ID_LEN.saturating_sub(clean_prefix.len() + 1 + hash.len());
        let mut head = clean_seg[..keep.min(clean_seg.len())].to_owned();
        while head.ends_with('-') {
            head.pop();
        }
        Self(format!("{clean_prefix}:{head}{hash}"))
    }

    /// Stable ID for a paired child logical device attached to this parent (e.g. `hid:0b05:1ace#pid-1b05`).
    /// Never panics and ALWAYS preserves the `#<child>` suffix, truncating/hashing the parent prefix if needed.
    pub fn child(&self, child_key: &str) -> Self {
        let clean_child = Self::sanitize_segment(child_key);
        let full = format!("{}#{clean_child}", self.0);
        if full.len() <= MAX_STABLE_ID_LEN {
            return Self(full);
        }
        // Keep room for `#<child>`, truncating parent with a short hash so distinct long parents stay distinct.
        let suffix_reserve = 1 + clean_child.len();
        let child_part = if suffix_reserve > MAX_STABLE_ID_LEN / 2 {
            let h = format!("-{:08x}", fnv1a_32(child_key.as_bytes()));
            let keep = (MAX_STABLE_ID_LEN / 2).saturating_sub(1 + h.len());
            format!("{}{h}", &clean_child[..keep.min(clean_child.len())])
        } else {
            clean_child
        };
        let parent_budget = MAX_STABLE_ID_LEN.saturating_sub(1 + child_part.len());
        let p_hash = format!("-{:08x}", fnv1a_32(self.0.as_bytes()));
        let p_keep = parent_budget.saturating_sub(p_hash.len());
        let mut parent_head = self.0[..p_keep.min(self.0.len())].to_owned();
        while parent_head.ends_with(['-', ':', '#', '.']) {
            parent_head.pop();
        }
        Self(format!("{parent_head}{p_hash}#{child_part}"))
    }

    fn sanitize_prefix(raw: &str) -> String {
        let mut out: String = raw
            .bytes()
            .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
            .map(|b| (b as char).to_ascii_lowercase())
            .collect();
        while out.ends_with(':') {
            out.pop();
        }
        if out.is_empty() {
            "dev".to_owned()
        } else if out.len() > 32 {
            out.truncate(32);
            out
        } else {
            out
        }
    }
}

impl<'de> Deserialize<'de> for StableId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(raw).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for StableId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for StableId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Stable setting key used with `ControlId::Setting(key)` for generic peripheral settings
/// (`sidetone`, `mic_volume`, `auto_off`, `eq_preset`, `dpi`, `polling_rate`, `sleep_timeout`, ...).
#[derive(Serialize, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(transparent)]
pub struct SettingKey(String);

impl SettingKey {
    pub fn parse(raw: impl Into<String>) -> Result<Self, String> {
        let s = raw.into();
        let valid = !s.is_empty()
            && s.len() <= MAX_SETTING_KEY_LEN
            && s.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
            });
        if valid {
            Ok(Self(s))
        } else {
            Err(format!("invalid setting key: {s:?}"))
        }
    }

    pub fn new(raw: &str) -> Self {
        Self::parse(raw).expect("valid setting key")
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for SettingKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(raw).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for SettingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for SettingKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
