//! Same content as `desktop/src/pages/Settings.tsx`.

use super::{PageId, follow};
use crate::host;
use crate::i18n::{Lang, t, tf};
use crate::shell::{elevation_entity, request_elevate};
use crate::store::Store;
use crate::theme::Scheme;
use crate::widgets::{
    HeldSlider, HeldToggle, Scroll, SliderSpec, control, error_line, muted, panel,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable};
use gpui_kit::*;
use sysvane_wire::{ControlId, ControlValue, DeviceId};

const REPO: &str = "https://github.com/sangf82/sysvane";
const MAX_WIDTH: f32 = 880.;

struct Settings {
    store: Entity<Store>,
    scroll: Scroll,
    autostart: Entity<HeldToggle>,
    low_battery: Option<Entity<HeldSlider>>,
    fake_level: Option<Entity<HeldSlider>>,
    log_error: Option<String>,
    /// Tracks whether we already subscribed to the shared `Elevation` entity.
    watching_elevation: bool,
}

pub fn build(store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        follow(&store, PageId::Settings, cx, |_, _, _| {});
        let autostart = cx.new(|cx| {
            HeldToggle::new(
                store.clone(),
                PageId::Settings,
                (DeviceId::Core, ControlId::Autostart),
                "Start with Windows",
                cx,
            )
        });
        let low_battery = store
            .read(cx)
            .snap
            .as_deref()
            .and_then(|s| control(s, &DeviceId::Core, &ControlId::BatteryLowThreshold))
            .is_some()
            .then(|| make_low_battery_slider(store.clone(), window, cx));
        let fake_level = store
            .read(cx)
            .snap
            .as_deref()
            .and_then(|s| control(s, &DeviceId::Fake, &ControlId::Level))
            .is_some()
            .then(|| make_fake_slider(store.clone(), window, cx));
        Settings {
            store,
            scroll: Scroll::new(cx),
            autostart,
            low_battery,
            fake_level,
            log_error: None,
            watching_elevation: false,
        }
    })
    .into()
}

fn make_low_battery_slider(
    store: Entity<Store>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<HeldSlider> {
    cx.new(|cx| {
        HeldSlider::new(
            store,
            SliderSpec::new(
                PageId::Settings,
                DeviceId::Core,
                ControlId::BatteryLowThreshold,
                "Low battery warning",
                1,
                50,
            )
            .unit("%"),
            |s| match control(s, &DeviceId::Core, &ControlId::BatteryLowThreshold) {
                Some(ControlValue::Int(v)) => Some(*v),
                _ => None,
            },
            window,
            cx,
        )
    })
}

fn make_fake_slider(store: Entity<Store>, window: &mut Window, cx: &mut App) -> Entity<HeldSlider> {
    cx.new(|cx| {
        HeldSlider::new(
            store,
            SliderSpec::new(
                PageId::Settings,
                DeviceId::Fake,
                ControlId::Level,
                "Level",
                0,
                100,
            ),
            |s| match control(s, &DeviceId::Fake, &ControlId::Level) {
                Some(ControlValue::Int(v)) => Some(*v),
                _ => None,
            },
            window,
            cx,
        )
    })
}

fn setting_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    let desc = desc.into();
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(format!("{label}. {desc}"))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(200.))
                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                .child(muted(desc, cx)),
        )
        .child(div().flex_none().flex().items_center().gap_2().child(right))
}

fn section_heading(id: &'static str, title: &'static str) -> Stateful<Div> {
    let title = t(title);
    div()
        .id(id)
        .role(Role::Heading)
        .aria_label(title)
        .font_weight(FontWeight::MEDIUM)
        .child(title)
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.watching_elevation
            && let Some(elev) = elevation_entity(cx)
        {
            self.watching_elevation = true;
            cx.observe(&elev, |_, _, cx| cx.notify()).detach();
        }

        let (online, lang, scheme, snap) = {
            let s = self.store.read(cx);
            (s.online(), s.lang, s.scheme, s.snap.clone())
        };
        let Some(snap) = snap else {
            return div().into_any_element();
        };

        // Keep dynamic optional sliders aligned with what the snapshot currently exposes.
        let has_low_bat =
            control(&snap, &DeviceId::Core, &ControlId::BatteryLowThreshold).is_some();
        if has_low_bat && self.low_battery.is_none() {
            self.low_battery = Some(make_low_battery_slider(self.store.clone(), window, cx));
        } else if !has_low_bat {
            self.low_battery = None;
        }
        let has_fake = control(&snap, &DeviceId::Fake, &ControlId::Level).is_some();
        if has_fake && self.fake_level.is_none() {
            self.fake_level = Some(make_fake_slider(self.store.clone(), window, cx));
        } else if !has_fake {
            self.fake_level = None;
        }

        let elev_state = elevation_entity(cx).map(|e| {
            let r = e.read(cx);
            (r.busy, r.error.is_some())
        });
        let (elevating, had_elev_error) = elev_state.unwrap_or((false, false));

        let core = snap.devices.iter().find(|d| d.id == DeviceId::Core);
        let fake = snap.devices.iter().find(|d| d.id == DeviceId::Fake);
        let host = &snap.host;

        let lang_buttons = [Lang::Auto, Lang::En, Lang::Vi].into_iter().map(|opt| {
            let store = self.store.clone();
            let label = opt.label();
            Button::new(SharedString::from(format!("lang-{}", opt.name())))
                .ghost()
                .xsmall()
                .selected(lang == opt)
                .toggled(lang == opt)
                .label(label)
                .accessibility_label(format!("{}: {label}", t("Language")))
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_lang(opt, cx)))
        });

        let theme_buttons = [Scheme::System, Scheme::Light, Scheme::Dark]
            .into_iter()
            .map(|opt| {
                let store = self.store.clone();
                let label = t(opt.label());
                Button::new(SharedString::from(format!("theme-{}", opt.name())))
                    .ghost()
                    .xsmall()
                    .selected(scheme == opt)
                    .toggled(scheme == opt)
                    .label(label)
                    .accessibility_label(format!("{}: {label}", t("Theme")))
                    .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_scheme(opt, cx)))
            });

        let admin_desc = if let Some(why) = &host.data_dir_error {
            tf("Data folder is not trusted: {why}", &[("why", why)])
        } else if host.admin {
            if host.pawnio {
                t("CPU temp: PawnIO ok").into()
            } else {
                t("CPU temp: PawnIO missing").into()
            }
        } else {
            t("Administrator rights are needed to read CPU temperature and control devices. Settings changed in normal mode are saved separately.").into()
        };

        let store_elev = self.store.clone();
        let admin_control: AnyElement = if host.admin {
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(t("Yes"))
                .into_any_element()
        } else {
            let btn_label = if elevating {
                t("Restarting…")
            } else if had_elev_error {
                t("Try again")
            } else {
                t("Restart as administrator")
            };
            Button::new("settings-elevate")
                .outline()
                .xsmall()
                .disabled(elevating || (!online && !had_elev_error))
                .label(btn_label)
                .accessibility_label(btn_label)
                .on_click(move |_, window, cx| {
                    request_elevate(store_elev.clone(), window, cx);
                })
                .into_any_element()
        };

        let core_ver = if host.core_version.is_empty() {
            "—"
        } else {
            &host.core_version
        };
        let log_dir = if host.log_dir.is_empty() {
            t("Log folder").to_string()
        } else {
            host.log_dir.clone()
        };
        let is_admin = host.admin;

        let general = panel(t("General"), cx)
            .child(section_heading("general-h", "General"))
            .child(setting_row(
                "setting-lang",
                t("Language"),
                t("Auto follows the Windows language."),
                div().flex().flex_wrap().gap_1().children(lang_buttons),
                cx,
            ))
            .child(setting_row(
                "setting-theme",
                t("Theme"),
                t("Auto follows the Windows theme."),
                div().flex().flex_wrap().gap_1().children(theme_buttons),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.autostart.clone())
                    .child(muted(
                        if core.is_some() && online {
                            t("Starts SysVane in the tray when you sign in.")
                        } else {
                            t("Core not running")
                        },
                        cx,
                    ))
                    .children(core.and_then(|c| c.error.clone()).map(|err| {
                        error_line(
                            "autostart-core-error",
                            tf("Could not change this: {why}", &[("why", &err)]),
                            cx,
                        )
                    })),
            )
            .children(self.low_battery.clone().map(|slider| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(slider)
                    .child(muted(t("Low battery threshold percentage (1–50%)."), cx))
            }));

        let updates = panel(t("Updates"), cx)
            .child(section_heading("updates-h", "Updates"))
            .child(setting_row(
                "setting-version",
                t("Version"),
                env!("CARGO_PKG_VERSION"),
                muted(
                    t("Automatic updates are not available in this preview window yet."),
                    cx,
                ),
                cx,
            ));

        let system = panel(t("System"), cx)
            .child(section_heading("system-h", "System"))
            .child(setting_row(
                "setting-admin",
                t("Administrator"),
                admin_desc,
                admin_control,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(setting_row(
                        "setting-logs",
                        tf("Core {v}", &[("v", core_ver)]),
                        log_dir,
                        Button::new("open-logs")
                            .outline()
                            .xsmall()
                            .label(t("Open"))
                            .accessibility_label(t("Open log folder"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.log_error = host::open_log_folder(is_admin).err();
                                cx.notify();
                            })),
                        cx,
                    ))
                    .children(self.log_error.clone().map(|err| {
                        error_line(
                            "log-folder-error",
                            tf("Could not change this: {why}", &[("why", &err)]),
                            cx,
                        )
                    })),
            );

        let advanced = fake.and_then(|f| {
            let slider = self.fake_level.clone()?;
            Some(
                panel(t("Advanced"), cx)
                    .child(section_heading("advanced-h", "Advanced"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t("Test device")),
                            )
                            .child(slider)
                            .child(muted(t("Moves a simulated device. For testing only."), cx))
                            .children(f.error.clone().map(|err| {
                                error_line(
                                    "fake-core-error",
                                    tf("Could not change this: {why}", &[("why", &err)]),
                                    cx,
                                )
                            })),
                    ),
            )
        });

        let about = panel(t("About"), cx)
            .child(section_heading("about-h", "About"))
            .child(setting_row(
                "setting-about",
                t("SysVane"),
                t("A very low-RAM, tray-first Windows app for monitoring your PC and controlling its devices."),
                div(),
                cx,
            ))
            .child(setting_row(
                "setting-github",
                "GitHub",
                "sangf82/sysvane",
                Button::new("open-github")
                    .outline()
                    .xsmall()
                    .label(t("Open"))
                    .accessibility_label("GitHub: sangf82/sysvane")
                    .on_click(|_, _, cx| cx.open_url(REPO)),
                cx,
            ))
            .child(muted(
                t("CPU temperature: PawnIO by namazso (driver GPL-2.0, modules LGPL-2.1)"),
                cx,
            ));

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
                    .aria_label(t("Settings"))
                    .text_2xl()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("Settings")),
            )
            .child(general)
            .child(updates)
            .child(system)
            .children(advanced)
            .child(about);

        self.scroll.area(t("Settings"), page).into_any_element()
    }
}
