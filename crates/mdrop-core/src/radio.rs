//! Whether AirDrop is on, and what it has noticed.

use serde::Serialize;
use std::time::{Duration, Instant};

/// Devices repeat their signal many times a second while they want to share.
const STILL_NEARBY: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "message", rename_all = "snake_case")]
pub enum RadioState {
    Off,
    On,
    /// On, and a device close by wants to share.
    Nearby,
    Error(String),
}

#[derive(Debug, Default)]
pub struct Radio {
    on: bool,
    error: Option<String>,
    last_heard: Option<Instant>,
}

impl Radio {
    /// Records the result of turning AirDrop on or off. The error is shown to
    /// the user as it is.
    pub fn turn(&mut self, result: Result<bool, String>) {
        *self = match result {
            Ok(on) => Self { on, ..Self::default() },
            Err(error) => Self { error: Some(error), ..Self::default() },
        };
    }

    /// Takes in one signal. Returns true if that changes what the user sees.
    pub fn heard(&mut self, now: Instant) -> bool {
        if !self.on {
            return false;
        }
        let news = self.state(now) != RadioState::Nearby;
        self.last_heard = Some(now);
        news
    }

    pub fn state(&self, now: Instant) -> RadioState {
        match (&self.error, self.on) {
            (Some(error), _) => RadioState::Error(error.clone()),
            (None, false) => RadioState::Off,
            (None, true) => match self.last_heard {
                Some(at) if now.saturating_duration_since(at) <= STILL_NEARBY => RadioState::Nearby,
                _ => RadioState::On,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_state_json() {
        let json = |state| serde_json::to_string(&state).unwrap();
        assert_eq!(json(RadioState::Off), r#"{"state":"off"}"#);
        assert_eq!(
            json(RadioState::Error("No card".into())),
            r#"{"state":"error","message":"No card"}"#
        );
    }

    #[test]
    fn a_device_is_nearby_only_while_it_signals() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut radio = Radio::default();
        assert_eq!(radio.state(start), RadioState::Off);

        radio.turn(Ok(true));
        assert_eq!(radio.state(start), RadioState::On);
        assert!(radio.heard(start), "the first signal is news");
        assert!(!radio.heard(after(1)), "the next ones are not");
        assert_eq!(radio.state(after(8)), RadioState::Nearby);
        assert_eq!(radio.state(after(10)), RadioState::On);
        assert!(radio.heard(after(20)), "it came back");
    }

    #[test]
    fn turning_off_forgets_devices_and_late_signals() {
        let now = Instant::now();
        let mut radio = Radio::default();
        radio.turn(Ok(true));
        radio.heard(now);
        radio.turn(Ok(false));
        assert!(!radio.heard(now));
        assert_eq!(radio.state(now), RadioState::Off);
        radio.turn(Ok(true));
        assert_eq!(radio.state(now), RadioState::On);
    }

    #[test]
    fn a_failure_stays_visible_until_the_next_try() {
        let mut radio = Radio::default();
        radio.turn(Err("Bluetooth is off.".into()));
        assert_eq!(radio.state(Instant::now()), RadioState::Error("Bluetooth is off.".into()));
        radio.turn(Ok(true));
        assert_eq!(radio.state(Instant::now()), RadioState::On);
    }
}
