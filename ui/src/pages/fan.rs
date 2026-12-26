//! Fan monitoring and control page. Motherboard headers are read-only whenever
//! `FanHeader::write_denied_reason` is set; only headers the core explicitly permits show controls.

use super::PageId;
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{
    HeldSlider, Scroll, SliderSpec, bar, error_line, labeled_panel, muted, panel, row, said,
    selected_aria,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;
use sysvane_wire::{
    ControlId, ControlValue, Device, DeviceId, FanCurvePoint, FanHeader, FanKind, FanMode,
    FanProfile, FanTempSource, Snapshot,
};

const MAX_WIDTH: f32 = 1120.;
/// The core reads fan speeds only while this page is on screen; it drops the lease after about 6 s.
const LEASE_RENEW: std::time::Duration = std::time::Duration::from_secs(2);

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
    match rpm {
        None => t("n/a").to_string(),
        // An empty header and a fan that stands still on purpose look the same: not a fault.
        Some(0) => t("No rotation signal").to_string(),
        Some(v) => format!("{v} RPM"),
    }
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

/// `ControlId::FanMode` applies to the whole controller chip: only allow switching to `Manual`
/// when every header on the chip is writable, not a pump, and has a known mode.
fn can_manual_chip(headers: &[FanHeader]) -> bool {
    !headers.is_empty()
        && headers
            .iter()
            .all(|h| h.write_denied_reason.is_none() && h.kind != FanKind::Pump && h.mode.is_some())
}

fn chip_mode(headers: &[FanHeader]) -> Option<FanMode> {
    let first = headers.first()?.mode?;
    headers
        .iter()
        .all(|h| h.mode == Some(first))
        .then_some(first)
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
    /// `(min_duty_pct, slider)` only for headers whose `write_denied_reason` is `None` and `duty_pct` is known.
    sliders: HashMap<(u8, u8), (u8, Entity<HeldSlider>)>,
    errors: HashMap<u8, String>,
    /// The controllers that were told this page is on screen.
    watching: Vec<DeviceId>,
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
            watching: Vec::new(),
        };
        cx.spawn_in(window, async move |this, cx| {
            loop {
                if this
                    .update_in(cx, |this, window, cx| this.renew(window.is_visible(), cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(LEASE_RENEW).await;
            }
        })
        .detach();
        if let Some(snap) = store.read(cx).snap.clone() {
            page.sync_sliders(&snap, window, cx);
        }
        // Single observer (no duplicate `follow`).
        let store_obs = store.clone();
        cx.observe_in(&store, window, move |this, _, window, cx| {
            let state = store_obs.read(cx);
            let shown = super::shown(state, PageId::Fan);
            // At once on arriving and leaving, not at the next renewal.
            if shown == this.watching.is_empty() {
                this.renew(window.is_visible(), cx);
            }
            if !shown {
                return;
            }
            let state = store_obs.read(cx);
            if let Some(snap) = state.snap.clone() {
                this.sync_sliders(&snap, window, cx);
            }
            cx.notify();
        })
        .detach();
        page
    }

    fn renew(&mut self, window_visible: bool, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let on = window_visible && store.online() && super::shown(store, PageId::Fan);
        let fans: Vec<DeviceId> = match &store.snap {
            Some(snap) if on => fan_devices(snap).iter().map(|d| d.id.clone()).collect(),
            _ => Vec::new(),
        };
        for id in &fans {
            drop(store.send(id.clone(), ControlId::Preview, ControlValue::Bool(true)));
        }
        for id in self.watching.iter().filter(|id| !fans.contains(id)) {
            drop(store.send(id.clone(), ControlId::Preview, ControlValue::Bool(false)));
        }
        self.watching = fans;
    }

    fn sync_sliders(&mut self, snap: &Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        let mut alive = Vec::new();
        for dev in fan_devices(snap) {
            let DeviceId::Fan(chip) = dev.id else {
                continue;
            };
            for h in &dev.fans {
                if h.write_denied_reason.is_some()
                    || h.kind == FanKind::Pump
                    || h.mode.is_none()
                    || h.duty_pct.is_none()
                {
                    continue;
                }
                let key = (chip, h.id);
                alive.push(key);
                let min_u8 = h.min_duty_pct.min(100);
                let needs_new = self
                    .sliders
                    .get(&key)
                    .is_none_or(|(cached_min, _)| *cached_min != min_u8);
                if needs_new {
                    let store = self.store.clone();
                    let min = i64::from(min_u8);
                    let id = h.id;
                    let dev_id = DeviceId::Fan(chip);
                    let entity = cx.new(|cx| {
                        HeldSlider::new(
                            store,
                            SliderSpec::new(
                                PageId::Fan,
                                dev_id.clone(),
                                ControlId::FanSpeed(id),
                                "Manual duty",
                                min,
                                100,
                            )
                            .unit("%"),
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
                    });
                    self.sliders.insert(key, (min_u8, entity));
                }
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

    fn render_header(&self, chip: u8, header: &FanHeader, cx: &mut Context<Self>) -> Stateful<Div> {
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
        let slider = self.sliders.get(&(chip, header.id)).map(|(_, s)| s.clone());
        let curve_summary = header
            .curve
            .iter()
            .map(|p| format!("{:.0}°C → {}%", p.temp_c, p.duty_pct))
            .collect::<Vec<_>>()
            .join(" · ");

        labeled_panel(
            SharedString::from(format!("fan-{chip}-{}", header.id)),
            header.name.clone(),
            cx,
        )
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
                    .child(muted(t("BIOS sensor"), cx))
                    .child(div().text_sm().child(temp_source_label(header.temp_source))),
            )
            .when(header.profile.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(muted(t("BIOS setting"), cx))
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
        .when(
            writable && header.kind != FanKind::Pump && header.mode == Some(FanMode::Manual),
            |d| match slider {
                Some(sl) => d.child(sl),
                None => d.child(muted(t("Manual duty unavailable"), cx)),
            },
        )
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
                .map(|h| self.render_header(chip, h, cx))
                .collect();
            let any_writable = dev.fans.iter().any(|h| h.write_denied_reason.is_none());
            let allow_manual = can_manual_chip(&dev.fans);
            let mode = chip_mode(&dev.fans);
            let mode_bar = any_writable.then(|| {
                let is_bios = mode == Some(FanMode::Bios);
                let is_manual = mode == Some(FanMode::Manual);
                labeled_panel(
                    SharedString::from(format!("fan-chip-mode-{chip}")),
                    t("Controller mode"),
                    cx,
                )
                .child(
                    row(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("Controller mode")),
                            )
                            .child(muted(t("Mode applies to all headers on this controller."), cx)),
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child({
                                let b = Button::new(SharedString::from(format!(
                                    "fan-mode-bios-{chip}"
                                )))
                                .xsmall()
                                .disabled(!online)
                                .selected(is_bios)
                                .accessibility_label(selected_aria(t("BIOS"), is_bios))
                                .label(t("BIOS"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_mode(chip, FanMode::Bios, cx);
                                }));
                                if is_bios { b.primary() } else { b.ghost() }
                            })
                            .child({
                                let b = Button::new(SharedString::from(format!(
                                    "fan-mode-manual-{chip}"
                                )))
                                .xsmall()
                                .disabled(!online || !allow_manual)
                                .selected(is_manual)
                                .accessibility_label(selected_aria(t("Manual"), is_manual))
                                .label(t("Manual"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_mode(chip, FanMode::Manual, cx);
                                }));
                                if is_manual { b.primary() } else { b.ghost() }
                            }),
                    )
                    .flex_wrap(),
                )
                .when(!allow_manual, |el| {
                    el.child(muted(
                        t("Manual mode is disabled because this controller has read-only, pump, or unknown-mode headers."),
                        cx,
                    ))
                })
            });
            // A refused command is prefixed; a device's own error (often a failed read) is shown as is.
            let err = self
                .errors
                .get(&chip)
                .map(|e| tf("Could not change this: {why}", &[("why", e)]))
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
                    .children(mode_bar)
                    .when(header_cards.is_empty(), |d| {
                        d.child(muted(t("No fan headers reported."), cx))
                    })
                    .children(header_cards)
                    .children(err.map(|e| {
                        error_line(SharedString::from(format!("fan-chip-error-{chip}")), e, cx)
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
        assert_eq!(rpm_text(Some(0)), "No rotation signal");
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

    #[test]
    fn blocks_chip_manual_mode_when_pump_readonly_or_unknown() {
        use super::can_manual_chip;
        use sysvane_wire::{FanHeader, FanKind, FanMode, FanTempSource};
        let base = |kind, mode, deny: Option<&str>| FanHeader {
            id: 0,
            name: "F".into(),
            kind,
            rpm: Some(1000),
            duty_pct: Some(50),
            mode,
            temp_source: FanTempSource::Cpu,
            min_duty_pct: 20,
            profile: None,
            curve: vec![],
            write_denied_reason: deny.map(str::to_string),
        };
        assert!(!can_manual_chip(&[]));
        assert!(can_manual_chip(&[base(
            FanKind::ChassisFan,
            Some(FanMode::Bios),
            None
        )]));
        assert!(!can_manual_chip(&[base(
            FanKind::Pump,
            Some(FanMode::Bios),
            None
        )]));
        assert!(!can_manual_chip(&[base(FanKind::ChassisFan, None, None)]));
        assert!(!can_manual_chip(&[
            base(FanKind::ChassisFan, Some(FanMode::Bios), None),
            base(FanKind::CpuFan, Some(FanMode::Bios), Some("ro")),
        ]));
    }
}
