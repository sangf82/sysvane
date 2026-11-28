mod core_proc;
mod icon;
mod lcd;
mod relay;
mod window;

use sysvane_wire::FLYOUT_ARG;
use tauri::Manager;

pub fn run() {
    let flyout = std::env::args().any(|a| a == FLYOUT_ARG);
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .manage(window::Flyout(flyout))
        .manage(core_proc::CoreStart::default())
        .manage(lcd::Picked::default())
        .invoke_handler(tauri::generate_handler![
            window::is_flyout,
            window::open_dashboard,
            window::close_flyout,
            window::open_log_folder,
            window::identify_monitor,
            core_proc::start_core,
            core_proc::core_start_status,
            relay::send_command,
            core_proc::restart_core_elevated,
            icon::exe_icon,
            lcd::lcd_preview,
            lcd::lcd_pick_image,
            lcd::lcd_picked_image,
            lcd::lcd_stage_image
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            std::thread::spawn(move || relay::pump(handle));
            if let Some(win) = app.get_webview_window("main") {
                if flyout {
                    window::place_flyout(app.handle(), &win);
                }
                // Same colours as the canvas in index.html, so the native window is not white before the page paints.
                let dark = win.theme().is_ok_and(|t| t == tauri::Theme::Dark);
                let bg = if dark {
                    (28, 28, 28, 255)
                } else {
                    (255, 255, 255, 255)
                };
                let _ = win.set_background_color(Some(bg.into()));
                let _ = win.show();
                let _ = win.set_focus();
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                lcd::cleanup_staged();
            }
        });
}
