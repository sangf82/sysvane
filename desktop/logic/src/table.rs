//! `pages/processTable.ts`: rows, columns, searching and ordering over `sysvane_wire::Proc`.
//! The page only draws them.

use crate::format;
use icu_collator::{Collator, CollatorBorrowed, options::CollatorOptions};
use indexmap::{IndexMap, IndexSet};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use sysvane_wire as wire;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Col {
    Name,
    Pid,
    Ppid,
    User,
    Cpu,
    Mem,
    Virt,
    Read,
    Write,
    Run,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sort {
    pub col: Col,
    pub desc: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: String,
    pub name: String,
    pub count: u32,
    pub pid: Option<u32>,
    pub ppid: Option<u32>,
    pub user: String,
    pub cpu: f64,
    pub mem: u64,
    pub virt: u64,
    pub read: u64,
    pub write: u64,
    /// Seconds, or `None` when the process has no known run time.
    pub run: Option<u64>,
    pub exe: Option<String>,
    /// Tree view only: nesting level and number of direct children.
    pub depth: Option<u32>,
    pub kids: Option<u32>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bar {
    /// Already 0 to 100.
    Pct,
    /// Scaled to the largest row.
    Rel,
}

#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub id: Col,
    pub label: &'static str,
    pub right: bool,
    /// Always shown: the column menu cannot hide it.
    pub locked: bool,
    /// Sorts A to Z on the first click; the others sort largest first.
    pub text: bool,
    pub bar: Option<Bar>,
}

const fn column(id: Col, label: &'static str) -> Column {
    Column {
        id,
        label,
        right: true,
        locked: false,
        text: false,
        bar: None,
    }
}

/// In the order the table draws them.
pub const COLUMNS: [Column; 10] = [
    Column {
        right: false,
        locked: true,
        text: true,
        ..column(Col::Name, "Name")
    },
    Column {
        bar: Some(Bar::Pct),
        ..column(Col::Cpu, "CPU")
    },
    Column {
        bar: Some(Bar::Rel),
        ..column(Col::Mem, "Memory")
    },
    column(Col::Read, "Disk read"),
    column(Col::Write, "Disk write"),
    column(Col::Pid, "PID"),
    Column {
        right: false,
        text: true,
        ..column(Col::User, "User")
    },
    column(Col::Run, "Run time"),
    column(Col::Ppid, "Parent"),
    column(Col::Virt, "Virtual"),
];

/// What a cell shows.
pub fn cell(r: &Row, col: Col) -> String {
    let speed = |bps: u64| {
        if bps != 0 {
            format::rate(bps as f64)
        } else {
            "0".into()
        }
    };
    let id = |v: Option<u32>| v.map_or_else(String::new, |v| v.to_string());
    match col {
        Col::Name if r.count > 1 => format!("{} ({})", r.name, r.count),
        Col::Name => r.name.clone(),
        Col::Cpu => format!("{}%", format::to_fixed(r.cpu, 1)),
        Col::Mem => format::bytes(r.mem as f64),
        Col::Read => speed(r.read),
        Col::Write => speed(r.write),
        Col::Pid => id(r.pid),
        Col::User => r.user.clone(),
        Col::Run => r.run.map_or_else(|| "–".into(), |s| format::dur(s as f64)),
        Col::Ppid => id(r.ppid),
        Col::Virt => format::bytes(r.virt as f64),
    }
}

fn row_of(p: &wire::Proc, grouped: bool) -> Row {
    Row {
        key: if grouped {
            p.name.clone()
        } else {
            p.pid.to_string()
        },
        name: p.name.clone(),
        count: 1,
        pid: (!grouped).then_some(p.pid),
        ppid: if grouped { None } else { p.ppid },
        user: p.user.clone().unwrap_or_default(),
        cpu: f64::from(p.cpu),
        mem: p.mem,
        virt: p.virt,
        read: p.read_bps,
        write: p.write_bps,
        run: p.run_s,
        exe: p.exe.clone(),
        depth: None,
        kids: None,
    }
}

/// One row per process, or one per name with the figures added up.
///
/// Uses `f64::from(p.cpu)` directly without string widening (`widen`), so `.x5` values and ties
/// between equal sums (for example `0.1 + 0.2` vs `0.3`) can differ slightly from the TypeScript
/// JSON path.
pub fn rows<'a>(list: impl IntoIterator<Item = &'a wire::Proc>, group: bool) -> Vec<Row> {
    if !group {
        return list.into_iter().map(|p| row_of(p, false)).collect();
    }
    let mut by_name: IndexMap<&str, Row> = IndexMap::new();
    for p in list {
        if let Some(g) = by_name.get_mut(p.name.as_str()) {
            g.count += 1;
            g.cpu += f64::from(p.cpu);
            g.mem = g.mem.saturating_add(p.mem);
            g.virt = g.virt.saturating_add(p.virt);
            g.read = g.read.saturating_add(p.read_bps);
            g.write = g.write.saturating_add(p.write_bps);
            g.run = g.run.max(p.run_s);
        } else {
            by_name.insert(&p.name, row_of(p, true));
        }
    }
    by_name.into_values().collect()
}

/// The processes whose name, PID, user or path holds `query`, ignoring case.
pub fn search<'a>(list: &'a [wire::Proc], query: &str) -> Vec<&'a wire::Proc> {
    // JavaScript's `trim`: Unicode white space and the BOM, but not U+0085.
    let q = query
        .trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
        .to_lowercase();
    if q.is_empty() {
        return list.iter().collect();
    }
    let has = |s: &str| s.to_lowercase().contains(&q);
    list.iter()
        .filter(|p| {
            has(&p.name)
                || p.pid.to_string().contains(&q)
                || has(p.user.as_deref().unwrap_or(""))
                || has(p.exe.as_deref().unwrap_or(""))
        })
        .collect()
}

fn collator() -> Option<&'static CollatorBorrowed<'static>> {
    // The root collation is compiled in, so initialization cannot fail.
    static COLLATOR: OnceLock<Option<CollatorBorrowed<'static>>> = OnceLock::new();
    COLLATOR
        .get_or_init(|| Collator::try_new(Default::default(), CollatorOptions::default()).ok())
        .as_ref()
}

/// Orders `cpu` values so `NaN` always sinks to the bottom, regardless of sort direction.
fn cmp_cpu(a: f64, b: f64, desc: bool) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            let ord = a.total_cmp(&b);
            if desc { ord.reverse() } else { ord }
        }
    }
}

/// The order the table shows. Given the keys of the previous order, rows keep their place and new
/// ones go last, busiest first. Given `None`, the rows are sorted.
///
/// Text compares by the Unicode root collation, independent of the Windows system locale. This
/// intentionally differs from the TypeScript `localeCompare` version, which reordered letters
/// such as `ă`/`đ`/`ô`/`ư` under `vi-VN` (and `å`/`ä`/`ø` under `sv-SE`).
pub fn arrange(mut list: Vec<Row>, sort: Sort, previous: Option<&[String]>) -> Vec<Row> {
    let Some(previous) = previous else {
        let coll = collator();
        let text = |a: &str, b: &str| coll.map_or_else(|| a.cmp(b), |c| c.compare(a, b));
        list.sort_by(|a, b| {
            let by_column = if sort.col == Col::Cpu {
                cmp_cpu(a.cpu, b.cpu, sort.desc)
            } else {
                let ord = match sort.col {
                    Col::Name => text(&a.name, &b.name),
                    Col::User => text(&a.user, &b.user),
                    Col::Pid => a.pid.unwrap_or(0).cmp(&b.pid.unwrap_or(0)),
                    Col::Ppid => a.ppid.unwrap_or(0).cmp(&b.ppid.unwrap_or(0)),
                    Col::Mem => a.mem.cmp(&b.mem),
                    Col::Virt => a.virt.cmp(&b.virt),
                    Col::Read => a.read.cmp(&b.read),
                    Col::Write => a.write.cmp(&b.write),
                    Col::Run => a.run.cmp(&b.run),
                    Col::Cpu => unreachable!(),
                };
                if sort.desc { ord.reverse() } else { ord }
            };
            by_column.then_with(|| text(&a.name, &b.name))
        });
        return list;
    };
    let place: HashMap<&str, usize> = previous
        .iter()
        .enumerate()
        .map(|(i, key)| (key.as_str(), i))
        .collect();
    let (mut known, mut fresh): (Vec<Row>, Vec<Row>) = list
        .into_iter()
        .partition(|r| place.contains_key(r.key.as_str()));
    known.sort_by_key(|r| place.get(r.key.as_str()).copied());
    fresh.sort_by(|a, b| cmp_cpu(a.cpu, b.cpu, true));
    known.append(&mut fresh);
    known
}

/// Shared PID-reuse guard: Windows reuses PIDs, so a "parent" started after its child does not count.
fn valid_parent(child: &wire::Proc, parent: &wire::Proc) -> bool {
    !matches!((parent.start, child.start), (Some(a), Some(b)) if a > b)
}

/// Parent of `p` among `by_pid`, if it is still running.
pub fn parent_of<'a>(
    p: &wire::Proc,
    by_pid: &HashMap<u32, &'a wire::Proc>,
) -> Option<&'a wire::Proc> {
    let ppid = p.ppid.filter(|&ppid| ppid != p.pid)?;
    by_pid
        .get(&ppid)
        .copied()
        .filter(|parent| valid_parent(p, parent))
}

/// Allocation-free single lookup using the same PID-reuse rule as [`parent_of`].
pub fn parent_of_in<'a>(p: &wire::Proc, source: &'a [wire::Proc]) -> Option<&'a wire::Proc> {
    let ppid = p.ppid.filter(|&ppid| ppid != p.pid)?;
    source
        .iter()
        .find(|parent| parent.pid == ppid && valid_parent(p, parent))
}

struct Walk<'a> {
    children: HashMap<Option<u32>, Vec<&'a wire::Proc>>,
    collapsed: &'a HashSet<u32>,
    seen: HashSet<u32>,
    out: Vec<Row>,
}

impl<'a> Walk<'a> {
    fn walk(&mut self, p: &'a wire::Proc, depth: u32, emit: bool) {
        if !self.seen.insert(p.pid) {
            return;
        }
        let kids = self.children.remove(&Some(p.pid)).unwrap_or_default();
        if emit {
            self.out.push(Row {
                depth: Some(depth),
                kids: Some(kids.len() as u32),
                ..row_of(p, false)
            });
        }
        let emit = emit && !self.collapsed.contains(&p.pid);
        for k in kids {
            self.walk(k, depth + 1, emit);
        }
    }
}

/// Processes as a parent/child tree. `shown` are the ones the filter kept; their ancestors are
/// added so each stays under its parent. Siblings follow `order` (the flat order's row keys).
/// Children of a PID in `collapsed` are left out. `None` when `shown` holds a PID `all` lacks,
/// where the original throws.
pub fn tree<'a>(
    all: &'a [wire::Proc],
    shown: impl IntoIterator<Item = &'a wire::Proc>,
    order: &[String],
    collapsed: &HashSet<u32>,
) -> Option<Vec<Row>> {
    let by_pid: HashMap<u32, &wire::Proc> = all.iter().map(|p| (p.pid, p)).collect();
    let mut keep = IndexSet::new();
    for p in shown {
        // The guard ends a PID cycle that a reused PID could still form.
        let mut x = Some(p);
        while let Some(p) = x.filter(|p| !keep.contains(&p.pid)) {
            keep.insert(p.pid);
            x = parent_of(p, &by_pid);
        }
    }
    let rank: HashMap<u32, usize> = order
        .iter()
        .enumerate()
        .filter_map(|(i, key)| {
            key.parse::<u32>()
                .ok()
                .filter(|pid| pid.to_string() == *key)
                .map(|pid| (pid, i))
        })
        .collect();
    let kept: Vec<&wire::Proc> = keep
        .iter()
        .map(|pid| by_pid.get(pid).copied())
        .collect::<Option<_>>()?;
    let mut children: HashMap<Option<u32>, Vec<&wire::Proc>> = HashMap::new();
    for &p in &kept {
        let parent = parent_of(p, &by_pid).filter(|parent| keep.contains(&parent.pid));
        children.entry(parent.map(|p| p.pid)).or_default().push(p);
    }
    for list in children.values_mut() {
        list.sort_by_key(|p| rank.get(&p.pid).copied().unwrap_or(usize::MAX));
    }
    let roots = children.remove(&None).unwrap_or_default();
    let mut walk = Walk {
        children,
        collapsed,
        seen: HashSet::new(),
        out: Vec::new(),
    };
    for root in roots {
        walk.walk(root, 0, true);
    }
    // Processes caught in a PID cycle have no root above them: list them at the top level.
    for p in kept {
        walk.walk(p, 0, true);
    }
    Some(walk.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, ppid: Option<u32>, name: &str) -> wire::Proc {
        let mut p = wire::sample().processes[0].clone();
        (p.pid, p.ppid, p.name) = (pid, ppid, name.into());
        p
    }

    #[test]
    fn text_sorts_by_fixed_root_collation() {
        let list = [proc(1, None, "b"), proc(2, None, "A"), proc(3, None, "á")];
        let sort = Sort {
            col: Col::Name,
            desc: false,
        };
        let names: Vec<String> = arrange(rows(&list, false), sort, None)
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names, ["A", "á", "b"]);

        // Fixed Unicode root collation regardless of Windows system locale (vi-VN / sv-SE differ).
        for (a, b) in [
            ("ăa", "az"),
            ("đa", "dz"),
            ("ôa", "oz"),
            ("ưa", "uz"),
            ("å", "z"),
        ] {
            let pair = [proc(1, None, b), proc(2, None, a)];
            let got: Vec<String> = arrange(rows(&pair, false), sort, None)
                .into_iter()
                .map(|r| r.name)
                .collect();
            assert_eq!(got, [a, b]);
        }
    }

    #[test]
    fn tree_handles_pid_zero_cycles_and_collapsed() {
        let idle = proc(0, None, "System Idle Process");
        let sys = proc(4, Some(0), "System");
        let child = proc(100, Some(4), "smss.exe");
        let list = [idle, sys, child];
        let out = tree(&list, &list, &[], &HashSet::new()).unwrap();
        let summary: Vec<(Option<u32>, Option<u32>, Option<u32>)> =
            out.iter().map(|r| (r.pid, r.depth, r.kids)).collect();
        assert_eq!(
            summary,
            [
                (Some(0), Some(0), Some(1)),
                (Some(4), Some(1), Some(1)),
                (Some(100), Some(2), Some(0)),
            ]
        );

        let cycle = [
            proc(1, Some(2), "a"),
            proc(2, Some(3), "b"),
            proc(3, Some(1), "c"),
            proc(4, Some(2), "kid"),
        ];
        let out = tree(&cycle, &cycle, &[], &HashSet::from([2])).unwrap();
        let pids: Vec<u32> = out.iter().filter_map(|r| r.pid).collect();
        assert_eq!(pids.len(), 3);
        assert!(!pids.contains(&4));
    }

    #[test]
    fn tree_handles_duplicate_pid_reused_parent_and_missing_shown() {
        let mut p1 = proc(10, Some(10), "first");
        p1.start = Some(100);
        let mut p2 = proc(10, None, "second");
        p2.start = Some(100);
        let all = [p1, p2];
        let out = tree(&all, &all, &[], &HashSet::new()).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "second");

        // Child started before parent => PID was reused, must not nest under parent.
        let mut parent = proc(20, None, "new-parent");
        parent.start = Some(200);
        let mut child = proc(21, Some(20), "old-child");
        child.start = Some(100);
        let list = [parent, child];
        let out = tree(&list, &list, &[], &HashSet::new()).unwrap();
        assert!(out.iter().all(|r| r.depth == Some(0)));

        let outsider = [proc(99, None, "ghost")];
        assert!(tree(&list, &outsider, &[], &HashSet::new()).is_none());
    }

    #[test]
    fn handles_600_processes_and_totals_over_one_tib() {
        let tib = 1u64 << 40;
        let list: Vec<wire::Proc> = (0..600u32)
            .map(|i| {
                let mut p = proc(i, (i > 0).then_some(i / 4), &format!("app-{}.exe", i % 15));
                p.mem = 3 * 1024 * 1024 * 1024; // 3 GiB each => 1.8 TiB total when grouped
                p.virt = 2 * tib;
                p.run_s = (i % 10 != 0).then_some(u64::from(i) * 10);
                p.start = Some(1000 + u64::from(i / 4));
                p
            })
            .collect();

        let grouped = rows(&list, true);
        assert_eq!(grouped.len(), 15);
        let total_mem: u64 = grouped.iter().map(|r| r.mem).sum();
        assert_eq!(total_mem, 600 * 3 * 1024 * 1024 * 1024);
        assert!(total_mem > tib);
        assert!(cell(&grouped[0], Col::Virt).ends_with(" TiB"));

        let flat = rows(&list, false);
        assert_eq!(flat.len(), 600);
        let sorted = arrange(
            flat,
            Sort {
                col: Col::Mem,
                desc: true,
            },
            None,
        );
        let order: Vec<String> = sorted.iter().map(|r| r.key.clone()).collect();
        let tr = tree(&list, &list, &order, &HashSet::new()).unwrap();
        assert_eq!(tr.len(), 600);
    }

    #[test]
    fn arrange_total_order_with_nan_and_search_trim_rules() {
        let mut list = [proc(1, None, "a"), proc(2, None, "b"), proc(3, None, "c")];
        list[0].cpu = f32::NAN;
        list[1].cpu = 10.0;
        list[2].cpu = 2.0;
        for desc in [false, true] {
            let sorted = arrange(
                rows(&list, false),
                Sort {
                    col: Col::Cpu,
                    desc,
                },
                None,
            );
            assert_eq!(sorted[2].pid, Some(1), "NaN must stay last (desc={desc})");
        }

        let mut p_exe = proc(7, None, "code.exe");
        p_exe.user = Some("Đạt".into());
        p_exe.exe = Some("C:\\Apps\\ΣigmaΣ\\tool.exe".into());
        let p_nel = proc(8, None, "\u{85}code");
        let p_other = proc(9, None, "other");
        let hit = [p_exe, p_nel, p_other];
        let pids = |q: &str| -> Vec<u32> { search(&hit, q).into_iter().map(|p| p.pid).collect() };
        for (q, want) in [
            ("", vec![7, 8, 9]),
            ("   \t\u{feff}", vec![7, 8, 9]),
            ("\u{feff} CODE \u{a0}", vec![7, 8]),
            ("\u{85}code", vec![8]),
            ("9", vec![9]),
            ("đạt", vec![7]),
            ("σigmaς", vec![7]),
            ("sigmaσ", vec![]),
        ] {
            assert_eq!(pids(q), want, "query={q:?}");
        }
    }

    #[test]
    fn arrange_previous_keeps_known_and_sorts_fresh_by_cpu_desc() {
        let mut p1 = proc(1, None, "one");
        p1.cpu = 1.0;
        let mut p2 = proc(2, None, "two");
        p2.cpu = 50.0;
        let mut p3 = proc(3, None, "three");
        p3.cpu = 20.0;
        let mut p4 = proc(4, None, "four");
        p4.cpu = f32::NAN;
        let mut p5 = proc(5, None, "five");
        p5.cpu = 80.0;
        let list = [p1, p2, p3, p4, p5];
        // Duplicate "1": last index wins (index 3, after "2"). "99" is gone and ignored.
        let prev = ["1", "99", "2", "1"].map(String::from);
        let out = arrange(
            rows(&list, false),
            Sort {
                col: Col::Cpu,
                desc: true,
            },
            Some(&prev),
        );
        let keys: Vec<&str> = out.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["2", "1", "5", "3", "4"]);
    }

    #[test]
    fn arrange_all_columns_and_name_tie_break() {
        let mk = |pid: u32,
                  ppid: Option<u32>,
                  name: &str,
                  user: &str,
                  mem: u64,
                  virt: u64,
                  read: u64,
                  write: u64,
                  run: Option<u64>| {
            let mut p = proc(pid, ppid, name);
            p.user = Some(user.into());
            p.mem = mem;
            p.virt = virt;
            p.read_bps = read;
            p.write_bps = write;
            p.run_s = run;
            p
        };
        let list = [
            mk(10, Some(2), "beta", "z", 100, 300, 5, 10, Some(0)),
            mk(2, Some(1), "alpha", "z", 100, 100, 5, 20, None),
            mk(5, None, "gamma", "a", 200, 200, 5, 5, Some(50)),
        ];
        let keys = |col: Col, desc: bool| -> Vec<u32> {
            arrange(rows(&list, false), Sort { col, desc }, None)
                .into_iter()
                .filter_map(|r| r.pid)
                .collect()
        };
        for (col, desc, want) in [
            (Col::Name, true, vec![5, 10, 2]),
            (Col::User, false, vec![5, 2, 10]),
            (Col::User, true, vec![2, 10, 5]), // tie-break stays name asc
            (Col::Pid, false, vec![2, 5, 10]),
            (Col::Ppid, false, vec![5, 2, 10]), // None -> 0
            (Col::Mem, true, vec![5, 2, 10]),   // tie-break stays name asc
            (Col::Virt, false, vec![2, 5, 10]),
            (Col::Read, false, vec![2, 10, 5]),
            (Col::Write, true, vec![2, 10, 5]),
            (Col::Run, false, vec![2, 10, 5]), // None < Some(0) < Some(50)
        ] {
            assert_eq!(keys(col, desc), want, "col={col:?} desc={desc}");
        }
        assert_eq!(
            Sort {
                col: Col::Cpu,
                desc: true
            },
            Sort {
                col: Col::Cpu,
                desc: true
            }
        );
    }

    #[test]
    fn rows_grouped_and_cell_all_columns() {
        let mut p1 = proc(1, Some(0), "svc.exe");
        p1.user = Some("SYSTEM".into());
        p1.exe = Some("C:\\a.exe".into());
        p1.cpu = 2.5;
        p1.mem = 1536 * 1024 * 1024;
        p1.virt = 2 * (1u64 << 40);
        p1.read_bps = 1024;
        p1.write_bps = 0;
        p1.run_s = None;

        let mut p2 = proc(2, Some(4), "other.exe");
        p2.user = Some("demo".into());
        p2.cpu = 0.0;
        p2.run_s = Some(0);

        let mut p3 = proc(3, Some(4), "svc.exe");
        p3.user = Some("other".into());
        p3.exe = Some("C:\\b.exe".into());
        p3.cpu = 10.0;
        p3.mem = 0;
        p3.virt = 0;
        p3.read_bps = 0;
        p3.write_bps = 1536 * 1024;
        p3.run_s = Some(90061);

        let grouped = rows(&[p1.clone(), p2.clone(), p3], true);
        let keys: Vec<&str> = grouped.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["svc.exe", "other.exe"]);

        let svc = &grouped[0];
        assert_eq!(svc.count, 2);
        assert_eq!(svc.pid, None);
        assert_eq!(svc.ppid, None);
        assert_eq!(svc.user, "SYSTEM");
        assert_eq!(svc.exe.as_deref(), Some("C:\\a.exe"));
        assert_eq!(svc.cpu, 12.5);
        assert_eq!(svc.run, Some(90061));

        for (col, want) in [
            (Col::Name, "svc.exe (2)"),
            (Col::Cpu, "12.5%"),
            (Col::Mem, "1.5 GiB"),
            (Col::Read, "1 KiB/s"),
            (Col::Write, "1.5 MiB/s"),
            (Col::Pid, ""),
            (Col::Ppid, ""),
            (Col::User, "SYSTEM"),
            (Col::Run, "1d 01:01:01"),
            (Col::Virt, "2.00 TiB"),
        ] {
            assert_eq!(cell(svc, col), want, "grouped col={col:?}");
        }

        let single = rows(&[p1, p2], false);
        assert_eq!(cell(&single[0], Col::Name), "svc.exe");
        assert_eq!(cell(&single[0], Col::Write), "0");
        assert_eq!(cell(&single[0], Col::Pid), "1");
        assert_eq!(cell(&single[0], Col::Ppid), "0");
        assert_eq!(cell(&single[0], Col::Run), "–");
        assert_eq!(cell(&single[1], Col::Read), "0");
        assert_eq!(cell(&single[1], Col::Run), "00:00:00");
        assert_eq!(cell(&single[1], Col::Cpu), "0.0%");
    }

    #[test]
    fn tree_filtered_shown_pulls_ancestors_and_respects_canonical_order() {
        let root = proc(1, None, "root");
        let parent = proc(2, Some(1), "parent");
        let child_a = proc(4, Some(2), "child_a");
        let child_b = proc(5, Some(2), "child_b");
        let sibling_root = proc(9, None, "unrelated");
        let all = [root, parent, child_a.clone(), child_b.clone(), sibling_root];

        // Non-canonical "+4" / "04" must be ignored; "5" precedes unranked "4".
        let order = ["+4", "04", "5"].map(String::from);
        let out = tree(&all, &[child_a, child_b], &order, &HashSet::new()).unwrap();
        let got: Vec<(u32, u32, u32)> = out
            .iter()
            .map(|r| (r.pid.unwrap(), r.depth.unwrap(), r.kids.unwrap()))
            .collect();
        assert_eq!(got, [(1, 0, 1), (2, 1, 2), (5, 2, 0), (4, 2, 0)]);
    }
}
