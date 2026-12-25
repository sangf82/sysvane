//! The GPUI UI of SysVane. It only reads what the core sends; it never touches hardware.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod link;
mod logic;
mod pages;
mod shell;
mod store;
mod theme;
mod widgets;

use gpui_kit::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scheme = theme::Scheme::from_args(&args);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let store = store::start(cx);
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("SysVane".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::centered(None, size(px(1200.), px(800.)), cx)),
                window_min_size: Some(size(px(720.), px(480.))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| shell::Shell::new(store, scheme, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
