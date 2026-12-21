---
type: object
cluster: core
universe: live
status: verified
entity: core/src/modules/lcd/mod.rs
description: Thermalright Levita Vision 360 USB LCD (87AD:70DB) with WinUSB, OTA guard, and 3x silent reconnect
---

# lcd

Cooler LCD module (`DeviceId::Lcd`, `Display<T>` / `Lcd<T>`) for the Thermalright Levita Vision (`87AD:70DB`). Verified 2026-12-21 against `2edc59b`.

## Why this shape

USB firmware `87AD:70DB` stalls if killed mid-frame or sent OTA commands. One guarded `frame::send` enforces the packet allowlist, `WinUsb_ResetPipe` clears stuck endpoints, and `just_recovered` prevents healthy ticks from wiping unrelated `set()` errors.

## Shape

- `core/src/modules/lcd/frame.rs:163` — single guarded frame sender (blocks OTA command types 4/5 and panel PM 32/50).
- `core/src/modules/lcd/mod.rs` — `RECONNECT = 4s`, `SILENT_RETRIES = 3`, `just_recovered` flag so `clear_error()` fires only on reconnect or stall recovery.
- `core/src/modules/lcd/usb.rs` — WinUSB transport with `WinUsb_ResetPipe` on `0x01`/`0x81`.
- `core/src/modules/lcd/display.rs` — `Display<T>` (themes, carousel, image/GIF upload, draggable cards, preview).
- `core/src/modules/lcd/jpegcheck.rs:174` — reads gitignored `captures/lcd/*.pcap` for structure tests.

## Connected to

- **owns:** USB handshake/OTA guard, frame slot, theme rendering, preview lease
- **owned-by:** `Host` (`core/src/modules/devices.rs`)
- **joins:** `desktop/src/components/Lcd.tsx`, `desktop/src/components/BgEditor.tsx`, `desktop/src-tauri/src/lcd.rs`
- **looks-like-but-is-not:** `core/src/modules/monitor/` (desktop monitors)

## If you change this

- **Hits:** `core/src/modules/lcd/*`, `desktop/src/components/Lcd.tsx`, `desktop/src/components/BgEditor.tsx`, `docs/devices/lcd/protocol.md`.
- **Does not hit:** `core/src/modules/rgb/*`, `core/src/modules/monitor/*`.

## Surfaces

| Surface | Role |
|---|---|
| `desktop/src/components/Lcd.tsx` | Theme, card drag/resize, brightness, carousel, preview |
| `captures/lcd/*.pcap` | Offline capture fixtures used by `jpegcheck.rs` |

## See

- Source: `core/src/modules/lcd/mod.rs`, `core/src/modules/lcd/frame.rs`, `core/src/modules/lcd/usb.rs`
- As-built doc: `docs/devices/lcd/protocol.md`
