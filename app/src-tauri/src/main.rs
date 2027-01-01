#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod tray;

use mdrop_core::args;
use mdrop_core::settings::Settings;
use mdrop_core::share::{self, ShareItem};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

struct AppState {
    settings_file: PathBuf,
    share_dir: PathBuf,
    settings: Mutex<Settings>,
    /// Shares from Explorer that the page hasn't collected yet.
    pending_share: Mutex<Vec<ShareItem>>,
}

fn main() {
    tauri::Builder::default()
        // Must come first: a second start hands over its arguments and exits.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            show_window(app);
            receive_share(app, &args);
        }))
        .plugin(tauri_plugin_autostart::init(
            Default::default(),
            Some(vec![args::HIDDEN]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::get_radio_state,
            commands::pick_files,
            commands::pick_folder,
            commands::summarize_paths,
            commands::take_pending_share,
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(|app| {
            let app = app.handle();
            let data_dir = app.path().local_data_dir()?.join("Mdrop");
            let settings_file = data_dir.join("settings.json");
            let pc_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
            let defaults = Settings::defaults(&pc_name, &app.path().download_dir()?);
            let settings = Settings::load(&settings_file, defaults);
            if let Err(error) = commands::apply_autostart(app, settings.start_with_windows) {
                eprintln!("could not update start with Windows: {error}");
            }
            app.manage(AppState {
                settings_file,
                share_dir: data_dir.join("share"),
                settings: Mutex::new(settings),
                pending_share: Mutex::default(),
            });
            tray::create(app)?;

            let args: Vec<String> = std::env::args().collect();
            if !args.iter().any(|arg| arg == args::HIDDEN) {
                show_window(app);
            }
            receive_share(app, &args);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Mdrop could not start");
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Collects a selection sent by Explorer. Measuring big folders takes time, so
/// this runs off the main thread.
fn receive_share(app: &AppHandle, args: &[String]) {
    let Some(list) = args::parse_share_arg(args) else {
        return;
    };
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        match share::take_list(&state.share_dir, &list) {
            Ok(paths) => {
                *state.pending_share.lock().unwrap() = share::summarize(&paths);
                let _ = app.emit("share-received", ());
            }
            Err(error) => eprintln!("could not read the shared files: {error}"),
        }
    });
}
