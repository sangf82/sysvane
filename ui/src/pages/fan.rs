//! Fan monitoring and control page. Motherboard headers are read-only whenever
//! `FanHeader::write_denied_reason` is set; only headers the core explicitly permits show controls.

use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{HeldSlider, Scroll, SliderSpec, bar, error_line, muted, panel, row, said};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use sysvane_wire::{
    ControlId, ControlValue, Device, DeviceId, FanCurvePoint, FanHeader, FanKind, FanMode,
    FanProfile, FanTempSource, Snapshot,
};

const MAX_WIDTH: f32 = 1120.;

fn kind_label(kind: FanKind) -> &'static str {
    match kind {
        FanKind::Pump => t("Pump"),
        FanKind::CpuFan => t("CPU fan"),
        FanKind::ChassisFan => t("Chassis fan"),
    }
}

fn mode_label(mode: Option<FanMode>) -> &'static str {
    match mode {
        Some(FanMode::Bios) => t("BIOS"),
        Some(FanMode::Manual) => t("Manual"),
        None => t("Unknown"),
    }
}

fn temp_source_label(source: FanTempSource) -> &'static str {
    match source {
        FanTempSource::Cpu => t("CPU"),
        FanTempSource::Gpu => t("GPU"),
        FanTempSource::Motherboard => t("Motherboard"),
        FanTempSource::Coolant => t("Coolant"),
        FanTempSource::Unknown => t("Unknown"),
    }
}

fn profile_label(profile: Option<FanProfile>) -> &'static str {
    match profile {
        Some(FanProfile::Silent) => t("Silent"),
        Some(FanProfile::Standard) => t("Standard"),
        Some(FanProfile::Turbo) => t("Turbo"),
        Some(FanProfile::FullSpeed) => t("Full speed"),
        None => t("n/a"),
    }
}

fn rpm_text(rpm: Option<u32>) -> String {
    rpm.map_or_else(|| t("n/a").to_string(), |v| format!("{v} RPM"))
}

fn duty_text(duty: Option<u8>) -> String {
    duty.map_or_else(|| t("n/a").to_string(), |v| format!("{v}%"))
}

fn fan_devices(snap: &Snapshot) -> Vec<&Device> {
    snap.devices
        .iter()
        .filter(|d| matches!(d.id, DeviceId::Fan(_)))
        .collect()
}

fn find_header(snap: &Snapshot, device: &DeviceId, header_id: u8) -> Option<FanHeader> {
    snap.devices
        .iter()
        .find(|d| d.id == *device)?
        .fans
        .iter()
        .find(|h| h.id == header_id)
        .cloned()
}

fn clamp_duty(duty: u8, min_duty: u8) -> u8 {
    duty.clamp(min_duty.min(100), 100)
}

fn curve_canvas(curve: &[FanCurvePoint], min_duty: u8, cx: &App) -> impl IntoElement {
    let pts: Vec<(f32, f32)> = curve
        .iter()
        .map(|p| (p.temp_c, f32::from(p.duty_pct)))
        .collect();
    let line_color = cx.theme().primary;
    let fill_color = cx.theme().primary.opacity(0.14);
    let grid_color = cx.theme().muted;
    let min_color = cx.theme().warning.opacity(0.65);
    let min_y_frac = 1. - (f32::from(min_duty.min(100)) / 100.);

    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            // Subtle 4x4 grid.
            for i in 1..4 {
                let x = b.left() + b.size.width * (i as f32 / 4.);
                let y = b.top() + b.size.height * (i as f32 / 4.);
                window.paint_quad(fill(
                    Bounds::new(point(x, b.top()), size(px(1.), b.size.height)),
                    grid_color,
                ));
                window.paint_quad(fill(
                    Bounds::new(point(b.left(), y), size(b.size.width, px(1.))),
                    grid_color,
                ));
            }
            // Minimum duty floor line when > 0.
            if min_duty > 0 {
                let y = b.top() + b.size.height * min_y_frac;
                window.paint_quad(fill(
                    Bounds::new(point(b.left(), y), size(b.size.width, px(1.))),
                    min_color,
                ));
            }
            if pts.len() < 2 {
                return;
            }
            let at = |temp_c: f32, duty: f32| {
                let x = ((temp_c - 20.) / 80.).clamp(0., 1.);
                let y = 1. - (duty / 100.).clamp(0., 1.);
                point(b.left() + b.size.width * x, b.top() + b.size.height * y)
            };
            let mut area = PathBuilder::fill();
            let mut line = PathBuilder::stroke(px(1.5));
            let first = at(pts[0].0, pts[0].1);
            area.move_to(point(first.x, b.bottom()));
            line.move_to(first);
            for &(temp_c, duty) in &pts {
                let p = at(temp_c, duty);
                area.line_to(p);
                line.line_to(p);
            }
            let last = at(pts[pts.len() - 1].0, pts[pts.len() - 1].1);
            area.line_to(point(last.x, b.bottom()));
            area.close();
            if let Ok(path) = area.build() {
                window.paint_path(path, fill_color);
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, line_color);
            }
            for &(temp_c, duty) in &pts {
                let p = at(temp_c, duty);
                window.paint_quad(fill(
                    Bounds::new(point(p.x - px(3.), p.y - px(3.)), size(px(6.), px(6.))),
                    line_color,
                ));
            }
        },
    )
    .size_full()
}

struct FanPage {
    store: Entity<Store>,
    scroll: Scroll,
    /// Sliders only exist for headers whose `write_denied_reason` is `None`.
    sliders: HashMap<(u8, u8), Entity<HeldSlider>>,
    errors: HashMap<u8, String>,
}

pub fn build(store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| FanPage::new(store, window, cx)).into()
}

impl FanPage {
    fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            store: store.clone(),
            scroll: Scroll::new(cx),
            sliders: HashMap::new(),
            errors: HashMap::new(),
        };
        if let Some(snap) = store.read(cx).snap.clone() {
            page.sync_sliders(&snap, window, cx);
        }
        let store_obs = store.clone();
        cx.observe_in(&store, window, move |this, _, window, cx| {
            let state = store_obs.read(cx);
            if !super::shown(state, PageId::Fan) {
                return;
            }
            if let Some(snap) = state.snap.clone() {
                this.sync_sliders(&snap, window, cx);
            }
            cx.notify();
        })
        .detach();
        follow(&store, PageId::Fan, cx, |_, _, _| {});
        page
    }

    fn sync_sliders(&mut self, snap: &Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        let mut alive = Vec::new();
        for dev in fan_devices(snap) {
            let DeviceId::Fan(chip) = dev.id else {
                continue;
            };
            for h in &dev.fans {
                if h.write_denied_reason.is_some() {
                    continue;
                }
                let key = (chip, h.id);
                alive.push(key);
                self.sliders.entry(key).or_insert_with(|| {
                    let store = self.store.clone();
                    let min = i64::from(h.min_duty_pct.min(100));
                    let id = h.id;
                    let dev_id = DeviceId::Fan(chip);
                    cx.new(|cx| {
                        HeldSlider::new(
                            store,
                            SliderSpec {
                                page: PageId::Fan,
                                device: dev_id.clone(),
                                control: ControlId::FanSpeed(id),
                                label: "Manual duty",
                                min,
                                max: 100,
                            },
                            move |s| {
                                find_header(s, &dev_id, id)
                                    .and_then(|hdr| {
                                        hdr.duty_pct.map(|d| clamp_duty(d, hdr.min_duty_pct))
                                    })
                                    .map(i64::from)
                            },
                            window,
                            cx,
                        )
                    })
                });
            }
        }
        self.sliders.retain(|k, _| alive.contains(k));
    }

    fn set_mode(&mut self, chip: u8, mode: FanMode, cx: &mut Context<Self>) {
        self.errors.remove(&chip);
        let value = match mode {
            FanMode::Bios => "bios",
            FanMode::Manual => "manual",
        };
        let reply = self.store.read(cx).send(
            DeviceId::Fan(chip),
            ControlId::FanMode,
            ControlValue::Text(value.to_string()),
        );
        cx.spawn(async move |this, cx| {
            if let Err(err) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.errors.insert(chip, err);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn render_header(
        &self,
        chip: u8,
        header: &FanHeader,
        online: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let writable = header.write_denied_reason.is_none();
        let duty = header.duty_pct.map(f64::from);
        let summary = format!(
            "{} · {} · {} · {}",
            header.name,
            kind_label(header.kind),
            rpm_text(header.rpm),
            duty_text(header.duty_pct),
        );
        let badge_label = if writable {
            mode_label(header.mode)
        } else {
            t("Read-only")
        };
        let slider = self.sliders.get(&(chip, header.id)).cloned();
        let curve_summary = header
            .curve
            .iter()
            .map(|p| format!("{:.0}°C → {}%", p.temp_c, p.duty_pct))
            .collect::<Vec<_>>()
            .join(" · ");

        panel(format!("fan-{chip}-{}-{}", header.id, header.name), cx)
            .child(
                row(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(header.name.clone()),
                        )
                        .child(muted(kind_label(header.kind), cx)),
                    div()
                        .id(SharedString::from(format!(
                            "fan-badge-{chip}-{}",
                            header.id
                        )))
                        .role(Role::Status)
                        .aria_label(badge_label)
                        .px_2()
                        .py_0p5()
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().muted)
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(badge_label),
                )
                .flex_wrap(),
            )
            .child(
                said(
                    SharedString::from(format!("fan-reading-{chip}-{}", header.id)),
                    summary,
                )
                .flex()
                .flex_wrap()
                .gap_4()
                .child(
                    div().flex().flex_col().child(muted(t("Speed"), cx)).child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(rpm_text(header.rpm)),
                    ),
                )
                .child(
                    div().flex().flex_col().child(muted(t("Duty"), cx)).child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(duty_text(header.duty_pct)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(muted(t("Mode"), cx))
                        .child(div().text_sm().child(mode_label(header.mode))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(muted(t("Sensor"), cx))
                        .child(div().text_sm().child(temp_source_label(header.temp_source))),
                )
                .when(header.profile.is_some(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(muted(t("Profile"), cx))
                            .child(div().text_sm().child(profile_label(header.profile))),
                    )
                }),
            )
            .when_some(duty, |d, v| d.child(bar(v, cx.theme().primary, cx)))
            .when(header.min_duty_pct > 0, |d| {
                d.child(muted(
                    tf(
                        "Minimum duty: {n}%",
                        &[("n", &header.min_duty_pct.to_string())],
                    ),
                    cx,
                ))
            })
            .when_some(header.write_denied_reason.clone(), |d, reason| {
                d.child(
                    said(
                        SharedString::from(format!("fan-readonly-{chip}-{}", header.id)),
                        reason.clone(),
                    )
                    .child(muted(reason, cx)),
                )
            })
            .when(writable, |d| {
                let is_manual = header.mode == Some(FanMode::Manual);
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(muted(t("Mode"), cx))
                        .child({
                            let b = Button::new(SharedString::from(format!(
                                "fan-mode-bios-{chip}-{}",
                                header.id
                            )))
                            .xsmall()
                            .disabled(!online)
                            .accessibility_label(t("BIOS"))
                            .label(t("BIOS"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.set_mode(chip, FanMode::Bios, cx);
                                },
                            ));
                            if header.mode == Some(FanMode::Bios) {
                                b.primary()
                            } else {
                                b.ghost()
                            }
                        })
                        .child({
                            let b = Button::new(SharedString::from(format!(
                                "fan-mode-manual-{chip}-{}",
                                header.id
                            )))
                            .xsmall()
                            .disabled(!online)
                            .accessibility_label(t("Manual"))
                            .label(t("Manual"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.set_mode(chip, FanMode::Manual, cx);
                                },
                            ));
                            if is_manual { b.primary() } else { b.ghost() }
                        }),
                )
                .when(is_manual, |d| d.children(slider))
            })
            .when(!header.curve.is_empty(), |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!(
                            "fan-curve-{chip}-{}",
                            header.id
                        )))
                        .role(Role::Image)
                        .aria_label(tf("Fan curve: {points}", &[("points", &curve_summary)]))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(row(muted(t("Fan curve"), cx), muted("100%", cx)))
                        .child(
                            div()
                                .relative()
                                .h(px(96.))
                                .w_full()
                                .border_1()
                                .border_color(strong_border(cx))
                                .rounded(cx.theme().radius)
                                .overflow_hidden()
                                .child(curve_canvas(&header.curve, header.min_duty_pct, cx)),
                        )
                        .child(row(muted("20 °C", cx), muted("100 °C", cx)))
                        .child(muted(curve_summary, cx)),
                )
            })
    }
}

impl Render for FanPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let online = store.online();
        let Some(snap) = store.snap.clone() else {
            return div().into_any_element();
        };
        let admin = snap.host.admin;
        let devs = fan_devices(&snap);
        let core_error = snap
            .devices
            .iter()
            .find(|d| d.id == DeviceId::Core)
            .and_then(|d| d.error.clone());

        let mut content = Vec::new();
        for dev in &devs {
            let DeviceId::Fan(chip) = dev.id else {
                continue;
            };
            let title = if dev.name.is_empty() {
                tf("Fan controller {n}", &[("n", &chip.to_string())])
            } else {
                dev.name.clone()
            };
            let header_cards: Vec<_> = dev
                .fans
                .iter()
                .map(|h| self.render_header(chip, h, online, cx))
                .collect();
            let err = self
                .errors
                .get(&chip)
                .cloned()
                .or_else(|| dev.error.clone());
            content.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .when_some(dev.model.clone(), |d, m| d.child(muted(m, cx))),
                    )
                    .when(header_cards.is_empty(), |d| {
                        d.child(muted(t("No fan headers reported."), cx))
                    })
                    .children(header_cards)
                    .children(err.map(|e| {
                        error_line(
                            SharedString::from(format!("fan-chip-error-{chip}")),
                            tf("Could not change this: {why}", &[("why", &e)]),
                            cx,
                        )
                    })),
            );
        }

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
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("title")
                            .role(Role::Heading)
                            .aria_label(t("Fans"))
                            .text_2xl()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("Fans")),
                    )
                    .child(muted(
                        t("Motherboard fan headers are read-only unless the core allows control."),
                        cx,
                    )),
            )
            .when(!admin, |d| {
                d.child(
                    panel(t("Needs administrator rights."), cx)
                        .child(muted(t("Needs administrator rights."), cx)),
                )
            })
            .when_some(core_error, |d, e| {
                d.child(error_line("fan-core-error", e, cx))
            })
            .when(devs.is_empty(), |d| {
                d.child(
                    panel(t("Fans"), cx).child(
                        said("fan-empty", t("No fan controller reported yet."))
                            .child(muted(t("No fan controller reported yet."), cx)),
                    ),
                )
            })
            .children(content);

        self.scroll.area(t("Fans"), page).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{clamp_duty, duty_text, rpm_text};

    #[test]
    fn formats_missing_and_present_readings() {
        assert_eq!(rpm_text(Some(1450)), "1450 RPM");
        assert_eq!(rpm_text(None), "n/a");
        assert_eq!(duty_text(Some(62)), "62%");
        assert_eq!(duty_text(None), "n/a");
    }

    #[test]
    fn enforces_minimum_duty_floor() {
        assert_eq!(clamp_duty(10, 40), 40);
        assert_eq!(clamp_duty(120, 40), 100);
        assert_eq!(clamp_duty(65, 40), 65);
        assert_eq!(clamp_duty(50, 120), 100);
    }
}
