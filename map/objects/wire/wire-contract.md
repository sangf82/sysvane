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
- `wire/src/id.rs` — validated `StableId` (never panics on truncation, preserves `#child` suffix) and `SettingKey` (`[a-z0-9_.-]`, 1..=64 bytes).
- `wire/src/command.rs` — `DeviceId` (`Core`, `Fake`, `Monitor(u8)`, `Lcd`, `Rgb`, `Fan(u8)`, `Id(StableId)`), `ControlId` (adds `Setting(SettingKey)`).
- `wire/src/snapshot.rs` — `Snapshot` (includes `batteries: Vec<BatteryDevice>`), `Device` (includes `#[serde(default)]` `capabilities`, `connection`, `stable`, `parent`), extended `Extra`/`ExtraKind` (`Range | List | Toggle`, `#[serde(default)]` `key`, `choices`, `min`, `max`, `step`, `unit`, `read_only`). Backwards-compatible with `3977ee7` JSON.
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
