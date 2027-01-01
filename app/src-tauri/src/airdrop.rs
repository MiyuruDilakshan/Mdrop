//! The AirDrop switch.
//!
//! On means listening over Bluetooth for devices that want to share. Nothing
//! here touches Wi-Fi.

use crate::{tray, AppState};
use mdrop_airdrop::bluetooth::Listener;
use mdrop_core::radio::{Radio, RadioState};
use std::sync::Mutex;
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub struct AirDrop {
    radio: Mutex<Radio>,
    /// Also keeps two switch changes from running at once.
    listener: Mutex<Option<Listener>>,
}

impl AirDrop {
    pub fn state(&self) -> RadioState {
        self.radio.lock().unwrap().state(Instant::now())
    }
}

pub fn turn(app: &AppHandle, on: bool) -> RadioState {
    let state = app.state::<AppState>();
    let mut listener = state.airdrop.listener.lock().unwrap();
    *listener = None;
    let result = if on { listen(app).map(Some) } else { Ok(None) };
    let outcome = match result {
        Ok(new) => {
            *listener = new;
            Ok(on)
        }
        Err(error) => Err(format!("Bluetooth didn't start. {}", error.message())),
    };
    state.airdrop.radio.lock().unwrap().turn(outcome);
    drop(listener);
    changed(app);
    state.airdrop.state()
}

fn listen(app: &AppHandle) -> windows::core::Result<Listener> {
    let (heard, stopped) = (app.clone(), app.clone());
    Listener::start(
        move |_| {
            let news = heard.state::<AppState>().airdrop.radio.lock().unwrap().heard(Instant::now());
            if news {
                changed(&heard);
            }
        },
        move || {
            let message = "Bluetooth is off. Turn it on in Windows, then switch AirDrop on again.";
            stopped.state::<AppState>().airdrop.radio.lock().unwrap().turn(Err(message.into()));
            changed(&stopped);
        },
    )
}

/// Brings the page and the tray up to date.
fn changed(app: &AppHandle) {
    tray::show_airdrop(app);
    let _ = app.emit("radio-changed", ());
}
