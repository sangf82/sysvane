---
type: object
cluster: core
universe: live
status: verified
entity: core/src/modules/mod.rs
description: DeviceDriver trait, capability framework, safety gates, registry, HID transport, and Host watchdog thread
---

# modules-host

The `DeviceDriver` trait, capability framework, safety gates, dynamic HID registry, guarded HID transport, OS hotplug watcher, and `Host` thread runner (`core/src/modules/`, `core/src/system/hotplug.rs`). Updated 2026-12-25 after review fixes.

## Why this shape

One hung USB/HID/DDC/CLI call must never stall the IPC pipe, tray icon, or other hardware drivers. Each physical device (including a wireless receiver owning multiple paired peripherals) runs on one `Host` thread with a bounded queue (`QUEUE = 4`), `stopping` discard flag, `exited` release flag, and a 5 s watchdog (`DEADLINE`). Outbound hardware writes are gated by unforgeable tokens (`FanWriteToken`, `vcp::WriteToken`, `frame::SendToken`) and `GuardedHid` + `HidAllowlist`.

## Shape

- `core/src/modules/mod.rs` — `DeviceDriver` trait (`id`, `stable_id`, `is_stable`, `declared_capabilities`, `connection_state`, `start`, `controls`, `snapshot_caps`, `children`, `busy`, `clear_error`, `wake`, `tick`, `set`, `set_target`, `reapply`) and `Host` (`DEADLINE = 5 s`, `QUEUE = 4`, `stopping`, `exited`, `owns`, `devices`).
- `core/src/modules/device.rs` — re-exports `wire::StableId`; `CapabilityKind`, `ConnectionState`, `LogicalDevice` (with `extras`/`controls`), flat `CapabilitySnapshot`.
- `core/src/modules/safety.rs` — `guard_command()` (enforces D-8 read-only fans including ambiguous combo controls + `ControlId::Setting` validation against declared `Extra`), `sanitize_fans()`, `sanitize_batteries()`, `sanitize_lighting()` (clamps brightness to 100).
- `core/src/modules/registry.rs` — dynamic HID-only `Registry` (`MatchRule::Hid`, `DeviceSpec`, `DriverEntry::spawn(&[HidDeviceInfo], &DeviceSpec)`).
- `core/src/modules/hid.rs` — `GuardedHid` + `HidAllowlist` (separates `query` vs `send`), overlapped Win32 HID (`CancelIoEx` + `GetOverlappedResult`, `IOCTL_HID_*`, two-step `SetupDi`, reused event), and `FakeHid` enforcing `hidclass.sys` report-length rules.
- `core/src/system/hotplug.rs` — startup filtered HID scan + dedicated hidden `HWND_MESSAGE` `WM_DEVICECHANGE` listener with 250 ms debounce (skips HID entirely when `Registry` is empty).
- `core/src/modules/fake_receiver.rs` (`#[cfg(test)]`) — multi-capability receiver using `GuardedHid`, PID-keyed paired children, `DeviceId::Id`, `ControlId::Setting("dpi")`, sleep, unpair, hotplug, and hang isolation.

## Connected to

- **owns:** per-device thread, bounded job queue, hotplug grouping by `physical_key()`, stuck-thread guard, error/busy snapshot projection
- **owned-by:** `core/src/modules/devices.rs` (split `Inner` to avoid `Arc` cycle)
- **joins:** `monitor`, `lcd`, `rgb` (spawned directly); dynamic HID registry ready for `rog_omni`, `steelseries`, Aura HID
- **looks-like-but-is-not:** `sysvane-core` main daemon (`core/src/main.rs`)

## If you change this

- **Hits:** all `impl DeviceDriver` drivers (`monitor`, `lcd`, `rgb`, `fake`), `core/src/modules/devices.rs`, `core/src/main.rs`, and `wire/` if a projected field changes.
- **Does not hit:** `desktop/src/lib/update.ts`, hardware bus internals (`vcp.rs`, `frame.rs`, `rgb/backend.rs`).

## Surfaces

| Surface | Role |
|---|---|
| `core/src/modules/devices.rs` | Owner thread serializing commands + `ReconcileHid`, routing parent/child targets, stuck-key tracking, sleep/resume `reapply()` |
| `core/src/ipc/hub.rs` | Reads `Devices::snapshot()` (`Host::devices()`) and `Devices::batteries()` into each `Snapshot` |

## See

- Source: `core/src/modules/{mod,device,safety,registry,hid,devices}.rs`, `core/src/system/hotplug.rs`
