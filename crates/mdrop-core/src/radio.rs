//! What the app knows about the AirDrop radio.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "message", rename_all = "snake_case")]
pub enum RadioState {
    NotInstalled,
    Off,
    Starting,
    On,
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_state_json() {
        let json = |state| serde_json::to_string(&state).unwrap();
        assert_eq!(json(RadioState::NotInstalled), r#"{"state":"not_installed"}"#);
        assert_eq!(
            json(RadioState::Error("No card".into())),
            r#"{"state":"error","message":"No card"}"#
        );
    }
}
