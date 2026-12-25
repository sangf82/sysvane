//! Same content as `desktop/src/pages/Overview.tsx`.

use super::PageId;
use crate::logic::{self, History, bytes, ghz, pct, percent_of, rate, temp};
use crate::store::Store;
use crate::theme::heat;
use crate::widgets::{bar, chart, graph, meter, muted, panel, row, stat};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::*;
use sysvane_wire::{Gpu, Snapshot, TempKind};

/// Below this width the panels stack in one column.
const NARROW: f32 = 1040.;

struct Overview {
    store: Entity<Store>,
    by_mem: bool,
    descending: bool,
}

pub fn build(store: Entity<Store>, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Overview {
            store,
            by_mem: false,
            descending: true,
        }
    })
    .into()
}

/// Panels side by side, each with a share of the width.
fn cells(narrow: bool, items: Vec<(f32, AnyElement)>) -> Div {
    let line = div().flex().gap_4();
    let line = if narrow { line.flex_col() } else { line };
    line.children(items.into_iter().map(|(share, item)| {
        let mut cell = div().flex().flex_col().min_w_0();
        if !narrow {
            cell = cell.flex_basis(px(0.));
            cell.style().flex_grow = Some(share);
        }
        cell.child(item)
    }))
}

impl Overview {
    /// A panel heading whose title opens the matching Performance view.
    fn head(&self, title: String, sub: String, resource: Option<String>, cx: &App) -> Div {
        let title = SharedString::from(title);
        let name: AnyElement = match resource {
            Some(resource) => {
                let store = self.store.clone();
                Button::new(SharedString::from(format!("open-{resource}")))
                    .link()
                    .label(title)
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

    fn cpu(&self, s: &Snapshot, h: &History, cx: &App) -> AnyElement {
        let cpu = &s.cpu;
        let na = || "n/a".to_string();
        panel("CPU", cx)
            .child(self.head("CPU".into(), cpu.name.clone(), Some("cpu".into()), cx))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat("Usage", pct(cpu.usage), cx))
                    .child(stat("Clock speed", cpu.mhz.map_or_else(na, ghz), cx))
                    .child(stat(
                        "Temperature",
                        logic::cpu_temp(s).map_or_else(na, |t| temp(t.celsius)),
                        cx,
                    )),
            )
            .child(chart(
                "Usage",
                "100%".into(),
                graph(h.get("cpu"), 100., false, cx.theme().primary),
                cx,
            ))
            .children((!cpu.cores.is_empty()).then(|| cores(&cpu.cores, cx)))
            .into_any_element()
    }

    fn gpu(&self, g: &Gpu, i: usize, count: usize, h: &History, cx: &App) -> AnyElement {
        let title = if count > 1 {
            let kind = if g.integrated {
                "Integrated"
            } else {
                "Discrete"
            };
            format!("GPU {} · {kind}", i + 1)
        } else {
            "GPU".into()
        };
        let fan = g
            .fan_pct
            .map(|p| format!("{p}%"))
            .or_else(|| g.fan_rpm.map(|r| format!("{r} RPM")));
        let footer: Vec<String> = [
            g.clock_gr_mhz.map(|m| format!("Graphics clock {m} MHz")),
            fan.map(|f| format!("Fan {f}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        let memory = (g.mem_total > 0).then(|| {
            let used = percent_of(g.mem_used as f64, g.mem_total as f64);
            let right = format!("{} of {}", bytes(g.mem_used), bytes(g.mem_total));
            meter("Dedicated memory", used, right, cx)
        });
        let power = g
            .power_w
            .map(|w| match g.power_limit_w.filter(|l| *l > 0.) {
                Some(limit) => meter(
                    "Power",
                    percent_of(w.into(), limit.into()),
                    format!("{w:.0} W of {limit:.0} W"),
                    cx,
                ),
                None => row("Power", div().child(format!("{w:.0} W")))
                    .text_xs()
                    .id("power")
                    .role(Role::Label)
                    .aria_label(format!("Power: {w:.0} W")),
            });
        panel(format!("GPU {}", i + 1), cx)
            .child(self.head(title, g.name.clone(), Some(format!("gpu:{i}")), cx))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat("Utilization", pct(g.util as f32), cx))
                    .child(stat(
                        "Temperature",
                        g.temp_c.map_or_else(|| "n/a".into(), |c| temp(c as f32)),
                        cx,
                    )),
            )
            .child(chart(
                "Utilization",
                "100%".into(),
                graph(h.get(&format!("gpu:{i}")), 100., false, cx.theme().primary),
                cx,
            ))
            .children(memory)
            .children(power)
            .children((!footer.is_empty()).then(|| muted(footer.join(" · "), cx)))
            .into_any_element()
    }

    fn memory(&self, s: &Snapshot, h: &History, cx: &App) -> AnyElement {
        let m = &s.mem;
        let total = m.total as f64;
        let cached = m.cached.min(m.total.saturating_sub(m.used));
        let free = m.total.saturating_sub(m.used + cached);
        let parts = [
            ("In use", m.used, cx.theme().primary),
            ("Cached", cached, cx.theme().muted_foreground),
            ("Free", free, cx.theme().muted),
        ];
        let of = |a, b| format!("{} of {}", bytes(a), bytes(b));
        panel("Memory", cx)
            .child(self.head("Memory".into(), bytes(m.total), Some("mem".into()), cx))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat("In use", pct(percent_of(m.used as f64, total)), cx))
                    .child(stat("Used", bytes(m.used), cx)),
            )
            .child(
                div()
                    .flex()
                    .h(px(10.))
                    .rounded_full()
                    .overflow_hidden()
                    .children(parts.map(|(_, v, color)| {
                        div()
                            .h_full()
                            .w(relative(percent_of(v as f64, total) / 100.))
                            .bg(color)
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .children(parts.map(|(label, v, color)| {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().size_2().bg(color))
                            .child(muted(format!("{label} {}", bytes(v)), cx))
                    })),
            )
            .child(chart(
                "Memory in use",
                "100%".into(),
                graph(h.get("mem"), 100., false, cx.theme().primary),
                cx,
            ))
            .child(meter(
                "Committed",
                percent_of(m.commit_used as f64, m.commit_limit as f64),
                of(m.commit_used, m.commit_limit),
                cx,
            ))
            .children((m.swap_total > 0).then(|| {
                let used = percent_of(m.swap_used as f64, m.swap_total as f64);
                meter("Swap", used, of(m.swap_used, m.swap_total), cx)
            }))
            .into_any_element()
    }

    fn disks(&self, s: &Snapshot, h: &History, cx: &App) -> AnyElement {
        panel("Disks", cx)
            .child(self.head("Disks".into(), String::new(), None, cx))
            .children(s.disks.iter().map(|d| {
                let r = h.get(&format!("disk:{}.r", d.mount));
                let w = h.get(&format!("disk:{}.w", d.mount));
                let top = r.iter().chain(&w).copied().fold(1024. * 1024., f32::max);
                let used = percent_of(d.used as f64, d.total as f64);
                let active = d
                    .active_pct
                    .map_or_else(String::new, |a| format!("Active time {} · ", pct(a)));
                let name = format!("Disk {}", d.mount.replacen('\\', "", 1));
                let detail = format!("{active}{} of {}", bytes(d.used), bytes(d.total));
                let spoken = format!(
                    "{name}: {detail}, read {}, write {}",
                    rate(d.read_bps),
                    rate(d.write_bps)
                );
                div()
                    .id(SharedString::from(name.clone()))
                    .role(Role::Group)
                    .aria_label(spoken)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.head(name, detail, Some(format!("disk:{}", d.mount)), cx))
                    .child(bar(used, heat(used, 60., 85.), cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .h(px(48.))
                            .child(
                                div()
                                    .flex_1()
                                    .child(graph(r, top, false, cx.theme().primary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .border_t_1()
                                    .border_color(cx.theme().border)
                                    .child(graph(w, top, true, cx.theme().muted_foreground)),
                            ),
                    )
                    .child(row(
                        muted(format!("Read {}", rate(d.read_bps)), cx),
                        muted(format!("Write {}", rate(d.write_bps)), cx),
                    ))
            }))
            .into_any_element()
    }

    fn network(&self, s: &Snapshot, h: &History, cx: &App) -> AnyElement {
        let rx: u64 = s.nets.iter().map(|n| n.rx_bps).sum();
        let tx: u64 = s.nets.iter().map(|n| n.tx_bps).sum();
        let busiest = s.nets.iter().max_by_key(|n| n.rx_total + n.tx_total);
        let rxs = h.get("net.rx");
        let txs = h.get("net.tx");
        let top = rxs.iter().chain(&txs).copied().fold(100. * 1024., f32::max);
        let split = div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex_1()
                    .child(graph(rxs, top, false, cx.theme().primary)),
            )
            .child(
                div()
                    .flex_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(graph(txs, top, true, cx.theme().muted_foreground)),
            );
        panel("Network", cx)
            .child(self.head(
                "Network".into(),
                busiest.map_or_else(String::new, |n| n.name.clone()),
                busiest.map(|n| format!("net:{}", n.name)),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(stat("Receive", format!("↓ {}", rate(rx)), cx))
                    .child(stat("Send", format!("↑ {}", rate(tx)), cx)),
            )
            .child(chart(
                "Throughput, receive above and send below",
                rate(top as u64),
                split,
                cx,
            ))
            .into_any_element()
    }

    fn sort_button(&self, mem: bool, label: &'static str, cx: &mut Context<Self>) -> Div {
        let arrow = match (self.by_mem == mem, self.descending) {
            (false, _) => "",
            (true, true) => " ↓",
            (true, false) => " ↑",
        };
        div().flex().justify_end().w(px(96.)).child(
            Button::new(label)
                .ghost()
                .xsmall()
                .label(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // A second click on the sorted column turns it round: least first.
                    this.descending = this.by_mem != mem || !this.descending;
                    this.by_mem = mem;
                    cx.notify();
                })),
        )
    }

    fn processes(&self, s: &Snapshot, cx: &mut Context<Self>) -> AnyElement {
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
        let value = |on: bool, share: f32, text: String, cx: &App| {
            div()
                .relative()
                .flex()
                .justify_end()
                .w(px(96.))
                .children(on.then(|| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(relative(share.clamp(0., 100.) / 100.))
                        .bg(cx.theme().primary.opacity(0.16))
                }))
                .child(text)
        };
        panel("Top processes", cx)
            .child(self.head(
                "Top processes".into(),
                format!("{} running", s.processes.len()),
                None,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(muted("Name", cx)))
                    .child(cpu_head)
                    .child(mem_head),
            )
            .children(list.into_iter().map(|p| {
                div()
                    .id(("process", p.pid as usize))
                    .role(Role::Label)
                    .aria_label(format!(
                        "{}: CPU {:.1}%, memory {}",
                        p.name,
                        p.cpu,
                        bytes(p.mem)
                    ))
                    .flex()
                    .gap_2()
                    .py_1()
                    .border_b_1()
                    .border_color(cx.theme().muted)
                    .child(div().flex_1().min_w_0().truncate().child(p.name.clone()))
                    .child(value(!self.by_mem, p.cpu, format!("{:.1}%", p.cpu), cx))
                    .child(value(
                        self.by_mem,
                        percent_of(p.mem as f64, most as f64),
                        bytes(p.mem),
                        cx,
                    ))
            }))
            .into_any_element()
    }
}

/// Load of every logical core as a bar, so one pinned core shows at a glance.
fn cores(cores: &[f32], cx: &App) -> Stateful<Div> {
    let (top, load) = cores
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or_default();
    let step = match cores.len() {
        0..=16 => 1,
        17..=32 => 2,
        _ => 4,
    };
    div()
        .id("cores")
        .role(Role::Image)
        .aria_label(format!(
            "{} cores, busiest core {top}, {}",
            cores.len(),
            pct(load)
        ))
        .flex()
        .flex_col()
        .gap_1()
        .child(row(
            muted("Cores", cx),
            muted(format!("Busiest core {top}, {}", pct(load)), cx),
        ))
        .child(
            div()
                .flex()
                .gap_1()
                .children(cores.iter().enumerate().map(|(i, &v)| {
                    let tip = SharedString::from(format!("Core {i}: {}", pct(v)));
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
                                .flex()
                                .flex_col()
                                .justify_end()
                                .w_full()
                                .h(px(56.))
                                .bg(cx.theme().muted)
                                .child(
                                    div()
                                        .w_full()
                                        .h(relative(v.clamp(0., 100.) / 100.))
                                        .bg(heat(v, 60., 85.)),
                                ),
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

fn sensors(s: &Snapshot, cx: &App) -> Option<AnyElement> {
    // CPU and GPU temperatures sit in their own panels; this lists the rest.
    let package = s.temps.iter().position(|t| t.kind == TempKind::Cpu);
    let rest: Vec<_> = s
        .temps
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != package)
        .map(|(_, t)| t)
        .collect();
    (!rest.is_empty()).then(|| {
        panel("Other sensors", cx)
            .child(div().font_weight(FontWeight::MEDIUM).child("Other sensors"))
            .children(rest.into_iter().enumerate().map(|(i, t)| {
                div()
                    .id(("sensor", i))
                    .role(Role::Meter)
                    .aria_label(format!("{}: {}", t.label, temp(t.celsius)))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(120.)).truncate().child(t.label.clone()))
                    .child(
                        div()
                            .flex_1()
                            .child(bar(t.celsius, heat(t.celsius, 75., 90.), cx)),
                    )
                    .child(temp(t.celsius))
            }))
            .into_any_element()
    })
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        let store = store.read(cx);
        let Some(s) = store.snap.clone() else {
            let text = store.link.label();
            return div().p_6().child(muted(text, cx));
        };
        let narrow = f32::from(window.viewport_size().width) < NARROW;
        // Built first: it needs `cx` mutably, the other panels borrow the history from it.
        let processes = self.processes(&s, cx);
        let h = &self.store.read(cx).history;
        let cpu = self.cpu(&s, h, cx);
        let count = s.gpus.len();
        let mut gpus: Vec<(f32, AnyElement)> = s
            .gpus
            .iter()
            .enumerate()
            .map(|(i, g)| (1., self.gpu(g, i, count, h, cx)))
            .collect();
        let mut top = vec![(2., cpu)];
        let mut extra = None;
        // One GPU sits beside the CPU; several get their own line.
        if gpus.len() == 1 {
            top.append(&mut gpus);
        } else if !gpus.is_empty() {
            extra = Some(cells(narrow, gpus));
        }
        let middle = vec![
            (1., self.memory(&s, h, cx)),
            (1., self.disks(&s, h, cx)),
            (1., self.network(&s, h, cx)),
        ];
        let mut bottom = vec![(2., processes)];
        bottom.extend(sensors(&s, cx).map(|p| (1., p)));
        let host = &s.host;
        div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .child(row(
                div()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Overview"),
                    )
                    .child(muted(
                        format!(
                            "{} · {} (build {})",
                            host.name, host.os_version, host.kernel
                        ),
                        cx,
                    )),
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(muted("Up time", cx))
                    .child(
                        div()
                            .text_size(px(22.))
                            .child(logic::duration(host.uptime_s)),
                    ),
            ))
            .child(cells(narrow, top))
            .children(extra)
            .child(cells(narrow, middle))
            .child(cells(narrow, bottom))
    }
}
