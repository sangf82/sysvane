//! What every page reads: the last snapshot, its history, the pipe state, the open page, the
//! theme and the language. One `Store` lives as long as the app. Commands to the core go through `Store::send`.

use crate::command::{Commands, Reply};
use crate::i18n::{Lang, t, tf};
use crate::link::{self, Event};
use crate::pages::PageId;
use crate::prefs::Prefs;
use crate::theme::Scheme;
use gpui_kit::*;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use sysvane_ui_logic::series::{self, History};
use sysvane_wire::{Command, ControlId, ControlValue, DeviceId, PROTOCOL, Snapshot};

/// Tries in a row without a pipe before a mismatched or unreadable core counts as gone.
const GONE_AFTER: u32 = 3;

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Link {
    #[default]
    Connecting,
    /// No core has answered since the window opened.
    Missing,
    /// The pipe exists but has no free instance.
    Busy,
    Denied,
    Connected,
    /// The core was there and is gone; the last snapshot stays on screen.
    Lost,
    Mismatch(u32),
    Bad(String),
}

impl Link {
    pub fn label(&self) -> String {
        match self {
            Link::Connecting => t("Connecting to the core").into(),
            Link::Missing => t("The core is not running. Retrying.").into(),
            Link::Busy => t("The core is busy. Retrying.").into(),
            Link::Denied => {
                t("Access to the core was denied. It may be running as another user.").into()
            }
            Link::Connected => t("Core connected").into(),
            Link::Lost => t("Core disconnected. Reconnecting.").into(),
            Link::Mismatch(v) => tf(
                "Version mismatch: the core speaks protocol {v}, this window {ui}. Update SysVane.",
                &[("v", &v.to_string()), ("ui", &PROTOCOL.to_string())],
            ),
            Link::Bad(e) => tf("Unreadable data from the core: {why}", &[("why", e)]),
        }
    }
}

#[derive(Default)]
pub struct Store {
    pub snap: Option<Rc<Snapshot>>,
    pub history: History,
    pub link: Link,
    pub page: PageId,
    /// What the Performance page should show, e.g. `cpu` or `disk:C:\`.
    pub resource: String,
    /// Change it with `set_scheme`; the window follows.
    pub scheme: Scheme,
    /// Change it with `set_lang`.
    pub lang: Lang,
    /// Columns the Processes page hides. Change them with `set_hidden_columns`.
    pub hidden_columns: Vec<String>,
    /// Quarantined data folder name whose notice the user dismissed (persisted across runs).
    pub dismissed_quarantined: Option<String>,
    /// Where the preferences are kept; `None` keeps nothing.
    prefs: Option<PathBuf>,
    commands: Option<Commands>,
}

impl Store {
    /// The core is there and speaks this protocol: controls work only then.
    pub fn online(&self) -> bool {
        self.link == Link::Connected
    }

    pub fn apply(&mut self, event: Event) {
        let was_online = self.online();
        self.follow(event);
        if was_online
            && !self.online()
            && let Some(commands) = &self.commands
        {
            commands.end_session();
        }
    }

    fn follow(&mut self, event: Event) {
        let gone = match self.snap {
            Some(_) => Link::Lost,
            None => Link::Missing,
        };
        // What a restarting core of another version says must survive the gaps between restarts.
        let sticky = matches!(self.link, Link::Mismatch(_) | Link::Bad(_));
        match event {
            Event::Up => {
                if matches!(
                    self.link,
                    Link::Missing | Link::Lost | Link::Busy | Link::Denied
                ) {
                    self.link = Link::Connecting;
                }
            }
            Event::Down if !sticky => self.link = gone,
            Event::Absent(tries) if !sticky || tries >= GONE_AFTER => self.link = gone,
            Event::Down | Event::Absent(_) => {}
            Event::Busy => self.link = Link::Busy,
            Event::Denied => self.link = Link::Denied,
            Event::Snapshot(s) => {
                series::record_in_place(&mut self.history, &s);
                series::prune(&mut self.history, &s);
                self.snap = Some(Rc::new(*s));
                self.link = Link::Connected;
            }
            Event::Mismatch(v) => {
                self.snap = None;
                self.history.clear();
                self.link = Link::Mismatch(v);
            }
            Event::Bad(mut e) => {
                if let Some((end, _)) = e.char_indices().nth(120) {
                    e.truncate(end);
                }
                self.link = Link::Bad(e);
            }
        }
    }

    pub fn open(&mut self, page: PageId, resource: impl Into<String>, cx: &mut Context<Self>) {
        self.page = page;
        self.resource = resource.into();
        cx.notify();
    }

    pub fn set_scheme(&mut self, scheme: Scheme, cx: &mut Context<Self>) {
        self.scheme = scheme;
        self.save();
        cx.notify();
    }

    pub fn set_lang(&mut self, lang: Lang, cx: &mut Context<Self>) {
        self.lang = lang;
        lang.apply();
        self.save();
        cx.notify();
    }

    #[allow(dead_code)] // For the Processes page.
    pub fn set_hidden_columns(&mut self, columns: Vec<String>, cx: &mut Context<Self>) {
        self.hidden_columns = columns;
        self.save();
        cx.notify();
    }

    pub fn set_dismissed_quarantined(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.dismissed_quarantined = name;
        self.save();
        cx.notify();
    }

    fn save(&self) {
        if let Some(path) = &self.prefs {
            let prefs = Prefs {
                theme: self.scheme.name().into(),
                lang: self.lang.name().into(),
                hidden_columns: Some(self.hidden_columns.clone()),
                dismissed_quarantined: self.dismissed_quarantined.clone(),
            };
            // Losing a preference is not worth a message.
            let _ = prefs.save(path);
        }
    }

    /// The only way a page changes anything: one command to the core, off the UI thread.
    /// Refused unless the core is connected and speaks this protocol. `Ok` means the line was
    /// written; the outcome shows in a later snapshot (`Device.error`).
    #[allow(dead_code)] // Used by `widgets::HeldSlider`; no page has a control yet.
    pub fn send(
        &self,
        device: DeviceId,
        control: ControlId,
        value: ControlValue,
    ) -> impl Future<Output = Result<(), String>> + 'static + use<> {
        let queued = self.queue(device, control, value);
        async move {
            queued?
                .recv()
                .await
                .map_err(|_| t("The command was dropped.").to_string())?
        }
    }

    fn queue(
        &self,
        device: DeviceId,
        control: ControlId,
        value: ControlValue,
    ) -> Result<Reply, String> {
        if !self.online() {
            return Err(self.link.label());
        }
        let commands = self
            .commands
            .as_ref()
            .ok_or_else(|| t("No command pipe."))?;
        commands.queue(&Command {
            protocol: PROTOCOL,
            device,
            control,
            value,
        })
    }
}

struct AppStore(#[allow(dead_code)] Entity<Store>);

impl Global for AppStore {}

pub fn start(
    scheme: Scheme,
    lang: Lang,
    hidden_columns: Vec<String>,
    dismissed_quarantined: Option<String>,
    prefs: Option<PathBuf>,
    cx: &mut App,
) -> Entity<Store> {
    lang.apply();
    let (data_pipe, command_pipe) = sysvane_wire::ui_pipes();
    let store = cx.new(|_| Store {
        scheme,
        lang,
        hidden_columns,
        dismissed_quarantined,
        prefs,
        commands: Some(Commands::start(command_pipe)),
        ..Store::default()
    });
    cx.set_global(AppStore(store.clone()));
    let (tx, rx) = link::mailbox();
    std::thread::spawn(move || link::run(&data_pipe, tx));
    let weak = store.downgrade();
    cx.spawn(async move |cx| {
        while let Some(event) = rx.recv().await {
            let alive = weak.update(cx, |store, cx| {
                let before = store.link.clone();
                let fresh = matches!(event, Event::Snapshot(_));
                store.apply(event);
                // A missing core retries every second; only a change is worth a redraw.
                if fresh || store.link != before {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        }
    })
    .detach();
    store
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI exports its own `test` macro.
    use super::{Commands, ControlId, ControlValue, DeviceId, Event, Link, Store};

    fn snapshot() -> Event {
        Event::Snapshot(Box::new(sysvane_wire::sample()))
    }

    fn after(store: &mut Store, event: Event) -> Link {
        store.apply(event);
        store.link.clone()
    }

    #[test]
    fn link_state_follows_the_pipe() {
        let mut s = Store::default();
        assert_eq!(after(&mut s, Event::Absent(1)), Link::Missing);
        assert_eq!(after(&mut s, Event::Up), Link::Connecting);
        assert_eq!(after(&mut s, snapshot()), Link::Connected);
        assert_eq!(after(&mut s, Event::Down), Link::Lost);
        assert!(s.snap.is_some());
        assert_eq!(after(&mut s, Event::Up), Link::Connecting);
        assert_eq!(after(&mut s, snapshot()), Link::Connected);
        assert_eq!(after(&mut s, Event::Busy), Link::Busy);
        assert_eq!(after(&mut s, Event::Denied), Link::Denied);
    }

    #[test]
    fn a_mismatch_stays_while_the_core_restarts_and_goes_when_it_does_not() {
        let mut s = Store::default();
        s.apply(snapshot());
        assert_eq!(after(&mut s, Event::Mismatch(1)), Link::Mismatch(1));
        assert!(s.snap.is_none() && s.history.is_empty());
        for event in [Event::Down, Event::Absent(1), Event::Absent(2), Event::Up] {
            assert_eq!(after(&mut s, event), Link::Mismatch(1));
        }
        assert_eq!(after(&mut s, Event::Absent(3)), Link::Missing);
    }

    #[test]
    fn unreadable_data_is_not_hidden_by_the_close_that_follows() {
        let mut s = Store::default();
        s.apply(Event::Bad("é".repeat(500)));
        let bad = Link::Bad("é".repeat(120));
        assert_eq!(after(&mut s, Event::Down), bad);
        assert_eq!(after(&mut s, Event::Up), bad);
    }

    #[test]
    fn a_command_needs_a_connected_core() {
        let mut s = Store {
            commands: Some(Commands::start(r"\\.\pipe\sysvane-test-no-such-pipe")),
            ..Store::default()
        };
        let send = |s: &Store| s.queue(DeviceId::Rgb, ControlId::Enable, ControlValue::Bool(true));
        for link in [Link::Connecting, Link::Lost, Link::Mismatch(1)] {
            s.link = link.clone();
            assert_eq!(send(&s).err(), Some(link.label()));
        }
        s.link = Link::Connected;
        let reply = send(&s).unwrap().recv_blocking().unwrap();
        assert!(reply.unwrap_err().contains("did not reach the core"));
    }
}
