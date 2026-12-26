//! Same content as `desktop/src/pages/Processes.tsx`, backed by `sysvane_ui_logic::table`
//! and a virtualized `uniform_list` keyed by row identity so 500+ rows stay smooth.

use super::{PageId, follow};
use crate::i18n::{t, tf};
use crate::store::Store;
use crate::theme::strong_border;
use crate::widgets::{Scroll, muted, said};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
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

/// Process identity that resists Windows PID reuse.
#[derive(Clone, PartialEq, Eq, Debug)]
struct ProcKey {
    pid: u32,
    start: Option<u64>,
    name: String,
}

impl ProcKey {
    fn of(p: &Proc) -> Self {
        Self {
            pid: p.pid,
            start: p.start,
            name: p.name.clone(),
        }
    }

    fn matches(&self, p: &Proc) -> bool {
        p.pid == self.pid && p.start == self.start && (self.start.is_some() || p.name == self.name)
    }
}

fn resolve_proc<'a>(source: &'a [Proc], key: &ProcKey) -> Option<&'a Proc> {
    source.iter().find(|p| key.matches(p))
}

fn prune_collapsed(
    source: &[Proc],
    collapsed_meta: &mut HashMap<u32, ProcKey>,
    collapsed: &mut Rc<HashSet<u32>>,
) {
    let by_pid: HashMap<u32, &Proc> = source.iter().map(|p| (p.pid, p)).collect();
    let dead: Vec<u32> = collapsed_meta
        .iter()
        .filter_map(|(&pid, key)| {
            let alive = by_pid.get(&pid).is_some_and(|p| key.matches(p));
            (!alive).then_some(pid)
        })
        .collect();
    if !dead.is_empty() {
        let set = Rc::make_mut(collapsed);
        for pid in dead {
            collapsed_meta.remove(&pid);
            set.remove(&pid);
        }
    }
}

fn effective_sort(sort: Sort, visible_cols: &[Col]) -> Sort {
    if visible_cols.contains(&sort.col) {
        sort
    } else {
        BY_CPU
    }
}

fn col_name(col: Col) -> &'static str {
    match col {
        Col::Name => "name",
        Col::Pid => "pid",
        Col::Ppid => "ppid",
        Col::User => "user",
        Col::Cpu => "cpu",
        Col::Mem => "mem",
        Col::Virt => "virt",
        Col::Read => "read",
        Col::Write => "write",
        Col::Run => "run",
    }
}

fn parse_col(name: &str) -> Option<Col> {
    match name {
        "name" => Some(Col::Name),
        "pid" => Some(Col::Pid),
        "ppid" => Some(Col::Ppid),
        "user" => Some(Col::User),
        "cpu" => Some(Col::Cpu),
        "mem" => Some(Col::Mem),
        "virt" => Some(Col::Virt),
        "read" => Some(Col::Read),
        "write" => Some(Col::Write),
        "run" => Some(Col::Run),
        _ => None,
    }
}

/// Converts saved column names into `Col` values, skipping unknown and locked columns.
fn hidden_from_names(names: &[String]) -> Vec<Col> {
    let mut out = Vec::new();
    for name in names {
        if let Some(col) = parse_col(name)
            && !COLUMNS.iter().any(|c| c.id == col && c.locked)
            && !out.contains(&col)
        {
            out.push(col);
        }
    }
    out
}

fn hidden_to_names(cols: &[Col]) -> Vec<String> {
    cols.iter().map(|&c| col_name(c).to_string()).collect()
}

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

/// Formats a Unix epoch timestamp in the local Windows time zone (no UTC suffix).
fn format_epoch(secs: u64) -> String {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    // Seconds between 1601-01-01 (FILETIME epoch) and 1970-01-01 (Unix epoch).
    const EPOCH_DIFF_SECS: u64 = 11_644_473_600;
    let ticks = secs
        .saturating_add(EPOCH_DIFF_SECS)
        .saturating_mul(10_000_000);
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: valid initialized pointers for stack structs.
    let ok = unsafe {
        FileTimeToSystemTime(&ft, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    if !ok {
        return t("n/a").into();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
    )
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

/// How a context menu open request was triggered.
#[derive(Clone, Debug, PartialEq)]
enum MenuOrigin<T> {
    /// Keyboard (`Shift+F10`): no mouse-down preceded the open.
    None,
    /// Right-click landed on a specific row.
    Row(T),
    /// Right-click landed on empty table space below rows.
    Missed,
}

/// Pure decision for what target the context menu should show.
fn decide_menu_target<T>(origin: MenuOrigin<T>, selected: Option<T>) -> Option<T> {
    match origin {
        MenuOrigin::Row(target) => Some(target),
        MenuOrigin::Missed => None,
        MenuOrigin::None => selected,
    }
}

/// Formats the `Parent` field of the detail panel without allocating a `HashMap`.
fn parent_label(p: &Proc, source: &[Proc]) -> String {
    match p.ppid {
        Some(ppid) => format!(
            "{} ({ppid})",
            table::parent_of_in(p, source).map_or_else(|| t("exited"), |x| x.name.as_str())
        ),
        None => t("none").into(),
    }
}

/// Snapshot of the row targeted by the table-level context menu at open time.
#[derive(Clone)]
struct MenuTarget {
    name: String,
    pid: Option<u32>,
    proc_key: Option<ProcKey>,
    exe: Option<String>,
    cmd: Option<String>,
}

struct Processes {
    store: Entity<Store>,
    filter: Entity<InputState>,
    sort: Sort,
    mode: Mode,
    collapsed: Rc<HashSet<u32>>,
    collapsed_meta: HashMap<u32, ProcKey>,
    selected: Option<ProcKey>,
    selected_row_key: Option<String>,
    pending_menu: MenuOrigin<MenuTarget>,
    columns_open: bool,
    sort_open: bool,
    paused: bool,
    held_list: Option<Rc<Vec<Proc>>>,
    order_sig: String,
    order_keys: Vec<String>,
    cached_rows: Rc<Vec<Row>>,
    cached_source_len: usize,
    cached_max_mem: u64,
    cached_hidden: Vec<Col>,
    cached_hidden_names: Vec<String>,
    cache_snap_ptr: usize,
    cache_table_w: f32,
    cache_dirty: bool,
    list_scroll: UniformListScrollHandle,
    detail_scroll: Scroll,
    list_focus: FocusHandle,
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
        let initial_names = store.read(cx).hidden_columns.clone();
        let initial_hidden = hidden_from_names(&initial_names);
        Processes {
            store,
            filter,
            sort: BY_CPU,
            mode: Mode::List,
            collapsed: Rc::new(HashSet::new()),
            collapsed_meta: HashMap::new(),
            selected: None,
            selected_row_key: None,
            pending_menu: MenuOrigin::None,
            columns_open: false,
            sort_open: false,
            paused: false,
            held_list: None,
            order_sig: String::new(),
            order_keys: Vec::new(),
            cached_rows: Rc::new(Vec::new()),
            cached_source_len: 0,
            cached_max_mem: 1,
            cached_hidden: initial_hidden,
            cached_hidden_names: initial_names,
            cache_snap_ptr: 0,
            cache_table_w: 1000.,
            cache_dirty: true,
            list_scroll: UniformListScrollHandle::new(),
            detail_scroll: Scroll::new(cx),
            list_focus: cx.focus_handle().tab_stop(true),
        }
    })
    .into()
}

impl Processes {
    fn visible_cols(&self, table_w: f32) -> Vec<Col> {
        COLUMNS
            .iter()
            .filter(|c| !self.cached_hidden.contains(&c.id) && responsive_visible(c.id, table_w))
            .map(|c| c.id)
            .collect()
    }

    fn current_source<'a>(&'a self, live: Option<&'a [Proc]>) -> &'a [Proc] {
        if self.paused {
            self.held_list
                .as_deref()
                .map_or_else(|| live.unwrap_or(&[]), Vec::as_slice)
        } else {
            live.unwrap_or(&[])
        }
    }

    fn refresh_cache(&mut self, table_w: f32, cx: &App) {
        let (snap_ptr, live_ref, hidden_changed) = {
            let st = self.store.read(cx);
            let ptr = st.snap.as_ref().map_or(0, |s| Rc::as_ptr(s) as usize);
            let changed = st.hidden_columns != self.cached_hidden_names;
            (ptr, st.snap.clone(), changed)
        };
        if hidden_changed {
            let names = self.store.read(cx).hidden_columns.clone();
            self.cached_hidden = hidden_from_names(&names);
            self.cached_hidden_names = names;
        }
        let width_changed = (table_w - self.cache_table_w).abs() > 1.;
        let needs_update = self.cache_dirty
            || hidden_changed
            || width_changed
            || (!self.paused && snap_ptr != self.cache_snap_ptr);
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

        // Clear dead/reused selection and keep `selected_row_key` synced when switching back from ByName.
        if let Some(sel) = &self.selected {
            if resolve_proc(source, sel).is_none() {
                self.selected = None;
                if self.mode != Mode::ByName {
                    self.selected_row_key = None;
                }
            } else if self.mode != Mode::ByName {
                self.selected_row_key = Some(sel.pid.to_string());
            }
        }
        prune_collapsed(source, &mut self.collapsed_meta, &mut self.collapsed);

        let query = self.filter.read(cx).value().to_string();
        let vis = self.visible_cols(table_w);
        let by = effective_sort(self.sort, &vis);
        let rows = compute_rows(
            source,
            &query,
            by,
            self.mode,
            &self.collapsed,
            &mut self.order_sig,
            &mut self.order_keys,
        );
        if self.mode == Mode::ByName
            && let Some(key) = &self.selected_row_key
            && !rows.iter().any(|r| &r.key == key)
        {
            self.selected_row_key = None;
        }
        self.cached_max_mem = rows.iter().map(|r| r.mem).max().unwrap_or(0).max(1);
        self.cached_source_len = source.len();
        self.cached_rows = Rc::new(rows);
        self.cache_snap_ptr = snap_ptr;
        self.cache_table_w = table_w;
        self.cache_dirty = false;
    }

    fn toggle_column(&mut self, col: Col, cx: &mut Context<Self>) {
        if COLUMNS.iter().any(|c| c.id == col && c.locked) {
            return;
        }
        let mut hidden = self.cached_hidden.clone();
        if let Some(pos) = hidden.iter().position(|&c| c == col) {
            hidden.remove(pos);
        } else {
            hidden.push(col);
        }
        let names = hidden_to_names(&hidden);
        self.cached_hidden = hidden;
        self.cached_hidden_names = names.clone();
        self.store
            .update(cx, |s, cx| s.set_hidden_columns(names, cx));
        self.cache_dirty = true;
        cx.notify();
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        if self.paused {
            self.paused = false;
            self.held_list = None;
        } else if let Some(snap) = self.store.read(cx).snap.clone() {
            self.held_list = Some(Rc::new(snap.processes.clone()));
            self.paused = true;
        }
        self.cache_dirty = true;
        cx.notify();
    }

    fn fold(&mut self, pid: u32, open: bool, cx: &mut Context<Self>) {
        if open {
            self.collapsed_meta.remove(&pid);
            Rc::make_mut(&mut self.collapsed).remove(&pid);
        } else {
            let live = self.store.read(cx).snap.clone();
            let source = self.current_source(live.as_ref().map(|s| s.processes.as_slice()));
            if let Some(p) = source.iter().find(|p| p.pid == pid) {
                self.collapsed_meta.insert(pid, ProcKey::of(p));
                Rc::make_mut(&mut self.collapsed).insert(pid);
            }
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

    fn menu_target_for_row(&self, row: &Row, cx: &App) -> MenuTarget {
        let live = self.store.read(cx).snap.clone();
        let source = self.current_source(live.as_ref().map(|s| s.processes.as_slice()));
        let proc_ref = row.pid.and_then(|pid| source.iter().find(|p| p.pid == pid));
        let proc_key = proc_ref.map(ProcKey::of);
        let cmd = proc_ref.and_then(|p| (!p.cmd.is_empty()).then(|| p.cmd.clone()));
        MenuTarget {
            name: row.name.clone(),
            pid: row.pid,
            proc_key,
            exe: if row.pid.is_some() {
                row.exe.clone()
            } else {
                None
            },
            cmd,
        }
    }

    fn take_menu_target(&mut self, cx: &App) -> Option<MenuTarget> {
        let origin = std::mem::replace(&mut self.pending_menu, MenuOrigin::None);
        let selected = if matches!(origin, MenuOrigin::None) {
            self.selected_row_key
                .as_deref()
                .and_then(|k| self.cached_rows.iter().find(|r| r.key == k))
                .map(|row| self.menu_target_for_row(row, cx))
        } else {
            None
        };
        decide_menu_target(origin, selected)
    }

    fn toolbar(&self, by: Sort, table_w: f32, shown_count: usize, cx: &mut Context<Self>) -> Div {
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
        let entity_sort = cx.entity().clone();
        let entity_sort_open = cx.entity().clone();
        let entity_cols = cx.entity().clone();
        let entity_cols_open = cx.entity().clone();
        let hidden = self.cached_hidden.clone();
        let top = div()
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
            .child(
                div().flex_1().min_w(px(190.)).max_w(px(460.)).child(
                    Input::new(&self.filter)
                        .aria_label(t("Filter processes"))
                        .small()
                        .cleanable(true)
                        .prefix(
                            Icon::new(IconName::Search).text_color(cx.theme().muted_foreground),
                        ),
                ),
            );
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
                        let text = t(label);
                        Button::new(SharedString::from(format!("mode-{label}")))
                            .ghost()
                            .small()
                            .selected(active)
                            .label(text)
                            .accessibility_label(if active {
                                tf("{label}, selected", &[("label", text)])
                            } else {
                                text.into()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mode = m;
                                this.cache_dirty = true;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                Popover::new("proc-sort-popover")
                    .open(self.sort_open)
                    .on_open_change(move |open, _, cx| {
                        let open = *open;
                        entity_sort_open.update(cx, |this, cx| {
                            this.sort_open = open;
                            cx.notify();
                        });
                    })
                    .trigger(
                        Button::new("proc-sort-menu")
                            .outline()
                            .small()
                            .label(format!("{}: {quick_label}", t("Sort")))
                            .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                                // Mouse/UIA Invoke goes through Popover::on_mouse_down; keyboard hits here.
                                if matches!(ev, ClickEvent::Keyboard(_)) {
                                    this.sort_open = !this.sort_open;
                                    cx.notify();
                                }
                            })),
                    )
                    .content(move |_, _, cx| {
                        let entity = entity_sort.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_1()
                            .min_w(px(180.))
                            .text_color(cx.theme().foreground)
                            .children(QUICK.map(|(col, desc, label)| {
                                let active = by.col == col && by.desc == desc;
                                let text = t(label);
                                let entity = entity.clone();
                                Button::new(SharedString::from(format!("quick-{col:?}-{desc}")))
                                    .ghost()
                                    .small()
                                    .w_full()
                                    .selected(active)
                                    .label(text)
                                    .accessibility_label(if active {
                                        tf("{label}, selected", &[("label", text)])
                                    } else {
                                        text.into()
                                    })
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.sort = Sort { col, desc };
                                            this.sort_open = false;
                                            this.cache_dirty = true;
                                            cx.notify();
                                        });
                                    })
                            }))
                    }),
            )
            .child(
                Button::new("proc-sort-now")
                    .outline()
                    .small()
                    .label(t("Sort now"))
                    .tooltip(t(
                        "Rows keep their place between sorts. Press to sort by the current column.",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.force_resort(cx))),
            )
            .child(
                Popover::new("proc-columns-popover")
                    .open(self.columns_open)
                    .on_open_change(move |open, _, cx| {
                        let open = *open;
                        entity_cols_open.update(cx, |this, cx| {
                            this.columns_open = open;
                            cx.notify();
                        });
                    })
                    .trigger(
                        Button::new("proc-columns-btn")
                            .outline()
                            .small()
                            .label(t("Columns"))
                            .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                                if matches!(ev, ClickEvent::Keyboard(_)) {
                                    this.columns_open = !this.columns_open;
                                    cx.notify();
                                }
                            })),
                    )
                    .content(move |_, _, cx| {
                        let entity = entity_cols.clone();
                        let hidden = hidden.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_2()
                            .min_w(px(196.))
                            .children(COLUMNS.iter().filter(|c| !c.locked).map(|c| {
                                let col = c.id;
                                let checked = !hidden.contains(&col);
                                let too_narrow = !responsive_visible(col, table_w);
                                let label = if too_narrow {
                                    tf("{label} (window too narrow)", &[("label", t(c.label))])
                                } else {
                                    t(c.label).to_string()
                                };
                                let entity = entity.clone();
                                Checkbox::new(SharedString::from(format!("col-toggle-{col:?}")))
                                    .checked(checked)
                                    .label(label)
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |this, cx| this.toggle_column(col, cx));
                                    })
                            }))
                            .text_color(cx.theme().foreground)
                    }),
            )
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
                    .tooltip(t("Pause updates. Values stay as they are."))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
            );
        div().flex().flex_col().gap_2().child(top).child(controls)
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
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let parent_text = parent_label(p, source);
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
        let exe_copy = p.exe.clone();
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
                                this.selected = None;
                                this.selected_row_key = None;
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
                    }),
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
        // Prune dead/reused selection against the active snapshot before sizing the table.
        if let Some(sel) = &self.selected {
            let live = self.store.read(cx).snap.clone();
            let held = self.paused.then(|| self.held_list.clone()).flatten();
            let source = held.as_deref().map_or_else(
                || live.as_ref().map_or(&[][..], |s| &s.processes),
                Vec::as_slice,
            );
            if resolve_proc(source, sel).is_none() {
                self.selected = None;
                if self.mode != Mode::ByName {
                    self.selected_row_key = None;
                }
            }
        }
        let page_w = (f32::from(window.viewport_size().width) - SIDEBAR - 48.).max(320.);
        let stacked_detail = page_w < DETAIL_SIDE_MIN;
        let has_detail = self.mode != Mode::ByName && self.selected.is_some();
        let table_w = if has_detail && !stacked_detail {
            page_w - DETAIL_WIDTH - 16.
        } else {
            page_w
        };
        self.refresh_cache(table_w, cx);

        let vis = self.visible_cols(table_w);
        let by = effective_sort(self.sort, &vis);
        let shown: Vec<&Column> = COLUMNS.iter().filter(|c| vis.contains(&c.id)).collect();
        let shown_ids: Vec<(Col, bool, Option<Bar>, Option<f32>)> = shown
            .iter()
            .map(|c| (c.id, c.right, c.bar, col_width(c.id)))
            .collect();

        let rows = self.cached_rows.clone();
        let row_count = rows.len();
        let max_mem = self.cached_max_mem;
        let mode = self.mode;
        let selected_row_key = self.selected_row_key.clone();
        let collapsed = self.collapsed.clone();
        let entity = cx.entity().clone();
        let menu_entity = cx.entity().clone();
        let border_line = cx.theme().muted;
        let sel_bg = cx.theme().secondary_active;
        let bar_bg = cx.theme().primary.opacity(0.16);
        let muted_fg = cx.theme().muted_foreground;
        let fg = cx.theme().foreground;
        let hover_bg = cx.theme().sidebar;

        let header = self.header_row(&shown, by, cx);
        let toolbar = self.toolbar(by, table_w, row_count, cx);

        let detail = if self.mode != Mode::ByName {
            let live = self.store.read(cx).snap.clone();
            let held = self.paused.then(|| self.held_list.clone()).flatten();
            let source = held.as_deref().map_or_else(
                || live.as_ref().map_or(&[][..], |s| &s.processes),
                Vec::as_slice,
            );
            self.selected
                .as_ref()
                .and_then(|sel| resolve_proc(source, sel))
                .map(|p| self.detail_pane(p, source, stacked_detail, cx))
        } else {
            None
        };

        let rows_for_keys = rows.clone();
        let list = uniform_list("proc-rows", row_count, move |range, _, _| {
            range
                .map(|i| {
                    let r = &rows[i];
                    let row_id = SharedString::from(format!("proc-row-{}", r.key));
                    let is_sel = selected_row_key.as_deref() == Some(r.key.as_str());
                    let row_pid = r.pid;
                    let row_key_click = r.key.clone();
                    let row_key_rclick = r.key.clone();
                    let kids = r.kids.unwrap_or(0);
                    let depth = r.depth.unwrap_or(0);
                    let is_open = row_pid.is_none_or(|pid| !collapsed.contains(&pid));
                    let click_entity = entity.clone();
                    let rclick_entity = entity.clone();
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
                        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                            // Do not stop propagation or move selection: the list-area ContextMenu opens here.
                            rclick_entity.update(cx, |this, cx| {
                                if let Some(row) = this
                                    .cached_rows
                                    .iter()
                                    .find(|r| r.key == row_key_rclick)
                                    .cloned()
                                {
                                    this.pending_menu =
                                        MenuOrigin::Row(this.menu_target_for_row(&row, cx));
                                }
                            });
                        })
                        .on_click(move |_, window, cx| {
                            click_entity.update(cx, |this, cx| {
                                this.selected_row_key = Some(row_key_click.clone());
                                if let Some(pid) = row_pid {
                                    let live = this.store.read(cx).snap.clone();
                                    let source = this.current_source(
                                        live.as_ref().map(|s| s.processes.as_slice()),
                                    );
                                    this.selected =
                                        source.iter().find(|p| p.pid == pid).map(ProcKey::of);
                                } else {
                                    this.selected = None;
                                }
                                this.list_focus.focus(window, cx);
                                cx.notify();
                            });
                        })
                        .children(cells)
                })
                .collect()
        })
        .track_scroll(&self.list_scroll)
        .size_full();

        let table_aria = self
            .selected_row_key
            .as_deref()
            .and_then(|k| self.cached_rows.iter().find(|r| r.key == k))
            .map(|r| match r.pid {
                Some(pid) => format!("{}: {} (PID {pid})", t("Process list"), r.name),
                None => format!("{}: {}", t("Process list"), table::cell(r, Col::Name)),
            })
            .unwrap_or_else(|| t("Process list").into());

        let list_miss_entity = cx.entity().clone();
        let list_area = div()
            .id("proc-list-body")
            .track_focus(&self.list_focus)
            .flex_1()
            .min_h_0()
            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                // Bubbles after row right-click; if no row claimed it, suppress menu fallback.
                list_miss_entity.update(cx, |this, _| {
                    if matches!(this.pending_menu, MenuOrigin::None) {
                        this.pending_menu = MenuOrigin::Missed;
                    }
                });
            })
            .context_menu(move |mut menu, _, cx| {
                let target = menu_entity.update(cx, |this, cx| this.take_menu_target(cx));
                let Some(target) = target else {
                    return menu;
                };
                let header = match target.pid {
                    Some(pid) => format!("{} (PID {pid})", target.name),
                    None => target.name.clone(),
                };
                let e_detail = menu_entity.clone();
                let e_filter = menu_entity.clone();
                let name_copy = target.name.clone();
                let name_filter = target.name.clone();
                let exe_copy = target.exe.clone();
                let cmd_copy = target.cmd.clone();
                let proc_key = target.proc_key.clone();
                let pid = target.pid;
                menu = menu
                    .item(PopupMenuItem::label(header))
                    .separator()
                    .item(
                        PopupMenuItem::new(t("View details"))
                            .disabled(proc_key.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(key) = &proc_key {
                                    e_detail.update(cx, |this, cx| {
                                        let live = this.store.read(cx).snap.clone();
                                        let source = this.current_source(
                                            live.as_ref().map(|s| s.processes.as_slice()),
                                        );
                                        if resolve_proc(source, key).is_some() {
                                            this.selected = Some(key.clone());
                                            this.selected_row_key = Some(key.pid.to_string());
                                        }
                                        cx.notify();
                                    });
                                }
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
                    .item(
                        PopupMenuItem::new(t("Copy name")).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(name_copy.clone()));
                        }),
                    )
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
                            .disabled(pid.is_none() || exe_copy.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(exe) = &exe_copy {
                                    cx.write_to_clipboard(ClipboardItem::new_string(exe.clone()));
                                }
                            }),
                    )
                    .item(
                        PopupMenuItem::new(t("Copy command line"))
                            .disabled(cmd_copy.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(cmd) = &cmd_copy {
                                    cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                                }
                            }),
                    );
                menu
            })
            .child(if row_count == 0 {
                div()
                    .p_6()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("No processes match the filter."))
                    .into_any_element()
            } else {
                list.into_any_element()
            });

        let table_box = div()
            .id("proc-table")
            .role(Role::Group)
            .aria_label(table_aria)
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
                    "escape" if this.selected.is_some() || this.selected_row_key.is_some() => {
                        this.selected = None;
                        this.selected_row_key = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "down" | "up" | "home" | "end" => {
                        if rows_for_keys.is_empty() {
                            return;
                        }
                        let cur = this
                            .selected_row_key
                            .as_deref()
                            .and_then(|sel| rows_for_keys.iter().position(|r| r.key == sel));
                        let next_idx = match (key, cur) {
                            ("home", _) => 0,
                            ("end", _) => rows_for_keys.len() - 1,
                            ("down", Some(i)) => (i + 1).min(rows_for_keys.len() - 1),
                            ("down", None) => 0,
                            ("up", Some(i)) => i.saturating_sub(1),
                            ("up", None) => rows_for_keys.len() - 1,
                            _ => return,
                        };
                        let row = &rows_for_keys[next_idx];
                        this.selected_row_key = Some(row.key.clone());
                        if let Some(pid) = row.pid {
                            let live = this.store.read(cx).snap.clone();
                            let source =
                                this.current_source(live.as_ref().map(|s| s.processes.as_slice()));
                            this.selected = source.iter().find(|p| p.pid == pid).map(ProcKey::of);
                        } else {
                            this.selected = None;
                        }
                        this.list_scroll
                            .scroll_to_item(next_idx, ScrollStrategy::Center);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "left" | "right" if this.mode == Mode::Tree => {
                        if let Some(sel) = &this.selected
                            && rows_for_keys
                                .iter()
                                .any(|r| r.pid == Some(sel.pid) && r.kids.unwrap_or(0) > 0)
                        {
                            this.fold(sel.pid, key == "right", cx);
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .child(header)
            .child(list_area);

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

        let hint = (self.mode == Mode::ByName)
            .then(|| t("Turn off grouping to see one process's details."));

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
    use super::{
        MenuOrigin, Mode, ProcKey, compute_rows, decide_menu_target, effective_sort, format_epoch,
        hidden_from_names, hidden_to_names, parent_label, prune_collapsed, resolve_proc,
        responsive_visible,
    };
    use std::collections::{HashMap, HashSet};
    use std::rc::Rc;
    use sysvane_ui_logic::table::{Col, Sort};

    fn make_proc(pid: u32, start: Option<u64>, name: &str) -> sysvane_wire::Proc {
        let mut p = sysvane_wire::sample().processes[0].clone();
        p.pid = pid;
        p.start = start;
        p.name = name.into();
        p
    }

    #[test]
    fn round_trips_hidden_columns_and_skips_locked_or_unknown() {
        let raw = [
            "name".to_string(),
            "ppid".to_string(),
            "virt".to_string(),
            "ppid".to_string(),
            "bogus".to_string(),
        ];
        let cols = hidden_from_names(&raw);
        assert_eq!(cols, [Col::Ppid, Col::Virt]);
        assert_eq!(hidden_to_names(&cols), ["ppid", "virt"]);
    }

    #[test]
    fn formats_local_time_without_utc_suffix() {
        let text = format_epoch(1_700_000_000);
        let bytes = text.as_bytes();
        assert!(!text.contains("UTC"), "got {text}");
        assert_eq!(bytes.len(), 19, "got {text}");
        assert!(text.starts_with("2023-"), "got {text}");
        assert_eq!(
            (bytes[4], bytes[7], bytes[10], bytes[13], bytes[16]),
            (b'-', b'-', b' ', b':', b':')
        );
        assert_eq!(format_epoch(u64::MAX), "n/a");
    }

    #[test]
    fn decide_menu_target_distinguishes_row_miss_and_keyboard() {
        assert_eq!(
            decide_menu_target(MenuOrigin::Row("B"), Some("A")),
            Some("B")
        );
        assert_eq!(decide_menu_target(MenuOrigin::Missed, Some("A")), None);
        assert_eq!(decide_menu_target(MenuOrigin::None, Some("A")), Some("A"));
        assert_eq!(decide_menu_target::<&str>(MenuOrigin::None, None), None);
    }

    #[test]
    fn proc_key_rejects_reused_pid_and_prunes_collapsed() {
        let old = make_proc(42, Some(100), "old.exe");
        let reused = make_proc(42, Some(200), "new.exe");
        let key = ProcKey::of(&old);
        assert!(resolve_proc(std::slice::from_ref(&old), &key).is_some());
        assert!(resolve_proc(std::slice::from_ref(&reused), &key).is_none());

        let mut meta = HashMap::from([(42u32, key)]);
        let mut collapsed = Rc::new(HashSet::from([42u32]));
        prune_collapsed(&[reused], &mut meta, &mut collapsed);
        assert!(meta.is_empty());
        assert!(collapsed.is_empty());
    }

    #[test]
    fn parent_label_uses_table_parent_of_in() {
        let mut child = make_proc(50, Some(100), "child.exe");
        assert_eq!(parent_label(&child, std::slice::from_ref(&child)), "none");

        child.ppid = Some(50);
        assert_eq!(
            parent_label(&child, std::slice::from_ref(&child)),
            "exited (50)"
        );

        child.ppid = Some(10);
        let reused_parent = make_proc(10, Some(200), "new-parent.exe");
        assert_eq!(
            parent_label(&child, &[reused_parent, child.clone()]),
            "exited (10)"
        );

        let real_parent = make_proc(10, Some(50), "real-parent.exe");
        assert_eq!(
            parent_label(&child, &[real_parent, child.clone()]),
            "real-parent.exe (10)"
        );
    }

    #[test]
    fn effective_sort_falls_back_when_column_hidden_by_width() {
        let sort = Sort {
            col: Col::Pid,
            desc: false,
        };
        assert_eq!(
            effective_sort(sort, &[Col::Name, Col::Cpu, Col::Mem]).col,
            Col::Cpu
        );
        assert_eq!(
            effective_sort(sort, &[Col::Name, Col::Cpu, Col::Mem, Col::Pid]),
            sort
        );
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
        let tick1 = [
            make_proc(1, Some(1), "a.exe"),
            make_proc(2, Some(1), "b.exe"),
        ];
        let mut tick1 = tick1;
        tick1[0].cpu = 50.;
        tick1[1].cpu = 10.;
        let mut tick2 = tick1.clone();
        tick2[0].cpu = 5.;
        tick2[1].cpu = 90.;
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
        let list: Vec<sysvane_wire::Proc> = (0..500u32)
            .map(|i| {
                let mut p = make_proc(1000 + i, Some(1), &format!("proc-{}.exe", i % 25));
                p.cpu = (i % 97) as f32 * 0.5;
                p.mem = u64::from(500 - i) << 20;
                p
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
