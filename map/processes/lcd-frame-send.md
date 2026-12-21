---
type: process
status: verified
consumes:
  - ../objects/core/lcd.md
produces:
  - ../objects/core/lcd.md
---

# lcd-frame-send

Renders a Levita Vision LCD frame off-thread, validates it through the OTA allowlist, sends it over WinUSB, and recovers silently from transient USB drops. Verified 2026-12-21 against `2edc59b`.

## Input → Movement → Output

Input: latest JPEG frame pushed into `Frames` plus renderer `Heartbeat`. Movement: `Lcd::tick` resends every 150 ms through `frame::send` (`Guarded<T>`), clears stalled endpoints via `WinUsb_ResetPipe` on reconnect, retries silently 3 times (`RECONNECT = 4s`), and sets `just_recovered` only on actual recovery. Output: panel displays the frame; transient disconnects stay quiet until 4th consecutive failure, while `set()` errors stay visible.

## Why this shape

`87AD:70DB` firmware hangs on interrupted transfers and ignores commands if reconnected faster than ~3 s. Separating rendering from the resend loop ensures a slow JPEG never blocks hardware timing or the watchdog.

## Steps

1. Renderer pushes JPEG via `Frames::push` (`core/src/modules/lcd/mod.rs`), validated immediately by `frame::build`.
2. `Lcd::send_latest` checks `Heartbeat` (`STALL = 5s`) and forwards via `Guarded::send` (`core/src/modules/lcd/frame.rs:163`).
3. On transient USB error, `Lcd` marks disconnected, waits `RECONNECT = 4s`, and tries `SILENT_RETRIES = 3` times before reporting an error.
4. `WinUsb::connect` (`core/src/modules/lcd/usb.rs`) calls `WinUsb_ResetPipe` on `0x01`/`0x81`.
5. Successful reconnect or stall resume sets `just_recovered = true` for one tick so `Host` clears the transient error without wiping `set()` errors.

## If you change this

- **Hits:** `core/src/modules/lcd/{mod,frame,usb,display}.rs`, `docs/devices/lcd/protocol.md`.
- **Does not hit:** `core/src/modules/monitor/*`, `core/src/modules/rgb/*`.

## Surfaces

| Surface | Role |
|---|---|
| `87AD:70DB` (WinUSB) | Target cooler LCD panel |
| `desktop/src/components/Lcd.tsx` | Preview lease and theme/card editing |

## See

- Objects: [lcd](../objects/core/lcd.md)
- Source: `core/src/modules/lcd/mod.rs`, `core/src/modules/lcd/frame.rs`, `core/src/modules/lcd/usb.rs`
