# Architecture and file tree

Updated 2026-12-25. Reflects the repository as built (`M0`–`M6` live, `M7` Fan Phase 2A pure engine, capability-based device framework with shared HID transport). For edit-impact waterfalls and colliding terms, open [`../map/AGENTS.md`](../map/AGENTS.md).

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
│        ├─ mod.rs               DeviceDriver trait, Host thread & watchdog
│        ├─ device.rs            StableId, CapabilityKind, ConnectionState, LogicalDevice, CapabilitySnapshot
│        ├─ safety.rs            Capability-layer safety gates (D-8 read-only fans, battery/RGB invariants)
│        ├─ registry.rs          MatchRule, DeviceSpec, Probe, compiled-in Registry
│        ├─ hid.rs               Shared Win32 HID transport (overlapped I/O + timeout) & FakeHid
│        ├─ config.rs  devices.rs  battery.rs  fake.rs  fake_receiver.rs (test)
│        ├─ monitor/             M4 live: DDC/CI, EDID, modes, gamma, scaling, profiles/*.json
│        ├─ lcd/                 M5 live: frame, usb (WinUSB), display, render, theme, jpegcheck
│        ├─ rgb/                 M6 live: backend (OpenRGB CLI), config, conflicts (TakeControl/Restore)
│        └─ fan/                 M7 Phase 2A (read-only): backend, config, curve, safety
│
├─ wire/src/                     consts, command, snapshot, lib (mirror test)
│
├─ desktop/                      sysvane-ui
│  ├─ src-tauri/                 Tauri shell, core_proc, relay, lcd, window, installer-hooks.nsh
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

## Adding a device

- **New model sharing an existing protocol:** add a `DeviceSpec` (`id`, `vendor`, `model`, `match_rule`, `capabilities`) to the driver's spec table and keep model limits as data inside that driver. Do not branch on model names in `Host`, `Devices`, or `safety.rs`. Add a fake-transport unit test verifying `Registry::match_probe` and the model's limits.
- **New vendor / protocol family:** create `core/src/modules/<vendor>/` using shared transports (`hid.rs`, WinUSB, DDC/CI, OpenRGB), implement `DeviceDriver` (declaring `stable_id()`, `declared_capabilities()`, `snapshot_caps()`, and `children()` if one receiver hosts multiple paired peripherals), expose `SPECS` + a `DriverEntry`, and register it in `builtin_registry()` in `core/src/main.rs`. Keep all safety rules in `safety.rs` and the driver's single guarded write path; test with fakes only.
