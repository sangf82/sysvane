//! The home page: what is used every day, each tile opening its detail page. A tile without data
//! is left out; charts live on the Performance page.

use super::devices::{battery_color, battery_kind_label, battery_status_text, battery_summary};
use super::rgb;
use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::widgets::{HeldToggle, Scroll, bar, error_line, muted, row};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use sysvane_ui_logic::format;
use sysvane_ui_logic::metrics::{self, res};
use sysvane_wire::{BatteryDevice, ControlId, DeviceId, FanKind, Gpu, Proc, Snapshot};

const MAX_WIDTH: f32 = 1360.;
/// The sidebar and the page padding.
const AROUND: f32 = 188. + 48.;
/// Below this content width the big numbers go two to a line and the cards one.
const NARROW: f32 = 640.;
const BUSIEST: usize = 5;

/// A headline number: the temperature where one can be read, else the load.
#[derive(Debug, PartialEq)]
enum Reading {
    Temp(f32),
    Usage(f32),
}

impl Reading {
    fn value(&self) -> String {
        match *self {
            Reading::Temp(c) => format::temp(c.into()),
            Reading::Usage(u) => format::pct(u.into(), 0),
        }
    }

    fn caption(&self) -> &'static str {
        match self {
            Reading::Temp(_) => t("Temperature"),
            Reading::Usage(_) => t("Usage"),
        }
    }
}

fn cpu_reading(s: &Snapshot) -> Reading {
    metrics::cpu_temp(&s.temps).map_or(Reading::Usage(s.cpu.usage), |t| Reading::Temp(t.celsius))
}

/// The first discrete GPU, else the first one, with its place in the list.
fn main_gpu(gpus: &[Gpu]) -> Option<(usize, &Gpu)> {
    let discrete = gpus.iter().enumerate().find(|(_, g)| !g.integrated);
    discrete.or_else(|| gpus.iter().enumerate().next())
}

fn gpu_reading(g: &Gpu) -> Reading {
    g.temp_c
        .map_or(Reading::Usage(g.util as f32), |c| Reading::Temp(c as f32))
}

/// The CPU fan while it turns, else any turning fan, else a fan that reads 0. With its RPM.
fn main_fan(s: &Snapshot) -> Option<(&str, u32)> {
    let fans = || {
        s.devices
            .iter()
            .flat_map(|d| &d.fans)
            .filter_map(|f| Some((f, f.rpm?)))
    };
    fans()
        .find(|(f, rpm)| f.kind == FanKind::CpuFan && *rpm > 0)
        .or_else(|| fans().find(|(_, rpm)| *rpm > 0))
        .or_else(|| fans().next())
        .map(|(f, rpm)| (f.name.as_str(), rpm))
}

/// Heaviest first: by CPU, then by memory.
fn busiest(processes: &[Proc], n: usize) -> Vec<&Proc> {
    let mut list: Vec<&Proc> = processes.iter().collect();
    list.sort_by(|a, b| {
        b.cpu
            .total_cmp(&a.cpu)
            .then_with(|| b.mem.cmp(&a.mem))
            .then_with(|| a.name.cmp(&b.name))
    });
    list.truncate(n);
    list
}

struct Overview {
    store: Entity<Store>,
    scroll: Scroll,
    lights: Entity<HeldToggle>,
}

pub fn build(store: Entity<Store>, _window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        follow(&store, PageId::Overview, cx, |_, _, _| {});
        let lights = cx.new(|cx| {
            HeldToggle::new(
                store.clone(),
                PageId::Overview,
                (DeviceId::Rgb, ControlId::Enable),
                "Turn on the lighting profile",
                cx,
            )
        });
        Overview {
            store,
            scroll: Scroll::new(cx),
            lights,
        }
    })
    .into()
}

impl Overview {
    /// A button over `content` that opens `page`. A screen reader hears `spoken` and nothing else
    /// of the content, so it must say everything shown.
    fn link(
        &self,
        id: &'static str,
        spoken: String,
        page: PageId,
        resource: String,
        content: impl IntoElement,
        cx: &App,
    ) -> Button {
        let store = self.store.clone();
        Button::new(id)
            .ghost()
            .w_full()
            .h_auto()
            .p_4()
            .rounded(cx.theme().radius_lg)
            .accessibility_label(spoken)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .child(content),
            )
            .on_click(move |_, _, cx| store.update(cx, |s, cx| s.open(page, resource.clone(), cx)))
    }

    #[allow(clippy::too_many_arguments)]
    fn number(
        &self,
        id: &'static str,
        title: &str,
        value: String,
        caption: String,
        page: PageId,
        resource: String,
        cx: &App,
    ) -> Div {
        let spoken = format!("{title}: {value}, {caption}");
        let content = div()
            .flex()
            .flex_col()
            .items_start()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_size(px(30.))
                    .line_height(px(40.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(value),
            )
            .child(muted(caption, cx).w_full().truncate().text_left());
        card(cx).child(self.link(id, spoken, page, resource, content, cx))
    }

    fn numbers(&self, s: &Snapshot, cx: &App) -> Vec<Div> {
        let cpu = cpu_reading(s);
        let mut tiles = vec![self.number(
            "home-cpu",
            "CPU",
            cpu.value(),
            cpu.caption().into(),
            PageId::Performance,
            res::CPU.into(),
            cx,
        )];
        if let Some((i, g)) = main_gpu(&s.gpus) {
            let gpu = gpu_reading(g);
            tiles.push(self.number(
                "home-gpu",
                "GPU",
                gpu.value(),
                format!("{} · {}", gpu.caption(), metrics::short_gpu_name(&g.name)),
                PageId::Performance,
                res::gpu(i),
                cx,
            ));
        }
        if s.mem.total > 0 {
            let used = format::bytes(s.mem.used as f64);
            let total = format::bytes(s.mem.total as f64);
            tiles.push(self.number(
                "home-ram",
                "RAM",
                format::pct(metrics::mem_percent(s), 0),
                tf("{a} of {b}", &[("a", &used), ("b", &total)]),
                PageId::Performance,
                res::MEM.into(),
                cx,
            ));
        }
        if let Some((name, rpm)) = main_fan(s) {
            tiles.push(self.number(
                "home-fan",
                t("Fans"),
                rpm.to_string(),
                format!("RPM · {name}"),
                PageId::Fan,
                String::new(),
                cx,
            ));
        }
        tiles
    }

    fn lighting(&self, s: &Snapshot, cx: &App) -> Option<Div> {
        let device = rgb::rgb_device(s)?;
        let lights = rgb::summary(s)?;
        let title = t("RGB lighting");
        let colors: Vec<String> = lights.colors.iter().map(|c| format!("#{c}")).collect();
        let mut spoken = format!("{title}: {}", lights.mode);
        if !colors.is_empty() {
            spoken = format!("{spoken}, {}", colors.join(", "));
        }
        let content =
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .w_full()
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(muted(lights.mode, cx).w_full().truncate().text_left())
                .when(!lights.colors.is_empty(), |d| {
                    d.child(div().flex().flex_wrap().gap_2().children(
                        lights.colors.iter().filter_map(|hex| {
                            let color = u32::from_str_radix(hex, 16).ok()?;
                            Some(
                                div()
                                    .size_5()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .bg(gpui_kit::rgb(color)),
                            )
                        }),
                    ))
                });
        let toggle = device
            .controls
            .iter()
            .any(|c| c.id == ControlId::Enable)
            .then(|| div().px_4().pb_4().child(self.lights.clone()));
        let error = device.error.clone().map(|e| {
            div()
                .px_4()
                .pb_4()
                .child(error_line("home-rgb-error", e, cx))
        });
        Some(
            card(cx)
                .child(self.link("home-rgb", spoken, PageId::Rgb, String::new(), content, cx))
                .children(toggle)
                .children(error),
        )
    }

    fn batteries(&self, s: &Snapshot, cx: &App) -> Option<Div> {
        if s.batteries.is_empty() {
            return None;
        }
        let title = t("Battery");
        let spoken: Vec<String> = s.batteries.iter().map(spoken_battery).collect();
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .w_full()
            .min_w_0()
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .children(s.batteries.iter().map(|b| battery_line(b, cx)));
        let spoken = format!("{title}. {}", spoken.join(". "));
        Some(card(cx).child(self.link(
            "home-battery",
            spoken,
            PageId::Devices,
            String::new(),
            content,
            cx,
        )))
    }

    fn processes(&self, s: &Snapshot, cx: &App) -> Option<Div> {
        let list = busiest(&s.processes, BUSIEST);
        if list.is_empty() {
            return None;
        }
        let title = t("Top processes");
        let running = tf("{n} running", &[("n", &s.processes.len().to_string())]);
        let mut spoken = vec![format!("{title}, {running}")];
        let lines = list.iter().map(|p| {
            let cpu = format::pct(p.cpu.into(), 1);
            let mem = format::bytes(p.mem as f64);
            spoken.push(tf(
                "{name}: CPU {cpu}, memory {mem}",
                &[("name", &p.name), ("cpu", &cpu), ("mem", &mem)],
            ));
            div()
                .flex()
                .gap_3()
                .w_full()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_left()
                        .child(p.name.clone()),
                )
                .child(div().flex_none().child(format!("{cpu} CPU")))
                .child(div().flex_none().w(px(88.)).text_right().child(mem))
        });
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(row(
                div().font_weight(FontWeight::MEDIUM).child(title),
                muted(running, cx),
            ))
            .children(lines);
        let spoken = spoken.join(". ");
        Some(card(cx).child(self.link(
            "home-processes",
            spoken,
            PageId::Processes,
            String::new(),
            content,
            cx,
        )))
    }
}

/// The frame of a tile.
fn card(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius_lg)
}

fn spoken_battery(b: &BatteryDevice) -> String {
    format!(
        "{}, {}: {}",
        b.name,
        t(battery_kind_label(b.kind)),
        battery_status_text(b)
    )
}

fn battery_line(b: &BatteryDevice, cx: &App) -> Div {
    let (pct, _, low) = battery_summary(b);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .w_full()
        .child(row(
            div().min_w_0().truncate().child(b.name.clone()),
            muted(battery_status_text(b), cx).flex_none(),
        ))
        .children(pct.map(|p| bar(p.into(), battery_color(b, low, cx), cx)))
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = self.store.read(cx).snap.clone() else {
            return div().into_any_element();
        };
        let width = (f32::from(window.viewport_size().width) - AROUND).min(MAX_WIDTH - 48.);
        let narrow = width < NARROW;
        let numbers = self.numbers(&s, cx);
        let per_line = if narrow { 2 } else { numbers.len() as u16 };
        let cards: Vec<Div> = [self.lighting(&s, cx), self.batteries(&s, cx)]
            .into_iter()
            .flatten()
            .collect();
        let beside = if narrow { 1 } else { cards.len().max(1) as u16 };
        let page = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .w_full()
            .max_w(px(MAX_WIDTH))
            .mx_auto()
            .child(
                div()
                    .id("title")
                    .role(Role::Heading)
                    .aria_label(t("Home"))
                    .text_2xl()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("Home")),
            )
            .child(div().grid().grid_cols(per_line).gap_4().children(numbers))
            .when(!cards.is_empty(), |d| {
                d.child(div().grid().grid_cols(beside).gap_4().children(cards))
            })
            .children(self.processes(&s, cx));
        self.scroll.area(t("Home"), page).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{Reading, busiest, cpu_reading, gpu_reading, main_fan, main_gpu};
    use sysvane_wire::{FanHeader, FanKind, Gpu, Proc, TempKind, sample};

    #[test]
    fn the_cpu_shows_its_temperature_and_else_its_usage() {
        let mut s = sample();
        s.cpu.usage = 40.;
        s.temps.truncate(1);
        s.temps[0].kind = TempKind::Cpu;
        s.temps[0].celsius = 64.;
        assert_eq!(cpu_reading(&s), Reading::Temp(64.));
        s.temps[0].kind = TempKind::Sensor;
        assert_eq!(cpu_reading(&s), Reading::Usage(40.));
    }

    #[test]
    fn the_discrete_gpu_wins_over_the_first() {
        let one = sample().gpus[0].clone();
        let gpu = |integrated| Gpu {
            integrated,
            ..one.clone()
        };
        let pick = |list: &[Gpu]| main_gpu(list).map(|(i, _)| i);
        assert_eq!(pick(&[gpu(true), gpu(false)]), Some(1));
        assert_eq!(pick(&[gpu(true), gpu(true)]), Some(0));
        assert_eq!(pick(&[]), None);
        let mut cold = gpu(false);
        (cold.temp_c, cold.util) = (None, 7);
        assert_eq!(gpu_reading(&cold), Reading::Usage(7.));
    }

    #[test]
    fn the_fan_shown_is_the_cpu_fan_that_turns() {
        let mut s = sample();
        let mut device = s.devices[0].clone();
        device.fans = vec![];
        let header = |name: &str, kind, rpm| FanHeader {
            id: 0,
            name: name.into(),
            kind,
            rpm,
            duty_pct: None,
            mode: None,
            temp_source: sysvane_wire::FanTempSource::Cpu,
            min_duty_pct: 0,
            profile: None,
            curve: vec![],
            write_denied_reason: None,
        };
        s.devices = vec![device];
        assert_eq!(main_fan(&s), None);
        s.devices[0].fans = vec![
            header("case", FanKind::ChassisFan, Some(900)),
            header("cpu", FanKind::CpuFan, Some(1200)),
        ];
        assert_eq!(main_fan(&s), Some(("cpu", 1200)));
        s.devices[0].fans[1].rpm = Some(0);
        assert_eq!(main_fan(&s), Some(("case", 900)));
        s.devices[0].fans[0].rpm = None;
        assert_eq!(main_fan(&s), Some(("cpu", 0)));
        s.devices[0].fans[1].rpm = None;
        assert_eq!(main_fan(&s), None);
    }

    #[test]
    fn the_busiest_processes_come_first() {
        let one = sample().processes[0].clone();
        let proc = |name: &str, cpu, mem| Proc {
            name: name.into(),
            cpu,
            mem,
            ..one.clone()
        };
        let list = [
            proc("idle", 0., 10),
            proc("big", 0., 900),
            proc("hot", 50., 1),
        ];
        let names: Vec<&str> = busiest(&list, 2).iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["hot", "big"]);
    }
}
