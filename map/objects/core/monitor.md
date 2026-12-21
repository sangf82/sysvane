---
type: object
cluster: core
universe: live
status: verified
entity: core/src/modules/monitor/mod.rs
description: DDC/CI monitor control, EDID identity, display-mode/orientation trials, GPU gamma, and profiles
---

# monitor

Monitor control module (`DeviceId::Monitor(u8)`), covering DDC/CI VCP settings, display modes, orientation, GPU gamma ramp, and monitor profiles. Verified 2026-12-21 against `2edc59b`.

## Why this shape

Unsafe DDC writes can factory-reset, blank, or lock a display. All writes pass through one guarded function (`vcp::write`), and display-mode/orientation changes run as 15 s revertible trials.

## Shape

- `core/src/modules/monitor/vcp.rs:228` — `pub fn write(...)`, single guarded DDC write path (refuses reset `0x04`/`0x05`/`0x06`/`0x08`, power-off `0xD6`/`0xC6`, gates `0x60`).
- `core/src/modules/monitor/profiles/*.json` — live monitor JSON profiles (percentages of max).
- `core/src/modules/monitor/scaling.rs:8` — cites `docs/devices/monitor/gpu-scaling.md`.
- `core/src/modules/monitor/{ddc,edid,gamma,mode,profile}.rs` — transport, EDID matching, gamma ramp, modes, profile I/O.

## Connected to

- **owns:** DDC safety allowlist, per-monitor trial revert timer, monitor profiles
- **owned-by:** `Host` (`core/src/modules/devices.rs`)
- **joins:** `wire/src/command.rs` (`Vcp(u8)`, `DisplayMode`, `Orientation`, `Gpu*`), `desktop/src/pages/Devices.tsx`
- **looks-like-but-is-not:** `Display<T>` in `core/src/modules/lcd/display.rs` (that is the cooler LCD)

## If you change this

- **Hits:** `core/src/modules/monitor/*`, `desktop/src/pages/Devices.tsx`, `docs/devices/monitor/`, `.claude/hooks/guard-monitor.ps1` (if safety rules change).
- **Does not hit:** `core/src/modules/rgb/*`, `core/src/modules/lcd/*`.

## Surfaces

| Surface | Role |
|---|---|
| `desktop/src/pages/Devices.tsx` | Renders General/Advanced monitor tabs and trial ConfirmDialog |
| `tools/probe-ddc.ps1` | Standalone read-only DDC probe |

## See

- Source: `core/src/modules/monitor/mod.rs`, `core/src/modules/monitor/vcp.rs`
- As-built docs: `docs/devices/monitor/CALIBRATION.md`, `docs/devices/monitor/gpu-scaling.md`
