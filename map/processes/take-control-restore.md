---
type: process
status: verified
consumes:
  - ../objects/desktop/devices-ui.md
  - ../objects/core/rgb.md
  - ../objects/core/trust-ipc.md
produces:
  - ../objects/runtime/system-runtime.md
---

# take-control-restore

Temporarily stops competing RGB services and Windows Dynamic Lighting so OpenRGB can own the buses for this session, then restores them cleanly on `Restore`. Verified 2026-12-21 against `2edc59b`.

## Input → Movement → Output

Input: user confirms the `Take control` Alert dialog (`ControlId::TakeControl`, `Bool(true)`) or clicks `Restore` (`Bool(false)`). Movement: `Rgb` checks `trust::refusal()`, scans SCM services + Dynamic Lighting (`fail-closed`), stops/restarts **only** names allowed by `conflicts::owns_bus`, and persists each change to `rgb.toml` immediately. Output: `Device.modes` updates with remaining blockers and `TakeControl` text summarizes what SysVane holds for revert even after restart.

## Why this shape

Writing to SMBus/HID RGB while `LightingService` or `SONiXDDRService` holds the bus corrupts writes. Persisting every stopped service immediately prevents stranding user software if a later step fails or the core restarts.

## Steps

1. User confirms dialog in `desktop/src/components/Rgb.tsx`.
2. `Rgb::take_control` (`core/src/modules/rgb/mod.rs:218`) checks `trust::refusal()` and calls `conflicts.scan()`.
3. Stops each matched service via `conflicts.stop_service` (checked by `check_owned` against `OWNERS`/`WORDS` at `core/src/modules/rgb/conflicts.rs:22-30`), saving `rgb.toml` after each stop.
4. Disables Windows Dynamic Lighting only if it was `On`, saves `rgb.toml`, refreshes blockers, and auto-resumes if `enabled`.
5. `Rgb::revert_control` (`core/src/modules/rgb/mod.rs:258`) refuses while OpenRGB runs, turns `enabled = false`, restarts stopped services in reverse order, re-enables Dynamic Lighting if SysVane turned it off, and keeps any failed item in `rgb.toml`.

## If you change this

- **Hits:** `core/src/modules/rgb/conflicts.rs`, `core/src/modules/rgb/mod.rs`, `core/src/modules/rgb/config.rs`, `desktop/src/components/Rgb.tsx`.
- **Does not hit:** `core/src/modules/monitor/*`, `core/src/modules/lcd/*`.

## Surfaces

| Surface | Role |
|---|---|
| `desktop/src/components/Rgb.tsx` | Confirm dialog + Restore button (admin required) |
| Windows SCM / `HKCU\Software\Microsoft\Lighting` | Target services and Dynamic Lighting switch |

## See

- Objects: [rgb](../objects/core/rgb.md), [system-runtime](../objects/runtime/system-runtime.md)
- Source: `core/src/modules/rgb/mod.rs`, `core/src/modules/rgb/conflicts.rs`
