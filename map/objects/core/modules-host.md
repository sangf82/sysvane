---
type: object
cluster: core
universe: live
status: verified
entity: core/src/modules/mod.rs
description: DeviceDriver trait, capability framework, safety gates, registry, HID transport, and Host watchdog thread
---

# modules-host

The `DeviceDriver` trait, capability framework, safety gates, driver registry, shared HID transport, and `Host` thread runner (`core/src/modules/`). Updated 2026-12-25.

## Why this shape

One hung USB/HID/DDC/CLI call must never stall the IPC pipe, tray icon, or other hardware drivers. Each physical device (including a wireless receiver owning multiple paired peripherals) runs on one `Host` thread with a bounded queue (`QUEUE = 4`) and a 5 s watchdog (`DEADLINE`). Shared capability rules (`safety.rs`) run in both `Devices` and `Host`, so new drivers cannot bypass them.

## Shape

- `core/src/modules/mod.rs` — `DeviceDriver` trait (`id`, `stable_id`, `declared_capabilities`, `connection_state`, `start`, `controls`, `snapshot_caps`, `children`, `busy`, `clear_error`, `wake`, `tick`, `set`, `reapply`) and `Host` (`DEADLINE = 5 s`, `QUEUE = 4`).
- `core/src/modules/device.rs` — `StableId`, `CapabilityKind` (`Lighting`, `Fan`, `Display`, `Keyboard`, `Mouse`, `Headset`, `Lcd`, `Battery`), `ConnectionState`, `LogicalDevice`, `CapabilitySnapshot`.
- `core/src/modules/safety.rs` — `guard_command()` (enforces D-8 read-only fans in both `Devices` and `Host`), `sanitize_fans()`, `sanitize_batteries()`, `sanitize_lighting()`.
- `core/src/modules/registry.rs` — `MatchRule`, `DeviceSpec`, `Probe`, `DriverEntry`, `Registry`.
- `core/src/modules/hid.rs` — shared Win32 HID transport (`WinHid`, overlapped I/O with timeout + `CancelIoEx`, feature/output reports) and `FakeHid` for tests.
- `core/src/modules/fake_receiver.rs` (`#[cfg(test)]`) — multi-capability receiver simulating paired keyboard + mouse, sleep, disconnect, hotplug, and hang isolation.

## Connected to

- **owns:** per-device thread, bounded job queue, capability safety gates, error/busy snapshot projection
- **owned-by:** `core/src/modules/devices.rs`
- **joins:** `monitor`, `lcd`, `rgb` (and `fake` in debug builds); ready for `rog_omni`, `steelseries`, and read-only `fan`
- **looks-like-but-is-not:** `sysvane-core` main daemon (`core/src/main.rs`)

## If you change this

- **Hits:** all `impl DeviceDriver` drivers (`monitor`, `lcd`, `rgb`, `fake`), `core/src/modules/devices.rs`, `core/src/main.rs` (`builtin_registry`), and `wire/src/snapshot.rs` if a projected field changes.
- **Does not hit:** `desktop/src/lib/update.ts`, hardware bus internals (`vcp.rs`, `frame.rs`, `rgb/backend.rs`).

## Surfaces

| Surface | Role |
|---|---|
| `core/src/modules/devices.rs` | Spawns hosts, dispatches guarded commands, runs `reconcile_hotplug`, capability/stable-ID queries, and sleep/resume `reapply()` |
| `core/src/ipc/hub.rs` | Reads `Host::device()` and `Devices::batteries()` into each `Snapshot` |

## See

- Source: `core/src/modules/mod.rs`, `device.rs`, `safety.rs`, `registry.rs`, `hid.rs`, `devices.rs`
