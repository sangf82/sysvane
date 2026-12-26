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
│     ├─ system/                 install, log, mode, power, hotplug (debounced HID), tray, trust, win, worker
│     └─ modules/
│        ├─ mod.rs               DeviceDriver trait, Host thread & watchdog
│        ├─ device.rs            CapabilityKind, ConnectionState, LogicalDevice, flat CapabilitySnapshot
│        ├─ safety.rs            Command validation, D-8 read-only fans, battery/RGB sanitization
│        ├─ registry.rs          Dynamic HID-only Registry (MatchRule::Hid, DeviceSpec, DriverEntry)
│        ├─ hid.rs               GuardedHid + DeviceSpec.allowlist (prefix + source), ContainerId, WinHid (Clone)
│        ├─ config.rs  devices.rs  battery.rs  fake.rs  fake_receiver.rs (test)
│        ├─ monitor/             M4 live: DDC/CI, EDID, modes, gamma, scaling, profiles/*.json
│        ├─ lcd/                 M5 live: frame (SendToken<'a>), usb (WinUSB), display, render, theme, jpegcheck
│        ├─ rgb/                 M6 live: backend (OpenRGB CLI), config, conflicts (STOP_PENDING wait, error codes)
│        └─ fan/                 M7 Phase 2A (read-only): backend (FanWriteToken), config, curve, safety
│
├─ ui/src/                       sysvane-gpui (GPUI): link, store, shell, theme, widgets, pages/ (one module each)
│
├─ cli/src/                      sysvane-cli (`sysvane.exe`): `start` (UAC), `status`, `watch`, `scan`, `set`; same pipes as the UI
│
├─ wire/src/                     consts, id (StableId, SettingKey), command, snapshot, lib (mirror test)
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

## Adding a device

- **New model sharing an existing protocol:** edit only the driver's folder (`core/src/modules/<vendor>/specs.rs`): add a `DeviceSpec` (`id`, `vendor`, `model`, `MatchRule::Hid`, `capabilities`, `allowlist`) and model limits as data. Every `HidCommandRule` specifies a non-empty multi-byte `prefix` (starting with report ID), length bounds, `read_query`, and its protocol `source`. Empty prefix or missing `source` is always refused. When the model uses declared `Extra` settings (`ControlId::Setting(SettingKey)`), no file in `wire/`, `Host`, `Devices`, or `desktop/` needs to change.
- **New vendor / protocol family (dynamic HID):**
  1. Create `core/src/modules/<vendor>/` implementing `DeviceDriver` (explicit `is_stable()`, `set_target()` refusing unknown targets) using `hid::GuardedHid` opened via `bus.open(info, spec)`. Return paired peripherals via `children()` (`LogicalDevice` with device UID/PID, `rgb_devices`, `extras`, `controls`) and handle `set_target(&DeviceId, ...)` for child commands. Reference compiled example: `hid::tests::win_hid_is_clone_copy_and_compiles_with_driver_entry_pattern` in `core/src/modules/hid.rs`.
  2. Edit `core/src/modules/mod.rs` to add `pub mod <vendor>;`.
  3. Edit `core/src/main.rs` (`builtin_registry()`) to register the driver's `DriverEntry`.
  - Fixed/singleton backends (OpenRGB, DDC/CI monitors, Levita WinUSB LCD) are spawned directly in `main.rs`, never registered in the dynamic HID `Registry`.
- **Generic peripheral settings (`Extra` / `ExtraKind`):** `sidetone`, `mic_volume`, `auto_off`, `eq_preset`, `dpi`, `polling_rate`, `sleep_timeout` are declared as `Extra::{toggle, range, list}` with a validated `SettingKey` (`ControlId::Setting(key)`). Multi-band EQ arrays and key-remap tables are deferred; when needed, add typed fields to `CapabilitySnapshot` / `wire::Device` rather than overloading `Extra`.
- **Safety boundaries (honest split):**
  - *Type-enforced:* `FanWriteBackend` writes require `FanWriteToken` (no production constructor under D-8); HID outbound writes require `GuardedHid` opened via `open(info, spec)` bound to `DeviceSpec::allowlist`; DDC writes require `vcp::WriteToken` carrying the validated `(code, value)`; LCD sends require `frame::SendToken<'a>` carrying the validated byte slice.
  - *Runtime-enforced:* `safety::guard_command` blocks fan writes (including `ControlId::Setting` on any target declaring `Fan`) and invalid/read-only/undeclared `ControlId::Setting` commands; child commands never fall back to the parent; `safety::sanitize_*` enforces fan read-only/floors, battery invariants, and RGB brightness clamping.
  - *Convention / code review only:* `HidCommandRule::read_query` is declared by the driver author (reviewers must check every rule against `source`); direct `windows-sys` calls bypassing shared transports; HID-controlled fans (do not pass through `FanWriteToken`).
