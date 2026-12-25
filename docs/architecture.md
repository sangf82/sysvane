# Architecture and file tree

Updated 2026-12-21. Reflects the repository as built (`M0`–`M6` live, `M7` Fan Phase 2A pure engine). For edit-impact waterfalls and colliding terms, open [`../map/AGENTS.md`](../map/AGENTS.md).

## Processes

- `sysvane-core.exe` (`core/`) — the only background process. Sensors, tray, pipes, trust checks, and every device module run here, elevated from the `SysVane Core` scheduled task.
- `sysvane-ui.exe` (`desktop/`) — started on demand, exits when closed, never touches hardware. Talks to the core over named pipes only.
- `wire/` — shared IPC contract (`PROTOCOL = 10`): pipe/process names, commands, snapshot types. `desktop/src/wire.ts` mirrors it and a Rust test fails on drift.

## Tree

```text
sysvane/
├─ AGENTS.md  LICENSE  README.md  Cargo.toml  rust-toolchain.toml  skills-lock.json
├─ DESIGN.md                     kept at root (referenced by CSS & frontend agent)
│
├─ core/                         sysvane-core
│  ├─ assets/                    tray-32.rgba, pawnio/ (AMDFamily17.bin + COPYING)
│  └─ src/
│     ├─ ipc/                    access, commands, hub, pipe
│     ├─ sensors/                collector, cputemp, gpu, latest, perf
│     ├─ system/                 install, log, mode, power, tray, trust, win, worker
│     └─ modules/
│        ├─ mod.rs               Module trait, Host thread & watchdog
│        ├─ config.rs  devices.rs  fake.rs
│        ├─ monitor/             M4 live: DDC/CI, EDID, modes, gamma, scaling, profiles/*.json
│        ├─ lcd/                 M5 live: frame, usb (WinUSB), display, render, theme, jpegcheck
│        ├─ rgb/                 M6 live: backend (OpenRGB CLI), config, conflicts (TakeControl/Restore)
│        └─ fan/                 M7 Phase 2A (unwired): backend, config, curve, safety
│
├─ ui/src/                       sysvane-gpui (GPUI): link, store, shell, theme, widgets, pages/ (one module each)
│
├─ wire/src/                     consts, command, snapshot, lib (mirror test)
│
├─ desktop/                      sysvane-ui
│  ├─ src-tauri/                 Tauri shell, core_proc, relay, lcd, window, installer-hooks.nsh
│  ├─ logic/                     sysvane-ui-logic: the UI's plain logic in Rust, for the GPUI UI
│  └─ src/
│     ├─ pages/                  Overview, Performance, Processes, Devices, Settings
│     ├─ components/             Lcd, Rgb, BgEditor, Flyout, Alert, Dropdown, Slider, Splitter, Switch, charts, meters, layout
│     ├─ lib/                    host.ts + update.ts (only Tauri callers), i18n, format, metrics, series, store, theme
│     └─ wire.ts                 TS mirror of wire/
│
├─ map/                          ICM System map: objects, processes, effects/CONTEXT.md, _tools/
├─ docs/
│  ├─ architecture.md            this file
│  ├─ handoff.md                 current WIP and next steps
│  ├─ plan.md                    milestones & Armoury Crate parity roadmap
│  ├─ devices/                   monitor/, lcd/, rgb/, fan/ (live specs & safety reviews)
│  ├─ releases/                  vX.Y.Z.md (hardcoded by .github/workflows/release.yml)
│  └─ research/                  dated historical research notes
│
├─ branding/logo/                logo kit and icon generator scripts
├─ tools/                        read-only hardware probes (probe-ddc, probe-temp)
├─ scripts/                      release helpers (bump-version.ps1)
├─ .agents/                      skills.sh canonical .agents/skills/ (gitignored) + Antigravity plugin
├─ .claude/                      hooks, agents, slash commands, .claude/skills/ junctions (gitignored)
└─ .github/workflows/            ci.yml, release.yml
```

## Rules

- **No dynamic plugins, no per-module cargo features.** Device modules compile in; board variants are data.
- **Safety lives in the core.** Every hardware write goes through one guarded path per module.
- **React calls Tauri only through** `desktop/src/lib/host.ts` and `desktop/src/lib/update.ts`.
- **Single entry file:** `AGENTS.md` is shared by Claude Code, Antigravity, Pi, and other agents (no `CLAUDE.md` or `GEMINI.md` duplicates).
- **Third-party skills (`skills.sh`):** canonical copies live in `.agents/skills/` (restored from `skills-lock.json`); `.claude/skills/` links via NTFS junctions.
- **Do not split `desktop/`** into separate shell and UI packages until a second shell exists.
