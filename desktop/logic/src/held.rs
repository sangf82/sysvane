//! What a slider shows while the device has not caught up: `components/Slider.tsx`.

use std::time::Duration;

/// How long a sent value is kept when the device never reports it.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Held {
    value: Option<i64>,
    sent: Option<Duration>,
}

impl Held {
    /// The user is choosing: snapshots do not move the control.
    pub fn drag(&mut self, value: i64) {
        (self.value, self.sent) = (Some(value), None);
    }

    /// The value was sent at `now`, a time on any clock that only goes forward.
    pub fn release(&mut self, value: i64, now: Duration) {
        (self.value, self.sent) = (Some(value), Some(now));
    }

    /// The command failed: show the device's value again.
    pub fn cancel(&mut self) {
        (self.value, self.sent) = (None, None);
    }

    /// The value to show, given what the latest snapshot says.
    pub fn shown(&mut self, device: i64, now: Duration) -> i64 {
        if let (Some(value), Some(sent)) = (self.value, self.sent)
            && (value == device || now.saturating_sub(sent) >= PATIENCE)
        {
            self.cancel();
        }
        self.value.unwrap_or(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_value_outlives_stale_snapshots() {
        let at = Duration::from_secs;
        let mut held = Held::default();
        assert_eq!(held.shown(10, at(0)), 10);
        held.drag(40);
        assert_eq!(held.shown(10, at(100)), 40);
        held.release(50, at(100));
        assert_eq!(held.shown(10, at(101)), 50);
        assert_eq!(held.shown(50, at(102)), 50);
        assert_eq!(held.shown(20, at(103)), 20);
        held.release(70, at(103));
        assert_eq!(held.shown(20, at(106)), 20);
    }
}
