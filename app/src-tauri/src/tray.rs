use crate::commands::switch_airdrop;
use crate::{show_window, AppState};
use mdrop_core::radio::RadioState;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

struct AirDropItem(CheckMenuItem<Wry>);

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Mdrop", true, None::<&str>)?;
    let airdrop = CheckMenuItem::with_id(app, "airdrop", "AirDrop", true, false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Mdrop", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &airdrop, &separator, &quit])?;

    app.manage(AirDropItem(airdrop));

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Mdrop")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_window(app),
            "airdrop" => {
                let app = app.clone();
                std::thread::spawn(move || {
                    let on = matches!(app.state::<AppState>().airdrop.state(), RadioState::On | RadioState::Nearby);
                    switch_airdrop(&app, !on);
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Makes the tick in the tray menu match the switch.
pub fn show_airdrop(app: &AppHandle) {
    let on = matches!(app.state::<AppState>().airdrop.state(), RadioState::On | RadioState::Nearby);
    if let Some(item) = app.try_state::<AirDropItem>() {
        let _ = item.0.set_checked(on);
    }
}
