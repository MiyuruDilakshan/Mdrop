//! Calls the page can make.

use crate::{airdrop, AppState};
use mdrop_core::radio::RadioState;
use mdrop_core::settings::Settings;
use mdrop_core::inbox::Share;
use mdrop_core::share::{self, ShareItem};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::{DialogExt, FilePath};

#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

/// Errors are shown to the user beside the setting they changed.
#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    state: State<AppState>,
    mut settings: Settings,
) -> Result<(), String> {
    let mut current = state.settings.lock().unwrap();
    // The Settings page may have an old value for this.
    settings.airdrop_on = current.airdrop_on;
    settings.validate_change(&current).map_err(|error| error.to_string())?;
    if settings.start_with_windows != current.start_with_windows {
        apply_autostart(&app, settings.start_with_windows)
            .map_err(|error| format!("Windows didn't accept this change. {error}"))?;
    }
    settings
        .save(&state.settings_file)
        .map_err(|error| format!("Couldn't save your settings. {error}"))?;
    *current = settings;
    Ok(())
}

/// Explains why the save folder can't be used right now, if it can't.
#[tauri::command]
pub async fn check_save_dir(state: State<'_, AppState>) -> Result<Option<String>, ()> {
    let settings = state.settings.lock().unwrap().clone();
    Ok(settings.check_save_dir().err().map(|error| error.to_string()))
}

/// Registers with Windows on the first run only. After that, Windows is the
/// authority: the user may have turned Mdrop off in Task Manager.
pub fn sync_autostart(app: &AppHandle, first_run: bool) -> Result<(), Box<dyn std::error::Error>> {
    let state = app.state::<AppState>();
    let mut settings = state.settings.lock().unwrap();
    if first_run {
        apply_autostart(app, settings.start_with_windows)?;
        settings.save(&state.settings_file)?;
    } else if !cfg!(debug_assertions) {
        settings.start_with_windows = app.autolaunch().is_enabled()?;
    }
    Ok(())
}

/// Development builds never register themselves with Windows.
fn apply_autostart(
    app: &AppHandle,
    wanted: bool,
) -> Result<(), tauri_plugin_autostart::Error> {
    let autostart = app.autolaunch();
    if cfg!(debug_assertions) || autostart.is_enabled()? == wanted {
        return Ok(());
    }
    if wanted {
        autostart.enable()
    } else {
        autostart.disable()
    }
}

#[tauri::command]
pub fn get_radio_state(state: State<AppState>) -> RadioState {
    state.airdrop.state()
}

/// Off the main thread, because Windows may take a moment to start Bluetooth.
#[tauri::command]
pub async fn set_airdrop(app: AppHandle, on: bool) -> RadioState {
    switch_airdrop(&app, on)
}

/// Turns AirDrop on or off and remembers it for the next start.
pub fn switch_airdrop(app: &AppHandle, on: bool) -> RadioState {
    let result = airdrop::turn(app, on);
    let state = app.state::<AppState>();
    let mut settings = state.settings.lock().unwrap();
    settings.airdrop_on = on;
    if let Err(error) = settings.save(&state.settings_file) {
        eprintln!("could not remember the AirDrop switch: {error}");
    }
    result
}

#[tauri::command]
pub async fn pick_files(window: WebviewWindow) -> Vec<PathBuf> {
    let picked = window.dialog().file().set_parent(&window).blocking_pick_files();
    to_paths(picked.unwrap_or_default())
}

#[tauri::command]
pub async fn pick_folder(window: WebviewWindow) -> Vec<PathBuf> {
    let picked = window.dialog().file().set_parent(&window).blocking_pick_folder();
    to_paths(picked.into_iter().collect())
}

fn to_paths(picked: Vec<FilePath>) -> Vec<PathBuf> {
    picked.into_iter().filter_map(|path| path.into_path().ok()).collect()
}

#[tauri::command]
pub async fn summarize_paths(paths: Vec<PathBuf>) -> Vec<ShareItem> {
    share::summarize(&paths)
}

#[tauri::command]
pub fn take_pending_share(state: State<AppState>) -> Option<Share> {
    state.inbox.take()
}
