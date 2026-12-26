//! Same content as `desktop/src/pages/Performance.tsx`.

use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::{PRIMARY_DEEP, heat, strong_border};
use crate::widgets::{Scroll, bar, chart, graph, muted, panel, row, said};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sysvane_ui_logic::format;
use sysvane_ui_logic::metrics::{self, percent_of, res};
use sysvane_ui_logic::series::{History, key};
use sysvane_wire::{Disk, Gpu, Net, Snapshot, TempKind};

/// Content width where the resource list switches from left sidebar to top strip.
/// At an 800 px window with a 188 px sidebar, the page gets 612 px.
const STACK_BELOW: f32 = 680.;
const NARROW_NAV_BELOW: f32 = 860.;
const SIDEBAR: f32 = 188.;
const NAV_WIDE: f32 = 270.;
const NAV_NARROW: f32 = 220.;
const TEMP_MAX: f64 = 100.;
const TEMP_RED_LINE: f64 = 90.;

struct Performance {
    store: Entity<Store>,
    detail_scroll: Scroll,
    nav_scroll: Scroll,
    show_cores: bool,
}

pub fn build(store: Entity<Store>, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        follow(&store, PageId::Performance, cx, |_, _, _| {});
        Performance {
            store,
            detail_scroll: Scroll::new(cx),
            nav_scroll: Scroll::new(cx),
            show_cores: false,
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

fn pct(v: f64, digits: usize) -> String {
    format::pct(v, digits)
}

fn temp(c: f32) -> String {
    format::temp(c.into())
}

fn of(a: String, b: String) -> String {
    tf("{a} of {b}", &[("a", &a), ("b", &b)])
}

fn series<'a>(h: &'a History, k: &str) -> &'a [f64] {
    h.get(k).map_or(&[], Vec::as_slice)
}

/// Thousands-grouped integer independent of system locale (matches `12,345`).
fn grouped(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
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
                .min_h_0()
                .child(graph(up, max, false, cx.theme().primary)),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(graph(down, max, true, cx.theme().muted_foreground)),
        )
}

/// Faint 10x4 grid matching `widgets::chart`, used for custom-height plots in this page.
fn plot_grid(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            for i in 1..10 {
                let x = b.left() + b.size.width * (i as f32 / 10.);
                let line = Bounds::new(point(x, b.top()), size(px(1.), b.size.height));
                window.paint_quad(fill(line, color));
            }
            for i in 1..4 {
                let y = b.top() + b.size.height * (i as f32 / 4.);
                let line = Bounds::new(point(b.left(), y), size(b.size.width, px(1.)));
                window.paint_quad(fill(line, color));
            }
        },
    )
    .absolute()
    .size_full()
}

/// A plot with explicit minimum height and optional time axis.
fn sized_chart(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    scale: String,
    plot: impl IntoElement,
    min_h: f32,
    axis: bool,
    cx: &App,
) -> Stateful<Div> {
    let id = id.into();
    let title = title.into();
    div()
        .id(id)
        .role(Role::Image)
        .aria_label(tf(
            "{title}, last 2 minutes, scale {scale}",
            &[("title", title.as_ref()), ("scale", &scale)],
        ))
        .flex()
        .flex_col()
        .min_w_0()
        .gap_1()
        .child(row(muted(title, cx), muted(scale, cx)))
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .h(px(min_h))
                .border_1()
                .border_color(strong_border(cx))
                .rounded(cx.theme().radius)
                .overflow_hidden()
                .child(plot_grid(cx.theme().muted))
                .child(plot),
        )
        .when(axis, |d| {
            d.child(row(muted(t("2 minutes ago"), cx), muted(t("now"), cx)))
        })
}

/// Temperature chart with a 0..100 °C scale and a dashed-feel red warning line at 90 °C.
fn temp_chart(title: &'static str, data: &[f64], cx: &App) -> Stateful<Div> {
    let current = data.last().copied().unwrap_or(0.);
    let color = heat(current, 75., 90.);
    let danger = cx.theme().danger;
    let red_line = canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let y = b.bottom() - b.size.height * (TEMP_RED_LINE as f32 / TEMP_MAX as f32) * 0.96;
            let line = Bounds::new(point(b.left(), y), size(b.size.width, px(1.)));
            window.paint_quad(fill(line, danger.opacity(0.65)));
        },
    )
    .absolute()
    .size_full();
    let note = format!("100 °C · {}", tf("red line at {t} °C", &[("t", "90")]));
    let plot = div()
        .relative()
        .size_full()
        .child(red_line)
        .child(graph(data, TEMP_MAX, false, color));
    sized_chart(format!("temp-{title}"), title, note, plot, 112., true, cx)
}

fn head(title: String, sub: String, cx: &App) -> Div {
    div()
        .flex()
        .flex_wrap()
        .justify_between()
        .items_baseline()
        .gap_x_4()
        .gap_y_1()
        .child(
            div()
                .id("perf-detail-title")
                .role(Role::Heading)
                .aria_label(title.clone())
                .text_2xl()
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .when(!sub.is_empty(), |d| d.child(muted(sub, cx).min_w_0()))
}

fn stat_cell(id: String, label: SharedString, value: String, big: bool, cx: &App) -> Stateful<Div> {
    said(id, format!("{label}: {value}"))
        .flex()
        .flex_col()
        .min_w_0()
        .child(muted(label, cx))
        .child(
            div()
                .min_w_0()
                .map(|d| {
                    if big {
                        d.text_size(px(22.)).font_weight(FontWeight::MEDIUM)
                    } else {
                        d.text_sm()
                    }
                })
                .child(value),
        )
}

fn stats_grid<L: Into<SharedString>>(items: Vec<(L, String)>, cols: u16, cx: &App) -> Div {
    div()
        .grid()
        .grid_cols(cols)
        .gap_x_6()
        .gap_y_3()
        .children(items.into_iter().enumerate().map(|(i, (label, value))| {
            let label: SharedString = label.into();
            stat_cell(format!("stat-{i}-{label}"), label, value, false, cx)
        }))
}

fn big_stats(items: Vec<(&'static str, String)>, detail_w: f32, cx: &App) -> Div {
    let count = items.len().max(1) as u16;
    let cols = if detail_w >= 540. {
        count.min(3)
    } else if detail_w >= 340. {
        count.min(2)
    } else {
        1
    };
    div()
        .grid()
        .grid_cols(cols)
        .gap_x_6()
        .gap_y_3()
        .children(items.into_iter().enumerate().map(|(i, (label, value))| {
            stat_cell(format!("big-{i}-{label}"), label.into(), value, true, cx)
        }))
}

fn key_square(
    id: &'static str,
    color: Hsla,
    label: &'static str,
    value: String,
    cx: &App,
) -> Stateful<Div> {
    said(id, format!("{label}: {value}"))
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .child(
            div()
                .size(px(10.))
                .rounded(px(2.))
                .border_1()
                .border_color(cx.theme().border)
                .bg(color),
        )
        .child(muted(label, cx))
        .child(div().font_weight(FontWeight::MEDIUM).child(value))
}

fn mem_split(s: &Snapshot, cx: &App) -> Div {
    let m = &s.mem;
    let total = m.total as f64;
    let cached = m.cached.min(m.total.saturating_sub(m.used));
    let free = m.total.saturating_sub(m.used + cached);
    let parts = [
        (t("In use"), "mem-used", m.used, cx.theme().primary),
        (
            t("Cached"),
            "mem-cached",
            cached,
            cx.theme().muted_foreground,
        ),
        (t("Free"), "mem-free", free, cx.theme().muted),
    ];
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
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
        .child(div().flex().flex_wrap().gap_x_4().gap_y_1().children(
            parts.map(|(label, id, v, color)| key_square(id, color, label, bytes(v), cx)),
        ))
}

fn detail_cols(detail_w: f32) -> u16 {
    if detail_w >= 760. {
        4
    } else if detail_w >= 540. {
        3
    } else if detail_w >= 320. {
        2
    } else {
        1
    }
}

struct NavItem<'a> {
    key: String,
    title: String,
    sub: String,
    value: String,
    hist: &'a [f64],
    max: f64,
}

fn nav_items<'a>(s: &Snapshot, h: &'a History) -> Vec<NavItem<'a>> {
    let tctl = metrics::cpu_temp(&s.temps);
    let clock = s
        .cpu
        .mhz
        .map_or_else(|| t("clock n/a").to_string(), |m| format::ghz(m as f64));
    let cpu_sub = match tctl {
        Some(tp) => format!("{clock}, {}", temp(tp.celsius)),
        None => clock,
    };
    let mut list = vec![
        NavItem {
            key: res::CPU.into(),
            title: "CPU".into(),
            sub: cpu_sub,
            value: pct(s.cpu.usage.into(), 0),
            hist: series(h, key::CPU),
            max: 100.,
        },
        NavItem {
            key: res::MEM.into(),
            title: t("Memory").into(),
            sub: of(bytes(s.mem.used), bytes(s.mem.total)),
            value: pct(metrics::mem_percent(s), 0),
            hist: series(h, key::MEM),
            max: 100.,
        },
    ];
    for (i, g) in s.gpus.iter().enumerate() {
        list.push(NavItem {
            key: res::gpu(i),
            title: if s.gpus.len() > 1 {
                format!("GPU {}", i + 1)
            } else {
                t("GPU").into()
            },
            sub: metrics::short_gpu_name(&g.name).into(),
            value: pct(g.util.into(), 0),
            hist: series(h, &key::gpu(i)),
            max: 100.,
        });
    }
    for d in &s.disks {
        let sub = [d.kind.as_str(), d.fs.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        list.push(NavItem {
            key: res::disk(&d.mount),
            title: tf("Disk {d}", &[("d", &metrics::disk_name(&d.mount))]),
            sub,
            value: d
                .active_pct
                .map_or_else(|| t("n/a").into(), |a| pct(a.into(), 0)),
            hist: series(h, &key::disk(&d.mount, "act")),
            max: 100.,
        });
    }
    for n in metrics::nets_by_traffic(&s.nets) {
        let rx_hist = series(h, &key::net(&n.name, "rx"));
        let peak = rx_hist.iter().copied().fold(100. * 1024., f64::max);
        list.push(NavItem {
            key: res::net(&n.name),
            title: n.name.clone(),
            sub: tf(
                "down {r}, up {t}",
                &[("r", &rate(n.rx_bps)), ("t", &rate(n.tx_bps))],
            ),
            value: rate(n.rx_bps.saturating_add(n.tx_bps)),
            hist: rx_hist,
            max: peak,
        });
    }
    list
}

/// The sensors that are not the CPU's (drives, board); `None` without any.
fn sensors(s: &Snapshot, cx: &App) -> Option<Stateful<Div>> {
    let rest: Vec<_> = s
        .temps
        .iter()
        .filter(|t| t.kind == TempKind::Sensor)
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

fn resource_aria(title: &str, sub: &str, value: &str, active: bool) -> String {
    let base = [title, sub, value]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if active {
        tf("{text}, current", &[("text", &base)])
    } else {
        base
    }
}

impl Performance {
    fn resource_button(
        &self,
        item: &NavItem<'_>,
        active: bool,
        compact: bool,
        cx: &App,
    ) -> AnyElement {
        let store = self.store.clone();
        let key = item.key.clone();
        let aria = resource_aria(&item.title, &item.sub, &item.value, active);
        let spark_w = if compact { 40. } else { 60. };
        let spark_h = if compact { 24. } else { 36. };
        let content = div()
            .flex()
            .items_center()
            .gap(px(if compact { 6. } else { 10. }))
            .w_full()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .w(px(spark_w))
                    .h(px(spark_h))
                    .border_1()
                    .border_color(strong_border(cx))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .child(graph(item.hist, item.max, false, cx.theme().primary)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .items_start()
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_left()
                            .font_weight(FontWeight::MEDIUM)
                            .child(item.title.clone()),
                    )
                    .when(!compact, |d| {
                        d.child(muted(item.sub.clone(), cx).w_full().truncate().text_left())
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(item.value.clone()),
            );
        Button::new(SharedString::from(format!("res-{}", item.key)))
            .ghost()
            .when(!compact, |b| b.w_full())
            .h(px(if compact { 38. } else { 54. }))
            .px_2()
            .selected(active)
            .border_1()
            .border_color(if active {
                rgb(PRIMARY_DEEP).into()
            } else {
                gpui_kit::transparent_black()
            })
            .rounded(cx.theme().radius_lg)
            .accessibility_label(aria)
            .child(content)
            .on_click(move |_, _, cx| {
                store.update(cx, |s, cx| s.open(PageId::Performance, key.clone(), cx))
            })
            .into_any_element()
    }

    fn cpu_detail(
        &self,
        s: &Snapshot,
        h: &History,
        detail_w: f32,
        on_overall: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        on_cores: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Div {
        let na = || t("n/a").to_string();
        let tctl = metrics::cpu_temp(&s.temps);
        let temps = metrics::cpu_temps(&s.temps);
        let mhz_hist = series(h, key::CPU_MHZ);
        let mhz_max = mhz_hist.iter().copied().fold(
            (s.cpu.base_mhz.unwrap_or(0) as f64 * 1.4).max(1000.),
            f64::max,
        );
        let overall_label = t("Overall");
        let cores_label = t("Logical processors");
        let toggle = div()
            .id("cpu-view")
            .role(Role::Group)
            .aria_label(t("CPU view"))
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                Button::new("cpu-overall")
                    .small()
                    .ghost()
                    .selected(!self.show_cores)
                    .border_1()
                    .border_color(if !self.show_cores {
                        rgb(PRIMARY_DEEP).into()
                    } else {
                        strong_border(cx)
                    })
                    .label(overall_label)
                    .accessibility_label(if !self.show_cores {
                        tf("{label}, selected", &[("label", overall_label)])
                    } else {
                        overall_label.into()
                    })
                    .on_click(on_overall),
            )
            .child(
                Button::new("cpu-cores")
                    .small()
                    .ghost()
                    .selected(self.show_cores)
                    .border_1()
                    .border_color(if self.show_cores {
                        rgb(PRIMARY_DEEP).into()
                    } else {
                        strong_border(cx)
                    })
                    .label(cores_label)
                    .accessibility_label(if self.show_cores {
                        tf("{label}, selected", &[("label", cores_label)])
                    } else {
                        cores_label.into()
                    })
                    .on_click(on_cores),
            );
        let main_plot = if !self.show_cores {
            sized_chart(
                "cpu-util-tall",
                t("Utilization"),
                "100%".into(),
                graph(series(h, key::CPU), 100., false, cx.theme().primary),
                200.,
                true,
                cx,
            )
            .into_any_element()
        } else {
            let core_cols = ((detail_w / 150.).floor() as u16).clamp(2, 8);
            div()
                .grid()
                .grid_cols(core_cols)
                .gap_3()
                .children(s.cpu.cores.iter().enumerate().map(|(i, &c)| {
                    sized_chart(
                        format!("core-plot-{i}"),
                        format!("CPU {i}"),
                        pct(c.into(), 0),
                        graph(series(h, &key::core(i)), 100., false, cx.theme().primary),
                        56.,
                        false,
                        cx,
                    )
                }))
                .into_any_element()
        };
        let mut details: Vec<(SharedString, String)> = vec![
            (
                t("Base speed").into(),
                s.cpu.base_mhz.map_or_else(na, |m| format::ghz(m as f64)),
            ),
            (
                t("Cores").into(),
                s.cpu.physical.map_or_else(na, |n| n.to_string()),
            ),
            (t("Logical processors").into(), s.cpu.logical.to_string()),
            (t("Processes").into(), grouped(s.host.processes)),
            (t("Threads").into(), grouped(s.host.threads)),
            (t("Handles").into(), grouped(s.host.handles)),
            (t("Up time").into(), format::dur(s.host.uptime_s as f64)),
            (t("Vendor").into(), s.cpu.vendor.clone()),
            (t("Architecture").into(), s.host.arch.clone()),
        ];
        for tp in temps {
            if !tctl.is_some_and(|p| std::ptr::eq(p, tp)) {
                details.push((tp.label.clone().into(), temp(tp.celsius)));
            }
        }
        let busiest = s.cpu.cores.iter().enumerate();
        if let Some((n, &load)) = busiest.max_by(|a, b| a.1.total_cmp(b.1)) {
            let value = format!("{n} · {}", pct(load.into(), 0));
            details.push((t("Busiest core").into(), value));
        }
        details.push((t("Computer").into(), s.host.name.clone()));
        let windows = tf(
            "{os} (build {build})",
            &[("os", &s.host.os_version), ("build", &s.host.kernel)],
        );
        details.push((t("Windows version").into(), windows));
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(head("CPU".into(), s.cpu.name.clone(), cx))
            .child(big_stats(
                vec![
                    (t("Utilization"), pct(s.cpu.usage.into(), 0)),
                    (
                        t("Speed"),
                        s.cpu.mhz.map_or_else(na, |m| format::ghz(m as f64)),
                    ),
                    (
                        t("Temperature"),
                        tctl.map_or_else(na, |tp| temp(tp.celsius)),
                    ),
                ],
                detail_w,
                cx,
            ))
            .when(!s.host.admin && tctl.is_none(), |d| {
                d.child(muted(t("Needs administrator rights."), cx))
            })
            .child(toggle)
            .child(main_plot)
            .when(s.cpu.mhz.is_some(), |d| {
                d.child(chart(
                    t("Clock speed"),
                    format!("{:.1} GHz", mhz_max / 1000.),
                    graph(mhz_hist, mhz_max, false, cx.theme().primary),
                    cx,
                ))
            })
            .when(tctl.is_some(), |d| {
                d.child(temp_chart(
                    t("Temperature (Tctl)"),
                    series(h, key::CPU_TEMP),
                    cx,
                ))
            })
            .child(stats_grid(details, detail_cols(detail_w), cx))
            .children(sensors(s, cx))
    }

    fn mem_detail(&self, s: &Snapshot, h: &History, detail_w: f32, cx: &App) -> Div {
        let m = &s.mem;
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(head(t("Memory").into(), bytes(m.total), cx))
            .child(big_stats(
                vec![
                    (t("In use"), bytes(m.used)),
                    (t("Available"), bytes(m.available)),
                    (
                        t("Committed"),
                        of(bytes(m.commit_used), bytes(m.commit_limit)),
                    ),
                ],
                detail_w,
                cx,
            ))
            .child(sized_chart(
                "mem-in-use-tall",
                t("Memory in use"),
                bytes(m.total),
                graph(series(h, key::MEM), 100., false, cx.theme().primary),
                200.,
                true,
                cx,
            ))
            .child(mem_split(s, cx))
            .child(chart(
                t("Committed"),
                bytes(m.commit_limit),
                graph(
                    series(h, key::COMMIT),
                    100.,
                    false,
                    cx.theme().muted_foreground,
                ),
                cx,
            ))
            .child(stats_grid(
                vec![
                    (t("Cached"), bytes(m.cached)),
                    (t("Paged pool"), bytes(m.paged_pool)),
                    (t("Non-paged pool"), bytes(m.nonpaged_pool)),
                    (t("Swap"), of(bytes(m.swap_used), bytes(m.swap_total))),
                    (t("Total"), bytes(m.total)),
                ],
                detail_cols(detail_w),
                cx,
            ))
    }

    fn gpu_detail(
        &self,
        g: &Gpu,
        index: usize,
        count: usize,
        h: &History,
        detail_w: f32,
        cx: &App,
    ) -> Div {
        let na = || t("n/a").to_string();
        let kind = if g.integrated {
            t("Integrated")
        } else {
            t("Discrete")
        };
        let title = if count > 1 {
            format!("GPU {} · {kind}", index + 1)
        } else {
            t("GPU").into()
        };
        let power_hist = series(h, &key::gpu_power(index));
        let power_limit = g.power_limit_w.filter(|&l| l > 0.);
        let power_max = power_limit
            .map(f64::from)
            .unwrap_or_else(|| power_hist.iter().copied().fold(50., f64::max));
        let mut big = vec![(t("Utilization"), pct(g.util.into(), 0))];
        if g.mem_total > 0 {
            big.push((
                t("Dedicated memory"),
                of(bytes(g.mem_used), bytes(g.mem_total)),
            ));
        }
        big.push((
            t("Temperature"),
            g.temp_c.map_or_else(na, |c| temp(c as f32)),
        ));
        let power_text = match (g.power_w, power_limit) {
            (Some(w), Some(limit)) => tf(
                "{a} W of {b} W",
                &[("a", &format!("{w:.0}")), ("b", &format!("{limit:.0}"))],
            ),
            (Some(w), None) => format::watts(w.into()),
            (None, _) => na(),
        };
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(head(title, g.name.clone(), cx))
            .child(big_stats(big, detail_w, cx))
            .child(sized_chart(
                format!("gpu-{index}-util"),
                t("Utilization"),
                "100%".into(),
                graph(series(h, &key::gpu(index)), 100., false, cx.theme().primary),
                200.,
                true,
                cx,
            ))
            .when(g.mem_total > 0, |d| {
                d.child(chart(
                    t("Dedicated memory"),
                    bytes(g.mem_total),
                    graph(
                        series(h, &key::gpu_vram(index)),
                        100.,
                        false,
                        cx.theme().muted_foreground,
                    ),
                    cx,
                ))
            })
            .when(g.temp_c.is_some(), |d| {
                d.child(temp_chart(
                    t("Temperature"),
                    series(h, &key::gpu_temp(index)),
                    cx,
                ))
            })
            .when(g.power_w.is_some(), |d| {
                let scale = match power_limit {
                    Some(limit) => tf("{w} W limit", &[("w", &format!("{limit:.0}"))]),
                    None => format::watts(power_max),
                };
                d.child(chart(
                    t("Power draw"),
                    scale,
                    graph(power_hist, power_max, false, cx.theme().muted_foreground),
                    cx,
                ))
            })
            .child(stats_grid(
                vec![
                    (t("Type"), kind.into()),
                    (t("Power"), power_text),
                    (
                        t("Graphics clock"),
                        g.clock_gr_mhz.map_or_else(na, |m| format!("{m} MHz")),
                    ),
                    (
                        t("Memory clock"),
                        g.clock_mem_mhz.map_or_else(na, |m| format!("{m} MHz")),
                    ),
                    (t("Fan"), metrics::gpu_fan(g).unwrap_or_else(na)),
                    (
                        t("Video encode"),
                        g.enc_util.map_or_else(na, |u| pct(u.into(), 0)),
                    ),
                    (
                        t("Video decode"),
                        g.dec_util.map_or_else(na, |u| pct(u.into(), 0)),
                    ),
                    (
                        "PCI Express",
                        g.pcie_gen.map_or_else(na, |generation| {
                            let w = g.pcie_width.map_or_else(|| "?".into(), |w| w.to_string());
                            format!("Gen {generation} x{w}")
                        }),
                    ),
                    (t("Driver version"), g.driver.clone().unwrap_or_else(na)),
                ],
                detail_cols(detail_w),
                cx,
            ))
    }

    fn disk_detail(&self, d: &Disk, h: &History, detail_w: f32, cx: &App) -> Div {
        let na = || t("n/a").to_string();
        let r = series(h, &key::disk(&d.mount, "r"));
        let w = series(h, &key::disk(&d.mount, "w"));
        let top = r.iter().chain(w).copied().fold(1024. * 1024., f64::max);
        let name = metrics::disk_name(&d.mount);
        let label = if d.name.is_empty() {
            d.mount.as_str()
        } else {
            d.name.as_str()
        };
        let sub = [label, d.kind.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(head(tf("Disk {d}", &[("d", &name)]), sub, cx))
            .child(big_stats(
                vec![
                    (
                        t("Active time"),
                        d.active_pct.map_or_else(na, |a| pct(a.into(), 1)),
                    ),
                    (
                        t("Average response time"),
                        d.resp_ms.map_or_else(na, |ms| format!("{ms:.2} ms")),
                    ),
                    (t("Capacity"), bytes(d.total)),
                ],
                detail_w,
                cx,
            ))
            .when(d.active_pct.is_some(), |el| {
                el.child(sized_chart(
                    format!("disk-act-{}", d.mount),
                    t("Active time"),
                    "100%".into(),
                    graph(
                        series(h, &key::disk(&d.mount, "act")),
                        100.,
                        false,
                        cx.theme().primary,
                    ),
                    200.,
                    true,
                    cx,
                ))
            })
            .child(chart(
                t("Transfer rate, read above and write below"),
                format::rate(top),
                mirrored(r, w, top, cx),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_4()
                    .child(key_square(
                        "disk-read-key",
                        cx.theme().primary,
                        t("Read"),
                        rate(d.read_bps),
                        cx,
                    ))
                    .child(key_square(
                        "disk-write-key",
                        cx.theme().muted_foreground,
                        t("Write"),
                        rate(d.write_bps),
                        cx,
                    )),
            )
            .child(stats_grid(
                vec![
                    (t("Read speed"), rate(d.read_bps)),
                    (t("Write speed"), rate(d.write_bps)),
                    (t("Used"), bytes(d.used)),
                    (t("Free"), bytes(d.total.saturating_sub(d.used))),
                    (t("Type"), d.kind.clone()),
                    (t("File system"), d.fs.clone()),
                    (
                        t("Volume name"),
                        if d.name.is_empty() {
                            t("none").into()
                        } else {
                            d.name.clone()
                        },
                    ),
                    (t("Mount point"), d.mount.clone()),
                    (
                        t("Removable"),
                        if d.removable {
                            t("Yes").into()
                        } else {
                            t("No").into()
                        },
                    ),
                ],
                detail_cols(detail_w),
                cx,
            ))
    }

    fn net_detail(&self, s: &Snapshot, n: &Net, h: &History, detail_w: f32, cx: &App) -> Div {
        let all = (s.nets.len() > 1).then(|| metrics::net_totals(&s.nets));
        let rx = series(h, &key::net(&n.name, "rx"));
        let tx = series(h, &key::net(&n.name, "tx"));
        let top = rx.iter().chain(tx).copied().fold(100. * 1024., f64::max);
        let v4: Vec<&str> = n
            .ips
            .iter()
            .filter(|ip| !ip.contains(':'))
            .map(String::as_str)
            .collect();
        let v6: Vec<&str> = n
            .ips
            .iter()
            .filter(|ip| ip.contains(':'))
            .map(String::as_str)
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(head(n.name.clone(), n.mac.clone(), cx))
            .child(big_stats(
                vec![
                    (t("Receive"), format!("↓ {}", rate(n.rx_bps))),
                    (t("Send"), format!("↑ {}", rate(n.tx_bps))),
                ],
                detail_w,
                cx,
            ))
            .child(sized_chart(
                format!("net-io-{}", n.name),
                t("Throughput, receive above and send below"),
                format::rate(top),
                mirrored(rx, tx, top, cx),
                200.,
                true,
                cx,
            ))
            .child(stats_grid(
                vec![
                    (t("Total received"), bytes(n.rx_total)),
                    (t("Total sent"), bytes(n.tx_total)),
                    ("MTU", n.mtu.to_string()),
                    (t("MAC address"), n.mac.clone()),
                    (
                        t("IPv4 address"),
                        if v4.is_empty() {
                            t("none").into()
                        } else {
                            v4.join(", ")
                        },
                    ),
                    (
                        t("IPv6 addresses"),
                        if v6.is_empty() {
                            t("none").into()
                        } else {
                            v6.join("\n")
                        },
                    ),
                ],
                detail_cols(detail_w),
                cx,
            ))
            .children(all.map(|(rx, tx)| {
                stats_grid(
                    vec![
                        (t("All adapters, receive"), rate(rx)),
                        (t("All adapters, send"), rate(tx)),
                    ],
                    detail_cols(detail_w),
                    cx,
                )
            }))
    }
}

impl Render for Performance {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_overall = cx.listener(|this, _, _, cx| {
            this.show_cores = false;
            cx.notify();
        });
        let on_cores = cx.listener(|this, _, _, cx| {
            this.show_cores = true;
            cx.notify();
        });
        let store = self.store.clone();
        let st = store.read(cx);
        let Some(s) = st.snap.clone() else {
            return div().into_any_element();
        };
        let sel = st.resource.as_str();
        let h = &st.history;
        let list = nav_items(&s, h);
        let active_key = list
            .iter()
            .find(|i| i.key == sel)
            .unwrap_or(&list[0])
            .key
            .clone();

        let page_w = (f32::from(window.viewport_size().width) - SIDEBAR).max(320.);
        let stacked = page_w < STACK_BELOW;
        let nav_w = if page_w < NARROW_NAV_BELOW {
            NAV_NARROW
        } else {
            NAV_WIDE
        };
        let detail_w = if stacked {
            page_w - 32.
        } else {
            page_w - nav_w - 48.
        };

        let detail = if active_key == res::CPU {
            self.cpu_detail(&s, h, detail_w, on_overall, on_cores, cx)
        } else if active_key == res::MEM {
            self.mem_detail(&s, h, detail_w, cx)
        } else if let Some((i, g)) = s
            .gpus
            .iter()
            .enumerate()
            .find(|(i, _)| res::gpu(*i) == active_key)
        {
            self.gpu_detail(g, i, s.gpus.len(), h, detail_w, cx)
        } else if let Some(d) = s.disks.iter().find(|d| res::disk(&d.mount) == active_key) {
            self.disk_detail(d, h, detail_w, cx)
        } else if let Some(n) = s.nets.iter().find(|n| res::net(&n.name) == active_key) {
            self.net_detail(&s, n, h, detail_w, cx)
        } else {
            self.cpu_detail(&s, h, detail_w, on_overall, on_cores, cx)
        };

        let detail_pad = if stacked { 16. } else { 24. };
        let detail_pane = div().flex_1().min_w_0().min_h_0().child(
            self.detail_scroll
                .area(t("Performance"), div().p(px(detail_pad)).child(detail)),
        );

        if stacked {
            let strip = div()
                .id("resources")
                .role(Role::Navigation)
                .aria_label(t("Resources"))
                .flex_none()
                .flex()
                .flex_wrap()
                .gap_1()
                .p_3()
                .border_b_1()
                .border_color(cx.theme().border)
                .children(
                    list.iter()
                        .map(|item| self.resource_button(item, item.key == active_key, true, cx)),
                );
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(strip)
                .child(detail_pane)
                .into_any_element()
        } else {
            let nav = div()
                .id("resources")
                .role(Role::Navigation)
                .aria_label(t("Resources"))
                .flex_none()
                .w(px(nav_w))
                .h_full()
                .border_r_1()
                .border_color(cx.theme().border)
                .child(self.nav_scroll.area(
                    t("Resources"),
                    div().flex().flex_col().gap_1().p_3().children(
                        list.iter().map(|item| {
                            self.resource_button(item, item.key == active_key, false, cx)
                        }),
                    ),
                ));
            div()
                .flex()
                .size_full()
                .child(nav)
                .child(detail_pane)
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{grouped, resource_aria};

    #[test]
    fn groups_thousands_without_locale() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(12_345_678), "12,345,678");
    }

    #[test]
    fn resource_aria_skips_empty_sub() {
        assert_eq!(resource_aria("Disk C:", "", "12%", false), "Disk C:, 12%");
        assert_eq!(
            resource_aria("CPU", "4.8 GHz", "50%", true),
            "CPU, 4.8 GHz, 50%, current"
        );
    }
}
