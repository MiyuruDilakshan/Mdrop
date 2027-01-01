//! Calls the page can make.

use crate::AppState;
use mdrop_core::radio::RadioState;
use mdrop_core::settings::Settings;
use mdrop_core::share::{self, ShareItem};
use std::path::PathBuf;
use tauri::{AppHandle, State, WebviewWindow};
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
    settings: Settings,
) -> Result<(), String> {
    settings.validate().map_err(|error| error.to_string())?;
    let mut current = state.settings.lock().unwrap();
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

/// Development builds never register themselves with Windows.
pub fn apply_autostart(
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
pub fn get_radio_state() -> RadioState {
    RadioState::NotInstalled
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
pub fn take_pending_share(state: State<AppState>) -> Vec<ShareItem> {
    std::mem::take(&mut state.pending_share.lock().unwrap())
}
