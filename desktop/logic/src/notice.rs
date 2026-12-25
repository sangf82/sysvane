//! Which one warning about the core a window shows: `lib/notice.ts`.

use sysvane_wire as wire;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Notice {
    NoAdmin,
}

impl Notice {
    /// English, which is also the i18n key.
    pub fn text(self) -> &'static str {
        match self {
            Notice::NoAdmin => {
                "The core has no administrator rights: CPU temperature is unavailable."
            }
        }
    }
}

/// Most important first. `data_dir_error` (protocol 11) and a missing PawnIO go below admin rights.
pub fn select(host: &wire::Host) -> Option<Notice> {
    (!host.admin).then_some(Notice::NoAdmin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_rights_are_reported_so_far() {
        let mut host = wire::sample().host;
        host.admin = true;
        assert_eq!(select(&host), None);
        host.admin = false;
        assert_eq!(select(&host), Some(Notice::NoAdmin));
    }
}
