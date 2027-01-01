#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod airdrop;
mod commands;
mod tray;

use mdrop_core::inbox::ShareInbox;
use mdrop_core::settings::Settings;
use mdrop_core::{args, share};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

struct AppState {
    settings_file: PathBuf,
    share_dir: PathBuf,
    settings: Mutex<Settings>,
    inbox: ShareInbox,
    airdrop: airdrop::AirDrop,
    /// Set when something asks for the window before it exists.
    show_when_ready: AtomicBool,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data_dir = dirs::data_local_dir().expect("Windows has a local app data folder").join("Mdrop");
    let settings_file = data_dir.join("settings.json");
    let first_run = !settings_file.exists();
    let pc_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows PC".into());
    let downloads = dirs::download_dir().unwrap_or_else(|| data_dir.clone());
    let settings = Settings::load(&settings_file, Settings::defaults(&pc_name, &downloads));
    let hidden = args.iter().any(|arg| arg == args::HIDDEN);

    tauri::Builder::default()
        // Ready before anything else: another start can hand over a share while
        // the window is still being created.
        .manage(AppState {
            settings_file,
            share_dir: data_dir.join("share"),
            settings: Mutex::new(settings),
            inbox: ShareInbox::default(),
            airdrop: airdrop::AirDrop::default(),
            show_when_ready: AtomicBool::new(!hidden),
        })
        // Must be the first plugin: a second start hands over its arguments and exits.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            show_window(app);
            receive_share(app, &args);
        }))
        .plugin(tauri_plugin_autostart::init(Default::default(), Some(vec![args::HIDDEN])))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::check_save_dir,
            commands::get_radio_state,
            commands::set_airdrop,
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
        .setup(move |app| {
            let app = app.handle();
            if let Err(error) = commands::sync_autostart(app, first_run) {
                eprintln!("could not check start with Windows: {error}");
            }
            tray::create(app)?;
            let on = app.state::<AppState>().settings.lock().unwrap().airdrop_on;
            if on {
                airdrop::turn(app, true);
            }
            receive_share(app, &args);
            if app.state::<AppState>().show_when_ready.load(Ordering::SeqCst) {
                show_window(app);
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Mdrop could not start");
}

fn show_window(app: &AppHandle) {
    app.state::<AppState>().show_when_ready.store(true, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Collects a selection sent by Explorer. Names appear at once and folder sizes
/// follow, off the main thread.
fn receive_share(app: &AppHandle, args: &[String]) {
    let Some(list) = args::parse_share_arg(args) else {
        return;
    };
    let id = app.state::<AppState>().inbox.begin();
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let paths = match share::take_list(&state.share_dir, &list) {
            Ok(paths) => paths,
            Err(error) => return eprintln!("could not read the shared files: {error}"),
        };
        for describe in [share::outline, share::summarize] {
            if !state.inbox.deliver(id, describe(&paths)) {
                return;
            }
            let _ = app.emit("share-received", ());
        }
    });
}
