---
type: object
cluster: core
universe: live
status: verified
entity: core/src/modules/rgb/mod.rs
description: OpenRGB 1.1 CLI module with TakeControl/Restore service allowlist and 3-scope lighting
---

# rgb

RGB lighting module (`DeviceId::Rgb`), driving external `openrgb.exe` (GPL-2.0, out-of-process) with `TakeControl` / `Restore` over competing services and Windows Dynamic Lighting. Verified 2026-12-21 against `2edc59b`.

## Why this shape

Multiple suites touching SMBus/HID RGB buses corrupt writes; OpenRGB also prints CLI errors to stdout while exiting 0 and skips 0-LED Addressable headers. One guarded `apply_current` enforces conflict checks, trust checks, and `first_cli_error` detection.

## Shape

- `core/src/modules/rgb/mod.rs:96` — `apply_current()` (enabled → not running → trust → conflict scan → action).
- `core/src/modules/rgb/mod.rs:218` / `:258` — `take_control()` and `revert_control()` (reverse restart order, persists stopped list in `rgb.toml`).
- `core/src/modules/rgb/backend.rs:124-136` — `list_devices()` runs `--list-detailed`, checks `first_cli_error(&body)`, auto-sizes 0-LED Addressable headers to 32 LEDs, never kills overrun children.
- `core/src/modules/rgb/conflicts.rs:22-30` — allowlist `OWNERS` + `WORDS` checked inside `stop_service`/`start_service`; fail-closed on SCM error.
- `core/src/modules/rgb/config.rs` — `rgb.toml` validation (`valid_mode`, `valid_hex_color`, `valid_brightness`, `valid_name`).

## Connected to

- **owns:** `rgb.toml`, `.orp` profile discovery, service stop/restore state
- **owned-by:** `Host` (`core/src/modules/devices.rs`)
- **joins:** `desktop/src/components/Rgb.tsx`, `core/src/system/trust.rs`, `desktop/src-tauri/installer-hooks.nsh`
- **looks-like-but-is-not:** `docs/_archive/rgb-phase1-design.md` (superseded pre-code spec)

## If you change this

- **Hits:** `core/src/modules/rgb/*`, `desktop/src/components/Rgb.tsx` (`COLORLESS_MODES` must match `is_colorless_mode` in `backend.rs`), `desktop/src/lib/i18n.ts`, `desktop/src/wire.ts`.
- **Does not hit:** `core/src/modules/lcd/*`, `core/src/modules/monitor/*`, `core/src/modules/fan/`.

## Surfaces

| Surface | Role |
|---|---|
| `desktop/src/components/Rgb.tsx` | 3 tabs (`All devices` / `Per device` / `Profile`), Take control dialog, Apply spinner/badges |
| `C:\Program Files\OpenRGB\openrgb.exe` | Spawned child process (elevated + `trust::trusted_file`) |

## See

- Source: `core/src/modules/rgb/mod.rs`, `core/src/modules/rgb/backend.rs`, `core/src/modules/rgb/conflicts.rs`
- Research: `docs/devices/rgb/research.md`
