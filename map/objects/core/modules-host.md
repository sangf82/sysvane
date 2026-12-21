---
type: object
cluster: core
universe: live
status: verified
entity: core/src/modules/mod.rs
description: Module trait and per-device Host watchdog thread isolating hangs and errors
---

# modules-host

The `Module` trait and `Host` thread runner (`core/src/modules/mod.rs`). Verified 2026-12-21 against `2edc59b`.

## Why this shape

One hung USB/DDC/CLI call must never stall the IPC pipe, tray icon, or other hardware modules. Each module runs on its own thread with a bounded queue (`QUEUE = 4`) and a 5 s watchdog (`DEADLINE`).

## Shape

- `core/src/modules/mod.rs:19` — `DEADLINE = Duration::from_secs(5)`, `QUEUE = 4`.
- `core/src/modules/mod.rs:25` — `Module` trait (`start`, `controls`, `profiles`, `modes`, `presets`, `extras`, `cards`, `rgb_devices`, `busy`, `clear_error`, `wake`, `tick`, `set`, `reapply`).
- `core/src/modules/mod.rs:109` — `Host` struct; quiet ticks keep the previous error on show unless `module.clear_error()` returns `true` (`core/src/modules/mod.rs:208`).

## Connected to

- **owns:** per-module thread, bounded job queue, error/busy snapshot projection
- **owned-by:** `core/src/modules/devices.rs`
- **joins:** `monitor`, `lcd`, `rgb` (and `fake` in debug builds)
- **looks-like-but-is-not:** `sysvane-core` main daemon (`core/src/main.rs`)

## If you change this

- **Hits:** all `impl Module` modules (`monitor`, `lcd`, `rgb`, `fake`), `core/src/modules/devices.rs`, and `wire/src/snapshot.rs` if a projected field changes.
- **Does not hit:** `core/src/modules/fan/` (no `Module` impl yet), `desktop/src/lib/update.ts`.

## Surfaces

| Surface | Role |
|---|---|
| `core/src/modules/devices.rs` | Spawns hosts, dispatches commands and sleep/resume `reapply()` |
| `core/src/ipc/hub.rs` | Reads `Host::device()` into each `Snapshot` |

## See

- Source: `core/src/modules/mod.rs`, `core/src/modules/devices.rs`
