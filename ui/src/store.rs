//! What every page reads: the last snapshot, its history, the pipe state and the open page.

use crate::link::{self, Event};
use crate::logic::History;
use crate::pages::PageId;
use futures::StreamExt;
use gpui_kit::*;
use std::rc::Rc;
use sysvane_wire::{PROTOCOL, Snapshot};

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Link {
    #[default]
    Connecting,
    /// No core has answered since the window opened.
    Missing,
    Connected,
    /// The core was there and is gone; the last snapshot stays on screen.
    Lost,
    Mismatch(u32),
    Bad(String),
}

impl Link {
    pub fn label(&self) -> String {
        match self {
            Link::Connecting => "Connecting to the core".into(),
            Link::Missing => "The core is not running. Retrying.".into(),
            Link::Connected => "Core connected".into(),
            Link::Lost => "Core disconnected. Reconnecting.".into(),
            Link::Mismatch(v) => format!(
                "Version mismatch: the core speaks protocol {v}, this window {PROTOCOL}. Update SysVane."
            ),
            Link::Bad(e) => format!("Unreadable data from the core: {e}"),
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
}

impl Store {
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Up => {}
            Event::Down => {
                self.link = match self.link {
                    Link::Connecting | Link::Missing => Link::Missing,
                    // A core of another version that restarts in a loop keeps its message.
                    Link::Mismatch(v) => Link::Mismatch(v),
                    _ => Link::Lost,
                }
            }
            Event::Snapshot(s) => {
                self.history.record(&s);
                self.snap = Some(Rc::new(*s));
                self.link = Link::Connected;
            }
            Event::Mismatch(v) => {
                self.snap = None;
                self.link = Link::Mismatch(v);
            }
            Event::Bad(e) => self.link = Link::Bad(e),
        }
    }

    pub fn open(&mut self, page: PageId, resource: impl Into<String>, cx: &mut Context<Self>) {
        self.page = page;
        self.resource = resource.into();
        cx.notify();
    }
}

pub fn start(cx: &mut App) -> Entity<Store> {
    let store = cx.new(|_| Store::default());
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    std::thread::spawn(move || link::run(tx));
    let weak = store.downgrade();
    cx.spawn(async move |cx| {
        while let Some(event) = rx.next().await {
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
    use super::{Event, Link, Store};

    #[test]
    fn link_state_follows_the_pipe() {
        let mut s = Store::default();
        s.apply(Event::Down);
        assert_eq!(s.link, Link::Missing);
        s.apply(Event::Up);
        s.apply(Event::Snapshot(Box::new(sysvane_wire::sample())));
        assert_eq!(s.link, Link::Connected);
        s.apply(Event::Down);
        assert_eq!(s.link, Link::Lost);
        assert!(s.snap.is_some());
        s.apply(Event::Snapshot(Box::new(sysvane_wire::sample())));
        assert_eq!(s.link, Link::Connected);
        s.apply(Event::Mismatch(1));
        s.apply(Event::Down);
        assert_eq!(s.link, Link::Mismatch(1));
        assert!(s.snap.is_none());
    }
}
