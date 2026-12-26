//! The GPUI UI of SysVane. It only reads what the core sends; it never touches hardware.
// Debug builds too: started from the tray or by a tool, they would open a terminal window.
#![windows_subsystem = "windows"]

mod bench;
mod command;
mod host;
mod i18n;
mod link;
mod pages;
mod prefs;
mod shell;
mod store;
mod theme;
mod widgets;

use gpui_kit::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| {
        let at = args.iter().position(|a| a == name)?;
        args.get(at + 1).map(String::as_str)
    };
    let prefs_file = prefs::path();
    let saved = prefs_file.as_deref().map(prefs::Prefs::load);
    let saved = saved.unwrap_or_default();
    // A command line choice wins for this run; it is saved only if the user then changes something.
    let scheme = theme::Scheme::parse(option("--theme").unwrap_or(&saved.theme));
    let lang = i18n::Lang::parse(option("--lang").unwrap_or(&saved.lang));
    let measure = option("--bench").map(|v| if v == "list" { "list" } else { "overview" });
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // Required so closing the window during elevation can wait before exiting (R1).
            cx.set_quit_mode(QuitMode::Explicit);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    if let Some(done) = shell::elevation_done_rx(cx) {
                        cx.spawn(async move |cx| {
                            // Window is already closed; wait until `restart_elevated` returns (capped at 35 s).
                            let _ = done.recv().await;
                            cx.update(|cx| cx.quit());
                        })
                        .detach();
                    } else {
                        cx.quit();
                    }
                }
            })
            .detach();
            let store = store::start(
                scheme,
                lang,
                saved.effective_hidden_columns(),
                saved.dismissed_quarantined.clone(),
                prefs_file.clone(),
                cx,
            );
            let options = WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("SysVane".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::centered(None, size(px(1200.), px(800.)), cx)),
                window_min_size: Some(size(px(720.), px(480.))),
                ..Default::default()
            };
            if measure == Some("list") {
                gpui_kit::open_window(options, cx, move |window, cx| {
                    theme::apply(scheme, window, cx);
                    let scroll = UniformListScrollHandle::new();
                    bench::run(store, Some(scroll.clone()), window, "list");
                    cx.new(|_| bench::List { scroll })
                })
                .detach_and_log_err(cx);
            } else {
                gpui_kit::open_window(options, cx, move |window, cx| {
                    if let Some(name) = measure {
                        bench::run(store.clone(), None, window, name);
                    }
                    cx.new(|cx| shell::Shell::new(store, window, cx))
                })
                .detach_and_log_err(cx);
            }
        });
}
