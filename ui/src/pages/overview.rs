//! Same content as `desktop/src/pages/Overview.tsx`.

use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::{heat, strong_border};
use crate::widgets::{Scroll, bar, chart, graph, meter, muted, panel, row, said, stat};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sysvane_ui_logic::format;
use sysvane_ui_logic::metrics::{self, percent_of, res};
use sysvane_ui_logic::series::{History, key};
use sysvane_wire::{Gpu, Snapshot};

/// Widths of the page content, as the container queries in `styles.css`.
const THREE_COLUMNS: f32 = 1040.;
const TWO_COLUMNS: f32 = 720.;
const MAX_WIDTH: f32 = 1360.;
/// The sidebar and the page padding.
const AROUND: f32 = 188. + 48.;

struct Overview {
    store: Entity<Store>,
    scroll: Scroll,
    by_mem: bool,
    descending: bool,
}

pub fn build(store: Entity<Store>, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        follow(&store, PageId::Overview, cx, |_, _, _| {});
        Overview {
            store,
            scroll: Scroll::new(cx),
            by_mem: false,
            descending: true,
        }
    })
    .into()
}

fn bytes(v: u64) -> String {
    format::bytes(v as f64)
}

fn rate(v: u64) -> String {
    format::rate(v as f64)
}

fn pct(v: f64) -> String {
    format::pct(v, 0)
}

fn temp(c: f32) -> String {
    format::temp(c.into())
}

fn of(a: String, b: String) -> String {
    tf("{a} of {b}", &[("a", &a), ("b", &b)])
}

fn series<'a>(h: &'a History, key: &str) -> &'a [f64] {
    h.get(key).map_or(&[], Vec::as_slice)
}

/// Two series on one scale: the first grows up from the middle, the second hangs below it.
fn mirrored(up: &[f64], down: &[f64], max: f64, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex_1()
                .child(graph(up, max, false, cx.theme().primary)),
        )
        .child(
            div()
                .flex_1()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(graph(down, max, true, cx.theme().muted_foreground)),
        )
}

/// A key square and a value, under or beside a plot.
fn keyed(id: &'static str, color: Hsla, label: &str, value: String, cx: &App) -> Stateful<Div> {
    said(id, format!("{label}: {value}"))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .size_2()
                        .rounded(px(2.))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(color),
                )
                .child(muted(label.to_string(), cx)),
        )
        .child(div().font_weight(FontWeight::MEDIUM).child(value))
}

impl Overview {
    /// A panel heading whose title opens the matching Performance view.
    fn head(&self, title: String, sub: String, resource: Option<String>, cx: &App) -> Div {
        let title = SharedString::from(title);
        let name: AnyElement = match resource {
            Some(resource) => {
                let store = self.store.clone();
                Button::new(SharedString::from(format!("open-{resource}")))
                    .text()
                    .accessibility_label(title.clone())
                    // Not the link variant: its underline paints over Vietnamese dots below.
                    .child(
                        div()
                            .border_b_1()
                            .border_color(cx.theme().muted_foreground)
                            .child(title),
                    )
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.open(PageId::Performance, resource.clone(), cx)
                        })
                    })
                    .into_any_element()
            }
            None => div().child(title).into_any_element(),
        };
        row(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(name),
            muted(sub, cx).min_w_0().truncate(),
        )
    }

    /// `width` is the panel's inner width, for what fits under each core.
    fn cpu(&self, s: &Snapshot, h: &History, width: f32, cx: &App) -> Stateful<Div> {
        let cpu = &s.cpu;
        let na = || t("n/a").to_string();
        panel("CPU", cx)
            .child(self.head("CPU".into(), cpu.name.clone(), Some(res::CPU.into()), cx))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat(t("Usage"), pct(cpu.usage.into()), cx))
                    .child(stat(
                        t("Clock speed"),
                        cpu.mhz.map_or_else(na, |m| format::ghz(m as f64)),
                        cx,
                    ))
                    .child(stat(
                        t("Temperature"),
                        metrics::cpu_temp(&s.temps).map_or_else(na, |t| temp(t.celsius)),
                        cx,
                    )),
            )
            .child(chart(
                t("Usage"),
                "100%".into(),
                graph(series(h, key::CPU), 100., false, cx.theme().primary),
                cx,
            ))
            .children((!cpu.cores.is_empty()).then(|| cores(&cpu.cores, width, cx)))
    }

    fn gpu(&self, g: &Gpu, i: usize, count: usize, h: &History, cx: &App) -> Stateful<Div> {
        let title = if count > 1 {
            let kind = if g.integrated {
                t("Integrated")
            } else {
                t("Discrete")
            };
            format!("GPU {} · {kind}", i + 1)
        } else {
            "GPU".into()
        };
        let footer: Vec<String> = [
            g.clock_gr_mhz
                .map(|m| tf("Graphics clock {m} MHz", &[("m", &m.to_string())])),
            metrics::gpu_fan(g).map(|f| tf("Fan {v}", &[("v", &f)])),
        ]
        .into_iter()
        .flatten()
        .collect();
        let memory = (g.mem_total > 0).then(|| {
            let used = percent_of(g.mem_used as f64, g.mem_total as f64);
            let right = of(bytes(g.mem_used), bytes(g.mem_total));
            meter(t("Dedicated memory"), used, right, cx)
        });
        let power = g
            .power_w
            .map(|w| match g.power_limit_w.filter(|l| *l > 0.) {
                Some(limit) => meter(
                    t("Power"),
                    percent_of(w.into(), limit.into()),
                    of(format!("{w:.0} W"), format!("{limit:.0} W")),
                    cx,
                ),
                None => said("power", format!("{}: {w:.0} W", t("Power")))
                    .child(row(t("Power"), div().child(format!("{w:.0} W"))).text_xs()),
            });
        panel(format!("GPU {}", i + 1), cx)
            .child(self.head(title, g.name.clone(), Some(res::gpu(i)), cx))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat(t("Utilization"), pct(g.util.into()), cx))
                    .child(stat(
                        t("Temperature"),
                        g.temp_c.map_or_else(|| t("n/a").into(), |c| temp(c as f32)),
                        cx,
                    )),
            )
            .child(chart(
                t("Utilization"),
                "100%".into(),
                graph(series(h, &key::gpu(i)), 100., false, cx.theme().primary),
                cx,
            ))
            .children(memory)
            .children(power)
            .children((!footer.is_empty()).then(|| {
                let footer = footer.join(" · ");
                said("gpu-footer", footer.clone()).child(muted(footer, cx))
            }))
    }

    fn memory(&self, s: &Snapshot, h: &History, cx: &App) -> Stateful<Div> {
        let m = &s.mem;
        let total = m.total as f64;
        let cached = m.cached.min(m.total.saturating_sub(m.used));
        let free = m.total.saturating_sub(m.used + cached);
        let parts = [
            (t("In use"), "key-used", m.used, cx.theme().primary),
            (
                t("Cached"),
                "key-cached",
                cached,
                cx.theme().muted_foreground,
            ),
            (t("Free"), "key-free", free, cx.theme().muted),
        ];
        let of = |a, b| of(bytes(a), bytes(b));
        panel(t("Memory"), cx)
            .child(self.head(
                t("Memory").into(),
                bytes(m.total),
                Some(res::MEM.into()),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat(t("In use"), pct(percent_of(m.used as f64, total)), cx))
                    .child(stat(t("Used"), bytes(m.used), cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(14.))
                    .border_1()
                    .border_color(strong_border(cx))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .children(parts.map(|(_, _, v, color)| {
                        div()
                            .h_full()
                            .w(relative(percent_of(v as f64, total) as f32 / 100.))
                            .bg(color)
                    })),
            )
            .child(
                div().flex().flex_wrap().gap_3().children(
                    parts.map(|(label, id, v, color)| keyed(id, color, label, bytes(v), cx)),
                ),
            )
            .child(chart(
                t("Memory in use"),
                "100%".into(),
                graph(series(h, key::MEM), 100., false, cx.theme().primary),
                cx,
            ))
            .child(meter(
                t("Committed"),
                percent_of(m.commit_used as f64, m.commit_limit as f64),
                of(m.commit_used, m.commit_limit),
                cx,
            ))
            .children((m.swap_total > 0).then(|| {
                let used = percent_of(m.swap_used as f64, m.swap_total as f64);
                meter(t("Swap"), used, of(m.swap_used, m.swap_total), cx)
            }))
    }

    fn disks(&self, s: &Snapshot, h: &History, cx: &App) -> Stateful<Div> {
        panel(t("Disks"), cx)
            .child(self.head(t("Disks").into(), String::new(), None, cx))
            .children(s.disks.iter().map(|d| {
                let r = series(h, &key::disk(&d.mount, "r"));
                let w = series(h, &key::disk(&d.mount, "w"));
                let top = r.iter().chain(w).copied().fold(1024. * 1024., f64::max);
                let used = percent_of(d.used as f64, d.total as f64);
                let active = d.active_pct.map_or_else(String::new, |a| {
                    format!("{} {} · ", t("Active time"), pct(a.into()))
                });
                let name = tf("Disk {d}", &[("d", &metrics::disk_name(&d.mount))]);
                let detail = format!("{active}{}", of(bytes(d.used), bytes(d.total)));
                div()
                    .id(SharedString::from(name.clone()))
                    .role(Role::Group)
                    .aria_label(format!("{name}: {detail}"))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(72.))
                    .gap_1()
                    .child(self.head(name, detail, Some(res::disk(&d.mount)), cx))
                    .child(bar(used, heat(used, 60., 85.), cx))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .gap_3()
                            .min_h(px(40.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .relative()
                                    .child(mirrored(r, w, top, cx).absolute()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .flex_none()
                                    .w(px(128.))
                                    .child(keyed(
                                        "read",
                                        cx.theme().primary,
                                        t("Read"),
                                        rate(d.read_bps),
                                        cx,
                                    ))
                                    .child(keyed(
                                        "write",
                                        cx.theme().muted_foreground,
                                        t("Write"),
                                        rate(d.write_bps),
                                        cx,
                                    )),
                            ),
                    )
            }))
    }

    fn network(&self, s: &Snapshot, h: &History, cx: &App) -> Stateful<Div> {
        let (rx, tx) = metrics::net_totals(&s.nets);
        let busiest = metrics::nets_by_traffic(&s.nets).first().copied();
        let rxs = series(h, key::NET_RX);
        let txs = series(h, key::NET_TX);
        let top = rxs.iter().chain(txs).copied().fold(100. * 1024., f64::max);
        panel(t("Network"), cx)
            .child(self.head(
                t("Network").into(),
                busiest.map_or_else(String::new, |n| n.name.clone()),
                busiest.map(|n| res::net(&n.name)),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat(t("Receive"), format!("↓ {}", rate(rx)), cx))
                    .child(stat(t("Send"), format!("↑ {}", rate(tx)), cx)),
            )
            .child(chart(
                t("Throughput, receive above and send below"),
                format::rate(top),
                mirrored(rxs, txs, top, cx),
                cx,
            ))
    }

    fn sort_button(&self, mem: bool, label: &'static str, cx: &mut Context<Self>) -> Div {
        let sorted = (self.by_mem == mem).then_some(self.descending);
        let name = t(label);
        let (arrow, spoken) = match sorted {
            None => ("", t("Sort by {label}, not sorted")),
            Some(true) => (" ↓", t("Sort by {label}, sorted descending")),
            Some(false) => (" ↑", t("Sort by {label}, sorted ascending")),
        };
        let button = Button::new(label)
            .ghost()
            .xsmall()
            .label(format!("{name}{arrow}"))
            .accessibility_label(spoken.replace("{label}", name))
            .on_click(cx.listener(move |this, _, _, cx| {
                // A second click on the sorted column turns it round: least first.
                this.descending = this.by_mem != mem || !this.descending;
                this.by_mem = mem;
                cx.notify();
            }));
        div()
            .flex()
            .justify_end()
            .flex_none()
            .w(relative(0.3))
            .child(button)
    }

    fn processes(&self, s: &Snapshot, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut list: Vec<_> = s.processes.iter().collect();
        list.sort_by(|a, b| {
            let order = if self.by_mem {
                a.mem.cmp(&b.mem)
            } else {
                a.cpu.total_cmp(&b.cpu)
            };
            let order = if self.descending {
                order.reverse()
            } else {
                order
            };
            order.then_with(|| a.name.cmp(&b.name))
        });
        list.truncate(8);
        let most = list.iter().map(|p| p.mem).max().unwrap_or(0).max(1);
        let cpu_head = self.sort_button(false, "CPU", cx);
        let mem_head = self.sort_button(true, "Memory", cx);
        let value = |sorted: bool, share: f64, text: String, cx: &App| {
            div()
                .relative()
                .flex()
                .justify_end()
                .flex_none()
                .w(relative(0.3))
                .children(sorted.then(|| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(relative(share.clamp(0., 100.) as f32 / 100.))
                        .bg(cx.theme().primary.opacity(0.16))
                }))
                .child(
                    div()
                        .when(sorted, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(text),
                )
        };
        panel(t("Top processes"), cx)
            .child(self.head(
                t("Top processes").into(),
                tf("{n} running", &[("n", &s.processes.len().to_string())]),
                None,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(muted(t("Name"), cx)))
                    .child(cpu_head)
                    .child(mem_head),
            )
            .children(list.into_iter().map(|p| {
                let cpu = format::pct(p.cpu.into(), 1);
                said(
                    ("process", p.pid as usize),
                    tf(
                        "{name}: CPU {cpu}, memory {mem}",
                        &[("name", &p.name), ("cpu", &cpu), ("mem", &bytes(p.mem))],
                    ),
                )
                .flex()
                .gap_2()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().muted)
                .child(div().flex_1().min_w_0().truncate().child(p.name.clone()))
                .child(value(!self.by_mem, p.cpu.into(), cpu, cx))
                .child(value(
                    self.by_mem,
                    percent_of(p.mem as f64, most as f64),
                    bytes(p.mem),
                    cx,
                ))
            }))
    }
}

/// Load of every logical core as a bar, so one pinned core shows at a glance.
fn cores(cores: &[f32], width: f32, cx: &App) -> Stateful<Div> {
    let (top, load) = cores
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or_default();
    let bar_width = (width - 4. * (cores.len() as f32 - 1.)) / cores.len() as f32;
    let step = if bar_width >= 16. {
        1
    } else if bar_width >= 9. {
        2
    } else {
        4
    };
    let each: Vec<String> = cores
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            tf(
                "core {n} {v}",
                &[("n", &i.to_string()), ("v", &pct(v.into()))],
            )
        })
        .collect();
    div()
        .id("cores")
        .role(Role::Image)
        .aria_label(tf(
            "{n} cores, busiest core {top}, {v}. {each}",
            &[
                ("n", &cores.len().to_string()),
                ("top", &top.to_string()),
                ("v", &pct(load.into())),
                ("each", &each.join(", ")),
            ],
        ))
        .flex()
        .flex_col()
        .gap_1()
        .child(row(
            muted(t("Cores"), cx),
            muted(
                tf(
                    "Busiest core {n}, {v}",
                    &[("n", &top.to_string()), ("v", &pct(load.into()))],
                ),
                cx,
            ),
        ))
        .child(
            div()
                .flex()
                .gap_1()
                .children(cores.iter().enumerate().map(|(i, &v)| {
                    let tip = SharedString::from(format!(
                        "{}: {}",
                        tf("Core {n}", &[("n", &i.to_string())]),
                        pct(v.into())
                    ));
                    div()
                        .id(("core", i))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .justify_end()
                                .w_full()
                                .h(px(56.))
                                .rounded(px(2.))
                                .overflow_hidden()
                                .bg(cx.theme().muted)
                                .child(
                                    div()
                                        .w_full()
                                        .h(relative(v.clamp(0., 100.) / 100.))
                                        .bg(heat(v.into(), 60., 85.)),
                                )
                                .children((bar_width >= 22.).then(|| {
                                    // From 30% the fill covers the bottom line: dark text on
                                    // it. Below, the top line is all track.
                                    let on_fill = v >= 30.;
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .text_size(px(11.))
                                        .map(|d| {
                                            if on_fill {
                                                d.justify_end()
                                                    .text_color(cx.theme().primary_foreground)
                                            } else {
                                                d.justify_start().text_color(cx.theme().foreground)
                                            }
                                        })
                                        .child(format!("{v:.0}"))
                                })),
                        )
                        .child(muted(
                            if i % step == 0 {
                                i.to_string()
                            } else {
                                " ".into()
                            },
                            cx,
                        ))
                })),
        )
}

fn sensors(s: &Snapshot, cx: &App) -> Option<Stateful<Div>> {
    // CPU and GPU temperatures sit in their own panels; this lists the rest.
    let package = metrics::cpu_temp(&s.temps);
    let rest: Vec<_> = s
        .temps
        .iter()
        .filter(|t| !package.is_some_and(|p| std::ptr::eq(p, *t)))
        .collect();
    (!rest.is_empty()).then(|| {
        panel(t("Other sensors"), cx)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("Other sensors")),
            )
            .children(rest.into_iter().enumerate().map(|(i, t)| {
                let value = f64::from(t.celsius);
                div()
                    .id(("sensor", i))
                    .role(Role::Meter)
                    .aria_label(format!("{}: {}", t.label, temp(t.celsius)))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(120.)).truncate().child(t.label.clone()))
                    .child(div().flex_1().child(bar(value, heat(value, 75., 90.), cx)))
                    .child(temp(t.celsius))
            }))
    })
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        let store = store.read(cx);
        let Some(s) = store.snap.clone() else {
            return div().into_any_element();
        };
        let width = (f32::from(window.viewport_size().width) - AROUND).min(MAX_WIDTH - 48.);
        // Columns a third, two thirds and the whole take out of six.
        let (third, wide): (u16, u16) = if width + 48. > THREE_COLUMNS {
            (2, 4)
        } else if width + 48. > TWO_COLUMNS {
            (3, 6)
        } else {
            (6, 6)
        };
        let cell = |span: u16, panel: Stateful<Div>| panel.col_span(span);
        let count = s.gpus.len();
        let cpu_span = if count == 1 { wide } else { 6 };
        // Six columns with 16 px gaps; the panel pads 16 px on each side.
        let columns = f32::from(cpu_span);
        let cpu_width = (width - 16. * (6. / columns - 1.)) * (columns / 6.) - 32.;
        // Built first: it needs `cx` mutably, the other panels borrow the history from it.
        let processes = self.processes(&s, cx);
        let h = &self.store.read(cx).history;
        let sensors = sensors(&s, cx);
        let mut grid = vec![cell(cpu_span, self.cpu(&s, h, cpu_width, cx))];
        for (i, g) in s.gpus.iter().enumerate() {
            // One GPU sits beside the CPU; several share their own line.
            let span = if count > 1 && third != 6 { 3 } else { third };
            grid.push(cell(span, self.gpu(g, i, count, h, cx)));
        }
        grid.push(cell(third, self.memory(&s, h, cx)));
        grid.push(cell(third, self.disks(&s, h, cx)));
        grid.push(cell(third, self.network(&s, h, cx)));
        grid.push(cell(if sensors.is_some() { wide } else { 6 }, processes));
        grid.extend(sensors.map(|p| cell(third, p)));

        let host = &s.host;
        let machine = tf(
            "{host} · {os} (build {build})",
            &[
                ("host", &host.name),
                ("os", &host.os_version),
                ("build", &host.kernel),
            ],
        );
        let up = format::dur(host.uptime_s as f64);
        let page = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .w_full()
            .max_w(px(MAX_WIDTH))
            .mx_auto()
            .child(row(
                div()
                    .child(
                        div()
                            .id("title")
                            .role(Role::Heading)
                            .aria_label(t("Overview"))
                            .text_2xl()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("Overview")),
                    )
                    .child(said("machine", machine.clone()).child(muted(machine, cx))),
                said("uptime", format!("{}: {up}", t("Up time")))
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(muted(t("Up time"), cx))
                    .child(div().text_size(px(22.)).child(up)),
            ))
            .child(div().grid().grid_cols(6).gap_4().children(grid));
        self.scroll.area(t("Overview"), page).into_any_element()
    }
}
