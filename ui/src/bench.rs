//! `--bench overview|list`: how long one full frame takes to lay out and paint, printed as median
//! and p95, then the app quits. `list` is 400 rows scrolling: the pattern for long lists.

use crate::store::Store;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::time::Instant;

const ROWS: usize = 400;
const FRAMES: usize = 300;

pub struct List {
    pub scroll: UniformListScrollHandle,
}

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line = cx.theme().muted;
        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                uniform_list("rows", ROWS, move |range, _, _| {
                    range
                        .map(|i| {
                            // The id is the row's own key, never its position: a context menu
                            // is bound to the id, and a re-sorted list would move it to
                            // another process. Take the menu's target (PID) when it opens.
                            let key = SharedString::from(format!("process-{i}.exe"));
                            div()
                                .id(key.clone())
                                .flex()
                                .gap_2()
                                .px_4()
                                .h(px(28.))
                                .items_center()
                                .border_b_1()
                                .border_color(line)
                                .child(div().flex_1().child(key))
                                .child(div().w(px(96.)).child(format!("{}.{}%", i % 37, i % 10)))
                                .child(div().w(px(96.)).child(format!("{} MiB", 900 - i)))
                        })
                        .collect()
                })
                .track_scroll(&self.scroll)
                .size_full(),
            )
    }
}

pub fn run(
    store: Entity<Store>,
    list: Option<UniformListScrollHandle>,
    window: &mut Window,
    name: &'static str,
) {
    step(store, list, name, 0, Vec::with_capacity(FRAMES), window);
}

fn step(
    store: Entity<Store>,
    list: Option<UniformListScrollHandle>,
    name: &'static str,
    waited: usize,
    mut times: Vec<f64>,
    window: &mut Window,
) {
    window.on_next_frame(move |window, cx| {
        // The first frames wait for data and warm the glyph cache.
        let ready = store.read(cx).snap.is_some() && waited >= 180;
        if ready {
            if let Some(list) = &list {
                list.scroll_to_item((times.len() * 3) % ROWS, ScrollStrategy::Top);
            }
            window.refresh();
            let start = Instant::now();
            window.draw(cx).clear(cx);
            times.push(start.elapsed().as_secs_f64() * 1000.);
        } else {
            window.refresh();
        }
        if times.len() < FRAMES {
            step(store, list, name, waited + 1, times, window);
        } else {
            times.sort_by(f64::total_cmp);
            println!(
                "{name}: {FRAMES} frames, median {:.2} ms, p95 {:.2} ms, max {:.2} ms",
                times[FRAMES / 2],
                times[FRAMES * 95 / 100],
                times[FRAMES - 1],
            );
            cx.quit();
        }
    });
}
