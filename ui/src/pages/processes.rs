//! Same content as `desktop/src/pages/Processes.tsx`, backed by `sysvane_ui_logic::table`
//! and a virtualized `uniform_list` keyed by row identity so 500+ rows stay smooth.

use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{Scroll, error_line, muted, said};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, WindowExt,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::rc::Rc;
use sysvane_ui_logic::format;
use sysvane_ui_logic::table::{self, Bar, COLUMNS, Col, Column, Row, Sort};
use sysvane_wire::Proc;

const SIDEBAR: f32 = 188.;
const ROW_HEIGHT: f32 = 28.;
const DETAIL_SIDE_MIN: f32 = 960.;
const DETAIL_WIDTH: f32 = 320.;
const NARROW_MID: f32 = 760.;
const NARROW_TIGHT: f32 = 620.;

const BY_CPU: Sort = Sort {
    col: Col::Cpu,
    desc: true,
};

/// Hidden until the user picks columns: the tree shows the parent, and virtual size is rarely needed.
const HIDDEN_FIRST: [Col; 2] = [Col::Ppid, Col::Virt];

const QUICK: [(Col, bool, &str); 4] = [
    (Col::Cpu, true, "Most CPU first"),
    (Col::Cpu, false, "Least CPU first"),
    (Col::Mem, true, "Most memory first"),
    (Col::Mem, false, "Least memory first"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    List,
    ByName,
    Tree,
}

const MODES: [(Mode, &str); 3] = [
    (Mode::List, "List"),
    (Mode::ByName, "By name"),
    (Mode::Tree, "Tree"),
];

fn col_width(id: Col) -> Option<f32> {
    match id {
        Col::Name => None, // flex-1
        Col::Cpu => Some(72.),
        Col::Mem => Some(88.),
        Col::Read => Some(84.),
        Col::Write => Some(84.),
        Col::Pid => Some(62.),
        Col::User => Some(112.),
        Col::Run => Some(84.),
        Col::Ppid => Some(62.),
        Col::Virt => Some(86.),
    }
}

/// Which columns stay visible for a given table width so narrow windows never clip text.
fn responsive_visible(id: Col, table_w: f32) -> bool {
    if table_w < NARROW_TIGHT {
        matches!(id, Col::Name | Col::Cpu | Col::Mem)
    } else if table_w < NARROW_MID {
        !matches!(id, Col::User | Col::Run | Col::Ppid | Col::Virt)
    } else {
        true
    }
}

fn order_sig(sort: Sort, query: &str, mode: Mode) -> String {
    format!(
        "{:?}:{}|{}|{}",
        sort.col,
        sort.desc,
        query,
        mode == Mode::ByName
    )
}

/// Formats a Unix epoch timestamp in UTC as `YYYY-MM-DD HH:MM:SS` without adding a chrono dep.
fn format_epoch(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let time = secs % 86_400;
    let h = time / 3600;
    let m = (time % 3600) / 60;
    let s = time % 60;
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02} UTC")
}

/// Pure helper that computes visible rows with stable ordering between manual sorts.
fn compute_rows(
    source: &[Proc],
    query: &str,
    by: Sort,
    mode: Mode,
    collapsed: &HashSet<u32>,
    prev_sig: &mut String,
    prev_keys: &mut Vec<String>,
) -> Vec<Row> {
    let group = mode == Mode::ByName;
    let sig = order_sig(by, query, mode);
    let previous = (*prev_sig == sig).then_some(prev_keys.as_slice());
    let found = table::search(source, query);
    let flat = table::arrange(table::rows(found.iter().copied(), group), by, previous);
    *prev_sig = sig;
    *prev_keys = flat.iter().map(|r| r.key.clone()).collect();
    if mode == Mode::Tree {
        table::tree(source, found, prev_keys, collapsed).unwrap_or(flat)
    } else {
        flat
    }
}

/// Target for context menu / End task confirmation, resolved from the row's key (never index).
#[derive(Clone)]
struct MenuTarget {
    name: String,
    pid: Option<u32>,
    exe: Option<String>,
    cmd: Option<String>,
}

struct Processes {
    store: Entity<Store>,
    filter: Entity<InputState>,
    sort: Sort,
    mode: Mode,
    collapsed: HashSet<u32>,
    selected_pid: Option<u32>,
    /// shortcut: hidden columns are kept in memory until `prefs.rs` gains save/load support.
    hidden: Vec<Col>,
    paused: bool,
    held_list: Option<Rc<Vec<Proc>>>,
    order_sig: String,
    order_keys: Vec<String>,
    cached_rows: Rc<Vec<Row>>,
    cached_source_len: usize,
    cached_max_mem: u64,
    cache_snap_ptr: usize,
    cache_dirty: bool,
    list_scroll: UniformListScrollHandle,
    detail_scroll: Scroll,
    list_focus: FocusHandle,
    action_error: Option<String>,
}

pub fn build(store: Entity<Store>, window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("Filter by name, PID, user or path"))
        });
        cx.subscribe(
            &filter,
            |this: &mut Processes, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.cache_dirty = true;
                    cx.notify();
                }
            },
        )
        .detach();
        follow(&store, PageId::Processes, cx, |this, visible, _| {
            if visible {
                this.cache_dirty = true;
            }
        });
        Processes {
            store,
            filter,
            sort: BY_CPU,
            mode: Mode::List,
            collapsed: HashSet::new(),
            selected_pid: None,
            hidden: HIDDEN_FIRST.to_vec(),
            paused: false,
            held_list: None,
            order_sig: String::new(),
            order_keys: Vec::new(),
            cached_rows: Rc::new(Vec::new()),
            cached_source_len: 0,
            cached_max_mem: 1,
            cache_snap_ptr: 0,
            cache_dirty: true,
            list_scroll: UniformListScrollHandle::new(),
            detail_scroll: Scroll::new(cx),
            list_focus: cx.focus_handle().tab_stop(true),
            action_error: None,
        }
    })
    .into()
}

impl Processes {
    fn active_sort(&self) -> Sort {
        if self.hidden.contains(&self.sort.col) {
            BY_CPU
        } else {
            self.sort
        }
    }

    fn refresh_cache(&mut self, cx: &App) {
        let (snap_ptr, live_ref) = {
            let st = self.store.read(cx);
            match &st.snap {
                Some(snap) => (Rc::as_ptr(snap) as usize, Some(snap.clone())),
                None => (0, None),
            }
        };
        let needs_update = self.cache_dirty || (!self.paused && snap_ptr != self.cache_snap_ptr);
        if !needs_update {
            return;
        }
        let Some(live) = live_ref else {
            return;
        };
        let held = self.paused.then(|| self.held_list.clone()).flatten();
        let source = held
            .as_deref()
            .map_or(live.processes.as_slice(), Vec::as_slice);
        let query = self.filter.read(cx).value().to_string();
        let by = self.active_sort();
        let rows = compute_rows(
            source,
            &query,
            by,
            self.mode,
            &self.collapsed,
            &mut self.order_sig,
            &mut self.order_keys,
        );
        self.cached_max_mem = rows.iter().map(|r| r.mem).max().unwrap_or(0).max(1);
        self.cached_source_len = source.len();
        self.cached_rows = Rc::new(rows);
        self.cache_snap_ptr = snap_ptr;
        self.cache_dirty = false;
    }

    fn toggle_column(&mut self, col: Col, cx: &mut Context<Self>) {
        if COLUMNS.iter().any(|c| c.id == col && c.locked) {
            return;
        }
        if let Some(pos) = self.hidden.iter().position(|&c| c == col) {
            self.hidden.remove(pos);
        } else {
            self.hidden.push(col);
        }
        self.cache_dirty = true;
        cx.notify();
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        if self.paused {
            self.paused = false;
            self.held_list = None;
        } else {
            let snap = self.store.read(cx).snap.clone();
            if let Some(snap) = snap {
                self.held_list = Some(Rc::new(snap.processes.clone()));
            }
            self.paused = true;
        }
        self.cache_dirty = true;
        cx.notify();
    }

    fn fold(&mut self, pid: u32, open: bool, cx: &mut Context<Self>) {
        if open {
            self.collapsed.remove(&pid);
        } else {
            self.collapsed.insert(pid);
        }
        self.cache_dirty = true;
        cx.notify();
    }

    fn force_resort(&mut self, cx: &mut Context<Self>) {
        self.order_sig.clear();
        self.cache_dirty = true;
        cx.notify();
    }

    fn set_filter(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |input, cx| {
            input.set_value(text, window, cx);
        });
        self.cache_dirty = true;
        cx.notify();
    }

    fn confirm_end_task(
        entity: Entity<Self>,
        name: String,
        pid: u32,
        online: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let title = tf("End {name}?", &[("name", &name)]);
        let desc = format!(
            "{} {}",
            tf(
                "PID {pid}. Unsaved work in this process may be lost.",
                &[("pid", &pid.to_string())],
            ),
            t("Ending processes requires a core command that is not yet in the wire protocol.")
        );
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            alert
                .confirm()
                .title(title.clone())
                .description(desc.clone())
                .show_cancel(true)
                .cancel_text(t("Cancel"))
                .ok_text(t("End task"))
                .ok_variant(if online {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Secondary
                })
                .on_ok(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        let still_online = this.store.read(cx).online();
                        this.action_error = Some(
                            if still_online {
                                t("Ending processes is not supported by the core protocol yet.")
                            } else {
                                t("Core disconnected. Reconnecting.")
                            }
                            .into(),
                        );
                        cx.notify();
                    });
                    true
                })
        });
    }

    fn toolbar(&self, by: Sort, shown_count: usize, cx: &mut Context<Self>) -> Div {
        let count_text = if self.mode == Mode::ByName {
            format!("{shown_count} {}", t("groups"))
        } else {
            format!("{shown_count} / {}", self.cached_source_len)
        };
        let quick_label = QUICK
            .iter()
            .find(|(col, desc, _)| *col == by.col && *desc == by.desc)
            .map(|(_, _, label)| t(label).to_string())
            .unwrap_or_else(|| {
                let col_label = COLUMNS
                    .iter()
                    .find(|c| c.id == by.col)
                    .map_or("", |c| t(c.label));
                tf("By {c}", &[("c", col_label)])
            });
        let entity = cx.entity().clone();
        let hidden = self.hidden.clone();
        let top =
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .id("processes-title")
                        .role(Role::Heading)
                        .aria_label(t("Processes"))
                        .text_2xl()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("Processes")),
                )
                .child(div().flex_1().min_w(px(190.)).max_w(px(460.)).child(
                    Input::new(&self.filter).small().cleanable(true).prefix(
                        Icon::new(IconName::Search).text_color(cx.theme().muted_foreground),
                    ),
                ));
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("proc-view-mode")
                    .role(Role::Group)
                    .aria_label(t("View"))
                    .flex()
                    .border_1()
                    .border_color(strong_border(cx))
                    .rounded(cx.theme().radius)
                    .overflow_hidden()
                    .children(MODES.map(|(m, label)| {
                        let active = self.mode == m;
                        Button::new(SharedString::from(format!("mode-{label}")))
                            .ghost()
                            .small()
                            .selected(active)
                            .label(t(label))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mode = m;
                                this.cache_dirty = true;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                Button::new("proc-sort-menu")
                    .outline()
                    .small()
                    .label(format!("{}: {quick_label}", t("Sort")))
                    .dropdown_menu(move |mut menu, _, _| {
                        for (col, desc, label) in QUICK {
                            let active = by.col == col && by.desc == desc;
                            let entity = entity.clone();
                            menu =
                                menu.item(PopupMenuItem::new(t(label)).checked(active).on_click(
                                    move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.sort = Sort { col, desc };
                                            this.cache_dirty = true;
                                            cx.notify();
                                        });
                                    },
                                ));
                        }
                        menu
                    }),
            )
            .child(
                Button::new("proc-sort-now")
                    .outline()
                    .small()
                    .label(t("Sort now"))
                    .accessibility_label(t(
                        "Rows keep their place between sorts. Press to sort by the current column.",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.force_resort(cx))),
            )
            .child({
                let entity = cx.entity().clone();
                Popover::new("proc-columns-popover")
                    .trigger(
                        Button::new("proc-columns-btn")
                            .outline()
                            .small()
                            .label(t("Columns"))
                            .accessibility_label(t("Column visibility")),
                    )
                    .content(move |_, _, cx| {
                        let entity = entity.clone();
                        let hidden = hidden.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_2()
                            .min_w(px(168.))
                            .children(COLUMNS.iter().filter(|c| !c.locked).map(|c| {
                                let col = c.id;
                                let checked = !hidden.contains(&col);
                                let entity = entity.clone();
                                Checkbox::new(SharedString::from(format!("col-toggle-{col:?}")))
                                    .checked(checked)
                                    .label(t(c.label))
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |this, cx| this.toggle_column(col, cx));
                                    })
                            }))
                            .text_color(cx.theme().foreground)
                    })
            })
            .child(div().flex_1())
            .child(
                said("proc-count", count_text.clone())
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(count_text),
            )
            .child(
                Button::new("proc-pause")
                    .outline()
                    .small()
                    .selected(self.paused)
                    .label(if self.paused { t("Resume") } else { t("Pause") })
                    .accessibility_label(t("Pause updates. Values stay as they are."))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(top)
            .child(controls)
            .children(self.action_error.clone().map(|e| error_line(e, cx)))
    }

    fn header_row(&self, shown: &[&Column], by: Sort, cx: &mut Context<Self>) -> Div {
        div()
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .h(px(32.))
            .px_2()
            .gap_2()
            .bg(cx.theme().sidebar)
            .border_b_1()
            .border_color(cx.theme().border)
            .children(shown.iter().map(|c| {
                let col = c.id;
                let text_col = c.text;
                let active = by.col == col;
                let arrow = if active {
                    if by.desc { " ↓" } else { " ↑" }
                } else {
                    ""
                };
                let label = t(c.label);
                let spoken = match (active, by.desc) {
                    (false, _) => t("Sort by {label}, not sorted"),
                    (true, true) => t("Sort by {label}, sorted descending"),
                    (true, false) => t("Sort by {label}, sorted ascending"),
                }
                .replace("{label}", label);
                let mut cell = div().flex().items_center().min_w_0();
                cell = match col_width(col) {
                    Some(w) => cell.flex_none().w(px(w)),
                    None => cell.flex_1().min_w(px(140.)),
                };
                if c.right {
                    cell = cell.justify_end();
                }
                cell.child(
                    Button::new(SharedString::from(format!("sort-{col:?}")))
                        .ghost()
                        .xsmall()
                        .label(format!("{label}{arrow}"))
                        .accessibility_label(spoken)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let desc = if this.sort.col == col {
                                !this.sort.desc
                            } else {
                                !text_col
                            };
                            this.sort = Sort { col, desc };
                            this.cache_dirty = true;
                            cx.notify();
                        })),
                )
            }))
    }

    fn detail_pane(
        &self,
        p: &Proc,
        source: &[Proc],
        online: bool,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let parent = p
            .ppid
            .and_then(|ppid| source.iter().find(|x| x.pid == ppid));
        let parent_text = match p.ppid {
            Some(ppid) => format!(
                "{} ({ppid})",
                parent.map_or_else(|| t("exited"), |x| x.name.as_str())
            ),
            None => t("none").into(),
        };
        let na = || t("n/a").to_string();
        let stats = [
            (t("User"), p.user.clone().unwrap_or_else(na)),
            (t("Parent"), parent_text),
            (t("Started"), p.start.map_or_else(na, format_epoch)),
            (
                t("Run time"),
                p.run_s.map_or_else(na, |s| format::dur(s as f64)),
            ),
            ("CPU", format!("{}%", format::to_fixed(p.cpu.into(), 1))),
            (t("Memory (working set)"), format::bytes(p.mem as f64)),
            (t("Virtual"), format::bytes(p.virt as f64)),
            (t("Disk read"), format::rate(p.read_bps as f64)),
            (t("Disk write"), format::rate(p.write_bps as f64)),
        ];
        let exe_text = p.exe.clone().unwrap_or_else(|| t("not readable").into());
        let cmd_text = if p.cmd.is_empty() {
            t("not readable").into()
        } else {
            p.cmd.clone()
        };
        let pid = p.pid;
        let name = p.name.clone();
        let exe_copy = p.exe.clone();
        let entity = cx.entity().clone();
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{}  ", p.name))
                            .child(muted(format!("PID {pid}"), cx)),
                    )
                    .child(
                        Button::new("proc-detail-close")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .accessibility_label(t("Close"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.selected_pid = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(if stacked { 3 } else { 2 })
                    .gap_x_4()
                    .gap_y_2()
                    .children(stats.into_iter().enumerate().map(|(i, (label, val))| {
                        said(format!("detail-{i}"), format!("{label}: {val}"))
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(muted(label, cx))
                            .child(div().text_xs().child(val))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(muted(t("Path"), cx))
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_xs()
                            .bg(cx.theme().muted)
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .child(exe_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(muted(t("Command line"), cx))
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_xs()
                            .bg(cx.theme().muted)
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded(cx.theme().radius)
                            .child(cmd_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("detail-copy-pid")
                            .outline()
                            .small()
                            .label(t("Copy PID"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(pid.to_string()));
                            }),
                    )
                    .when_some(exe_copy, |d, exe| {
                        d.child(
                            Button::new("detail-copy-path")
                                .outline()
                                .small()
                                .label(t("Copy path"))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(exe.clone()));
                                }),
                        )
                    })
                    .child(
                        Button::new("detail-end-task")
                            .danger()
                            .small()
                            .disabled(!online)
                            .label(t("End task…"))
                            .on_click(move |_, window, cx| {
                                Self::confirm_end_task(
                                    entity.clone(),
                                    name.clone(),
                                    pid,
                                    online,
                                    window,
                                    cx,
                                );
                            }),
                    ),
            );
        div()
            .id("proc-detail-panel")
            .role(Role::Group)
            .aria_label(t("Process details"))
            .flex_none()
            .map(|d| {
                if stacked {
                    d.w_full().h(px(220.))
                } else {
                    d.w(px(DETAIL_WIDTH)).h_full()
                }
            })
            .bg(cx.theme().sidebar)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .overflow_hidden()
            .child(self.detail_scroll.area(t("Process details"), body))
    }
}

impl Render for Processes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_cache(cx);
        let (online, snap) = {
            let st = self.store.read(cx);
            (st.online(), st.snap.clone())
        };
        let Some(snap) = snap else {
            return div().into_any_element();
        };
        let source_rc = if self.paused {
            self.held_list.clone()
        } else {
            None
        };
        let source: &[Proc] = source_rc
            .as_deref()
            .map_or(snap.processes.as_slice(), Vec::as_slice);
        let selected_proc = self
            .selected_pid
            .and_then(|pid| source.iter().find(|p| p.pid == pid))
            .cloned();

        let page_w = (f32::from(window.viewport_size().width) - SIDEBAR - 48.).max(320.);
        let stacked_detail = page_w < DETAIL_SIDE_MIN;
        let table_w = if selected_proc.is_some() && !stacked_detail {
            page_w - DETAIL_WIDTH - 16.
        } else {
            page_w
        };
        let shown: Vec<&Column> = COLUMNS
            .iter()
            .filter(|c| !self.hidden.contains(&c.id) && responsive_visible(c.id, table_w))
            .collect();
        let shown_ids: Vec<(Col, bool, Option<Bar>, Option<f32>)> = shown
            .iter()
            .map(|c| (c.id, c.right, c.bar, col_width(c.id)))
            .collect();
        let by = self.active_sort();
        let rows = self.cached_rows.clone();
        let row_count = rows.len();
        let max_mem = self.cached_max_mem;
        let mode = self.mode;
        let selected_pid = self.selected_pid;
        let collapsed = self.collapsed.clone();
        let entity = cx.entity().clone();
        let border_line = cx.theme().muted;
        let sel_bg = cx.theme().secondary_active;
        let bar_bg = cx.theme().primary.opacity(0.16);
        let muted_fg = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let hover_bg = cx.theme().sidebar;
        let source_cmds: Rc<std::collections::HashMap<u32, String>> =
            Rc::new(source.iter().map(|p| (p.pid, p.cmd.clone())).collect());

        let header = self.header_row(&shown, by, cx);
        let toolbar = self.toolbar(by, row_count, cx);
        let detail = selected_proc
            .as_ref()
            .map(|p| self.detail_pane(p, source, online, stacked_detail, cx));

        let rows_for_keys = rows.clone();
        let list = uniform_list("proc-rows", row_count, move |range, _, _| {
            range
                .map(|i| {
                    let r = &rows[i];
                    let row_id = SharedString::from(format!("proc-row-{}", r.key));
                    let is_sel = r.pid.is_some() && r.pid == selected_pid;
                    let row_pid = r.pid;
                    let kids = r.kids.unwrap_or(0);
                    let depth = r.depth.unwrap_or(0);
                    let is_open = row_pid.is_none_or(|pid| !collapsed.contains(&pid));
                    let target = MenuTarget {
                        name: r.name.clone(),
                        pid: r.pid,
                        exe: r.exe.clone(),
                        cmd: row_pid
                            .and_then(|pid| source_cmds.get(&pid).cloned())
                            .filter(|s| !s.is_empty()),
                    };
                    let menu_entity = entity.clone();
                    let click_entity = entity.clone();
                    let fold_entity = entity.clone();
                    let aria = match r.pid {
                        Some(pid) => format!(
                            "{}, CPU {}, {} {}, PID {pid}",
                            r.name,
                            table::cell(r, Col::Cpu),
                            t("Memory"),
                            table::cell(r, Col::Mem)
                        ),
                        None => format!(
                            "{}, CPU {}, {} {}",
                            table::cell(r, Col::Name),
                            table::cell(r, Col::Cpu),
                            t("Memory"),
                            table::cell(r, Col::Mem)
                        ),
                    };
                    let cells = shown_ids.iter().map(|&(col, right, bar, width)| {
                        let text = table::cell(r, col);
                        let is_zero = matches!(
                            (col, r.read, r.write),
                            (Col::Read, 0, _) | (Col::Write, _, 0)
                        );
                        let fill_pct = match bar {
                            Some(Bar::Pct) => r.cpu.clamp(0., 100.) as f32 / 100.,
                            Some(Bar::Rel) => (r.mem as f64 / max_mem as f64).clamp(0., 1.) as f32,
                            None => 0.,
                        };
                        let mut cell = div()
                            .relative()
                            .flex()
                            .items_center()
                            .h_full()
                            .min_w_0()
                            .text_xs();
                        cell = match width {
                            Some(w) => cell.flex_none().w(px(w)),
                            None => cell.flex_1().min_w(px(140.)),
                        };
                        if right {
                            cell = cell.justify_end().pr_1();
                        } else {
                            cell = cell.pl_1();
                        }
                        if col == Col::Name {
                            let indent = if mode == Mode::Tree {
                                (depth.min(8) as f32) * 14.
                            } else {
                                0.
                            };
                            let fold_entity = fold_entity.clone();
                            return cell
                                .pl(px(indent))
                                .gap_1()
                                .when(mode == Mode::Tree, |d| {
                                    if kids > 0 {
                                        if let Some(pid) = row_pid {
                                            d.child(
                                                Button::new(SharedString::from(format!(
                                                    "twist-{pid}"
                                                )))
                                                .ghost()
                                                .xsmall()
                                                .w(px(18.))
                                                .h(px(18.))
                                                .icon(if is_open {
                                                    IconName::ChevronDown
                                                } else {
                                                    IconName::ChevronRight
                                                })
                                                .accessibility_label(if is_open {
                                                    t("Collapse")
                                                } else {
                                                    t("Expand")
                                                })
                                                .on_click(move |_, _, cx| {
                                                    cx.stop_propagation();
                                                    fold_entity.update(cx, |this, cx| {
                                                        this.fold(pid, !is_open, cx);
                                                    });
                                                }),
                                            )
                                        } else {
                                            d
                                        }
                                    } else {
                                        d.child(div().flex_none().w(px(18.)))
                                    }
                                })
                                .child(div().min_w_0().truncate().child(text))
                                .when(mode == Mode::Tree && !is_open && kids > 0, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(muted_fg)
                                            .child(format!("+{kids}")),
                                    )
                                });
                        }
                        cell.when(fill_pct > 0.005, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(4.))
                                    .bottom(px(4.))
                                    .right_0()
                                    .w(relative(fill_pct))
                                    .rounded(px(2.))
                                    .bg(bar_bg),
                            )
                        })
                        .child(
                            div()
                                .relative()
                                .truncate()
                                .text_color(if is_zero { muted_fg } else { fg })
                                .child(text),
                        )
                    });
                    div()
                        .id(row_id)
                        .role(Role::Button)
                        .aria_label(aria)
                        .w_full()
                        .flex()
                        .items_center()
                        .h(px(ROW_HEIGHT))
                        .px_2()
                        .gap_2()
                        .border_b_1()
                        .border_color(border_line)
                        .when(is_sel, |d| d.bg(sel_bg))
                        .hover(move |s| s.bg(if is_sel { sel_bg } else { hover_bg }))
                        .on_click(move |_, window, cx| {
                            click_entity.update(cx, |this, cx| {
                                this.selected_pid = row_pid;
                                this.action_error = None;
                                this.list_focus.focus(window, cx);
                                cx.notify();
                            });
                        })
                        .context_menu(move |mut menu, _, _| {
                            let header = match target.pid {
                                Some(pid) => format!("{} (PID {pid})", target.name),
                                None => target.name.clone(),
                            };
                            let e_detail = menu_entity.clone();
                            let e_filter = menu_entity.clone();
                            let e_end = menu_entity.clone();
                            let name_copy = target.name.clone();
                            let name_filter = target.name.clone();
                            let name_end = target.name.clone();
                            let exe_copy = target.exe.clone();
                            let cmd_copy = target.cmd.clone();
                            let pid = target.pid;
                            menu = menu
                                .item(PopupMenuItem::label(header))
                                .separator()
                                .item(
                                    PopupMenuItem::new(t("View details"))
                                        .disabled(pid.is_none())
                                        .on_click(move |_, _, cx| {
                                            e_detail.update(cx, |this, cx| {
                                                this.selected_pid = pid;
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(PopupMenuItem::new(t("Filter by this name")).on_click(
                                    move |_, window, cx| {
                                        let name = name_filter.clone();
                                        e_filter.update(cx, |this, cx| {
                                            this.set_filter(name, window, cx);
                                        });
                                    },
                                ))
                                .separator()
                                .item(PopupMenuItem::new(t("Copy name")).on_click(
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            name_copy.clone(),
                                        ));
                                    },
                                ))
                                .item(
                                    PopupMenuItem::new(t("Copy PID"))
                                        .disabled(pid.is_none())
                                        .on_click(move |_, _, cx| {
                                            if let Some(pid) = pid {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    pid.to_string(),
                                                ));
                                            }
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(t("Copy path"))
                                        .disabled(exe_copy.is_none())
                                        .on_click(move |_, _, cx| {
                                            if let Some(exe) = &exe_copy {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    exe.clone(),
                                                ));
                                            }
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(t("Copy command line"))
                                        .disabled(cmd_copy.is_none())
                                        .on_click(move |_, _, cx| {
                                            if let Some(cmd) = &cmd_copy {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    cmd.clone(),
                                                ));
                                            }
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new(t("End task…"))
                                        .danger()
                                        .disabled(!online || pid.is_none())
                                        .on_click(move |_, window, cx| {
                                            if let Some(pid) = pid {
                                                Self::confirm_end_task(
                                                    e_end.clone(),
                                                    name_end.clone(),
                                                    pid,
                                                    online,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        }),
                                );
                            menu
                        })
                        .children(cells)
                })
                .collect()
        })
        .track_scroll(&self.list_scroll)
        .size_full();

        let table_box = div()
            .id("proc-table")
            .role(Role::Group)
            .aria_label(t("Process list"))
            .track_focus(&self.list_focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .overflow_hidden()
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if !this.list_focus.is_focused(window) {
                    return;
                }
                let key = event.keystroke.key.as_str();
                match key {
                    "escape" if this.selected_pid.is_some() => {
                        this.selected_pid = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "down" | "up" | "home" | "end" => {
                        let pids: Vec<(usize, u32)> = rows_for_keys
                            .iter()
                            .enumerate()
                            .filter_map(|(i, r)| r.pid.map(|pid| (i, pid)))
                            .collect();
                        if pids.is_empty() {
                            return;
                        }
                        let cur = this
                            .selected_pid
                            .and_then(|sel| pids.iter().position(|&(_, p)| p == sel));
                        let next_idx = match (key, cur) {
                            ("home", _) => 0,
                            ("end", _) => pids.len() - 1,
                            ("down", Some(i)) => (i + 1).min(pids.len() - 1),
                            ("down", None) => 0,
                            ("up", Some(i)) => i.saturating_sub(1),
                            ("up", None) => pids.len() - 1,
                            _ => return,
                        };
                        let (row_i, next_pid) = pids[next_idx];
                        this.selected_pid = Some(next_pid);
                        this.list_scroll
                            .scroll_to_item(row_i, ScrollStrategy::Center);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "left" | "right" if this.mode == Mode::Tree => {
                        if let Some(sel) = this.selected_pid
                            && rows_for_keys
                                .iter()
                                .any(|r| r.pid == Some(sel) && r.kids.unwrap_or(0) > 0)
                        {
                            this.fold(sel, key == "right", cx);
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .child(header)
            .child(div().flex_1().min_h_0().child(if row_count == 0 {
                div()
                    .p_6()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("No processes match the filter."))
                    .into_any_element()
            } else {
                list.into_any_element()
            }));

        let body = if stacked_detail {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap_3()
                .children(detail)
                .child(table_box)
        } else {
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap_4()
                .child(table_box)
                .children(detail)
        };

        let hint = if self.mode == Mode::ByName {
            Some(t("Turn off grouping to see one process's details."))
        } else {
            None
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .p_6()
            .gap_3()
            .min_w_0()
            .min_h_0()
            .child(toolbar)
            .child(body)
            .children(hint.map(|text| muted(text, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, compute_rows, format_epoch, responsive_visible};
    use std::collections::HashSet;
    use sysvane_ui_logic::table::{Col, Sort};

    #[test]
    fn formats_epoch_timestamps() {
        assert_eq!(format_epoch(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_epoch(1_700_000_000), "2023-11-14 22:13:20 UTC");
    }

    #[test]
    fn hides_secondary_columns_when_narrow() {
        assert!(responsive_visible(Col::Name, 500.));
        assert!(responsive_visible(Col::Cpu, 500.));
        assert!(responsive_visible(Col::Mem, 500.));
        assert!(!responsive_visible(Col::Pid, 500.));
        assert!(!responsive_visible(Col::Read, 500.));
        assert!(responsive_visible(Col::Pid, 680.));
        assert!(!responsive_visible(Col::User, 680.));
        assert!(responsive_visible(Col::User, 820.));
    }

    #[test]
    fn keeps_row_order_stable_until_sort_or_filter_changes() {
        let base = sysvane_wire::sample().processes[0].clone();
        let make = |pid: u32, name: &str, cpu: f32| sysvane_wire::Proc {
            pid,
            name: name.into(),
            cpu,
            ..base.clone()
        };
        let tick1 = [make(1, "a.exe", 50.), make(2, "b.exe", 10.)];
        let tick2 = [make(1, "a.exe", 5.), make(2, "b.exe", 90.)];
        let sort = Sort {
            col: Col::Cpu,
            desc: true,
        };
        let (mut sig, mut keys) = (String::new(), Vec::new());
        let first = compute_rows(
            &tick1,
            "",
            sort,
            Mode::List,
            &HashSet::new(),
            &mut sig,
            &mut keys,
        );
        assert_eq!(
            first.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            ["1", "2"]
        );
        // Same sort & filter: values update, positions stay stable.
        let second = compute_rows(
            &tick2,
            "",
            sort,
            Mode::List,
            &HashSet::new(),
            &mut sig,
            &mut keys,
        );
        assert_eq!(
            second.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            ["1", "2"]
        );
        assert_eq!(second[1].cpu, 90.);
        // Clearing sig forces a fresh sort: now PID 2 leads.
        sig.clear();
        let resorted = compute_rows(
            &tick2,
            "",
            sort,
            Mode::List,
            &HashSet::new(),
            &mut sig,
            &mut keys,
        );
        assert_eq!(
            resorted.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            ["2", "1"]
        );
    }

    #[test]
    fn handles_500_rows_with_unique_row_keys() {
        let base = sysvane_wire::sample().processes[0].clone();
        let list: Vec<sysvane_wire::Proc> = (0..500u32)
            .map(|i| sysvane_wire::Proc {
                pid: 1000 + i,
                name: format!("proc-{}.exe", i % 25),
                cpu: (i % 97) as f32 * 0.5,
                mem: u64::from(500 - i) << 20,
                ..base.clone()
            })
            .collect();
        let sort = Sort {
            col: Col::Cpu,
            desc: true,
        };
        let (mut sig, mut keys) = (String::new(), Vec::new());
        let rows = compute_rows(
            &list,
            "",
            sort,
            Mode::List,
            &HashSet::new(),
            &mut sig,
            &mut keys,
        );
        assert_eq!(rows.len(), 500);
        let unique: HashSet<&str> = rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(unique.len(), 500);
    }
}
