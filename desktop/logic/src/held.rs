//! What a slider shows while the device has not caught up: `components/Slider.tsx`.

use std::time::Duration;

/// How long a sent value is kept when the device never reports it.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Held {
    value: Option<i64>,
    sent: Option<Duration>,
    /// Counts gestures, so a late answer to an old one is ignored.
    gesture: u64,
}

impl Held {
    /// The user is choosing: snapshots do not move the control.
    pub fn drag(&mut self, value: i64) {
        self.gesture += 1;
        (self.value, self.sent) = (Some(value), None);
    }

    /// The value was sent at `now`, a time on any clock that only goes forward.
    /// Returns the ticket to give `answered` when the command's result arrives.
    pub fn release(&mut self, value: i64, now: Duration) -> u64 {
        self.gesture += 1;
        (self.value, self.sent) = (Some(value), Some(now));
        self.gesture
    }

    /// False when the user has moved the control since: ignore that result. A failure lets go of
    /// the value, so the device's shows again.
    pub fn answered(&mut self, ticket: u64, ok: bool) -> bool {
        let current = ticket == self.gesture;
        if current && !ok {
            (self.value, self.sent) = (None, None);
        }
        current
    }

    /// Drops any dragged or pending value and advances the gesture counter so late replies
    /// to earlier gestures cannot clear a newer value.
    pub fn cancel(&mut self) {
        self.gesture += 1;
        (self.value, self.sent) = (None, None);
    }

    /// The value to show, given what the latest snapshot says.
    pub fn shown(&mut self, device: i64, now: Duration) -> i64 {
        if let (Some(value), Some(sent)) = (self.value, self.sent)
            && (value == device || now.saturating_sub(sent) >= PATIENCE)
        {
            (self.value, self.sent) = (None, None);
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

    #[test]
    fn only_the_latest_gesture_is_answered() {
        let at = Duration::from_secs;
        let mut held = Held::default();
        let first = held.release(40, at(0));
        held.drag(60);
        assert!(!held.answered(first, false));
        assert_eq!(held.shown(10, at(1)), 60);
        let second = held.release(60, at(1));
        assert!(held.answered(second, true));
        assert_eq!(held.shown(10, at(2)), 60);
        assert!(held.answered(second, false));
        assert_eq!(held.shown(10, at(2)), 10);
    }

    #[test]
    fn cancel_advances_gesture_so_late_reply_cannot_clear_new_value() {
        let at = Duration::from_secs;
        let mut held = Held::default();
        let old = held.release(40, at(0));
        held.cancel();
        assert_eq!(held.shown(10, at(1)), 10);
        let next = held.release(70, at(2));
        assert!(next > old);
        assert!(!held.answered(old, false));
        assert_eq!(held.shown(10, at(3)), 70);
    }
}
