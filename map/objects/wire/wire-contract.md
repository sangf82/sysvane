---
type: object
cluster: wire
universe: live
status: verified
entity: wire/src/lib.rs
description: Shared IPC contract (PROTOCOL 10, DeviceId, ControlId, Snapshot, Command) and TS mirror
---

# wire-contract

Single shared IPC schema between `sysvane-core` (`wire/`) and `sysvane-ui` (`desktop/src/wire.ts`). Verified 2026-12-21 against `2edc59b`.

## Why this shape

`sysvane-core` runs elevated with no WebView or async runtime; `sysvane-ui` runs unelevated. Sharing one tiny crate plus a tested TS mirror guarantees protocol mismatch refuses commands instead of misinterpreting fields.

## Shape

- `wire/src/consts.rs:17` — `PROTOCOL: u32 = 10` (mirrored at `desktop/src/wire.ts`).
- `wire/src/command.rs:6` — `DeviceId` (`Core`, `Fake`, `Monitor(u8)`, `Lcd`, `Rgb`, `Fan(u8)`).
- `wire/src/command.rs:21` — `ControlId` (`Enable`, `Profile`, `TakeControl`, `RgbScope`, `RgbAll`, `RgbDevice`, `RgbZone`, `BatteryLowThreshold`, `FanMode`, `FanCurve`, `FanSpeed(u8)`, `Vcp(u8)`, etc.).
- `wire/src/snapshot.rs` — `Snapshot` (includes `batteries: Vec<BatteryDevice>`), `Device` (includes `model`, `cards`, `busy`, `rgb_devices`, `fans: Vec<FanHeader>`), extended `RgbDevice` (`speed`, `direction`, `mode_caps`, `zones`).
- `wire/src/lib.rs` — sample snapshot and mirror test comparing Rust JSON output with `desktop/src/wire.ts`.

## Connected to

- **owns:** pipe names, `MAX_COMMAND_BYTES`, `TICK`, `PROTOCOL`
- **owned-by:** root Cargo workspace (`Cargo.toml`)
- **joins:** `core/src/ipc/commands.rs`, `core/src/modules/*`, `desktop/src/wire.ts`
- **looks-like-but-is-not:** `%ProgramData%\SysVane\<module>\*.toml` (on-disk module config, not wire schema)

## If you change this

- **Hits:** `desktop/src/wire.ts` (mirror test fails otherwise), `PROTOCOL` bump in both `wire/src/consts.rs` and `desktop/src/wire.ts`, affected module `set()`/`controls()`, and UI callers (`Devices.tsx`, `Rgb.tsx`, `Lcd.tsx`).
- **Does not hit:** `core/src/modules/fan/` (currently unwired ghost module), `docs/releases/`.

## Surfaces

| Surface | Role |
|---|---|
| `sysvane-core` | Serializes `Snapshot`, deserializes/validates `Command` |
| `sysvane-ui` (`desktop/src/wire.ts`) | Parses `Snapshot`, sends `Command` via `lib/host.ts` |

## See

- Source: `wire/src/consts.rs`, `wire/src/command.rs`, `wire/src/snapshot.rs`, `desktop/src/wire.ts`
