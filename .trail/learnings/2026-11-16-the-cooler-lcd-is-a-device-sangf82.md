---
title: "The cooler LCD is a device on the Displays page, its USB protocol comes from a capture, and the send guard is an allowlist"
author: Sangf82
date: 2026-11-16
branch: main
cost: { minutes: 29, tokens: 148107 }
id: l-15d3ceb8
scope: repo
status: active
src: agent
touches:
  - docs/handoff.md
  - docs/plan.md
  - docs/devices/lcd/protocol.md
  - core/src/modules/lcd/frame.rs
---

## Decided
- The AIO LCD (Levita Vision) is one more device on the existing Displays page, not a separate page (owner request).
- Protocol source is a USBPcap/Wireshark capture of the original TRCC, analysed by an agent. No code that sends to the device is written before the capture is analysed.
- The send guard is an allowlist: only command types seen in the capture and approved by the owner go out; types 4 and 5 are refused explicitly; stop on PM 32/50. Tests must prove an unknown type is refused.
- First release ships 3 minimal built-in themes (solid/gradient background, CPU/GPU/RAM cards). Image backgrounds only, video deferred (low-RAM core), pending owner OK.
- Capture only the LCD (bus address 5), never the whole root hub (it also carries keyboard and mouse). Raw captures stay in a gitignored folder.
- Angle is not captured: the original app crashes when set to 90 degrees. SysVane rotates the image itself unless a capture later shows a rotation command.
- The LCD `connect` only opens the device and sends nothing. The first send to real hardware is one frame with the owner watching, with the original app fully closed.
- The frame guard also caps the JPEG at 512 KB (observed frames are at most about 300 KB).

## Tried and ruled out
- Denylist guard (refuse only 4 and 5): nobody knows yet where the type and PM fields sit in the frame, so unknown types would pass.
- Fake transport to learn whether WinUSB hangs: a fake cannot show real stack behaviour. Decide conservatively (thread under the host watchdog, child process if a call cannot be abandoned) and measure on the owner's PC.
- Capturing the whole USB root hub: keystrokes end up in the file. Capture only the LCD's address.
- `--devices 13` (the Port number from the menu): captured nothing. The option takes the bus address, not the port.
- Force-killing the capture: lost buffered packets and left 0 or 24 byte files.
- Reading the GET_DESCRIPTOR and SET_CONFIGURATION packets at the start of every capture as the app's init: they come from the capture tool's option that replays descriptors of an already-open device. Whether a real init command exists is unknown until a capture starts before the app launches.

## Watch out
- Read-only check: `USB\VID_87AD&PID_70DB` is named USBDISPLAY, class USBDevice, service WINUSB (vendor-bulk, not HID). Unknown whether TRCC installed that binding; if so, uninstalling TRCC may leave SysVane to bind it.
- Re-apply after a device change, deferred from M3, belongs to this first module.
In the code: docs/plan.md M5, docs/handoff.md, future core/src/modules/lcd.
- Send a console Ctrl+C to stop it (attach to the capture process console and generate the event); killing it loses data.
- With the app idle the device sees no traffic, so an idle capture is empty unless the app is running.
In the code: `USBPcapCMD.exe -d \.\USBPcap1 --devices 5 --inject-descriptors -o <file>`; files in `captures/lcd/` (gitignored).
- The device sends nothing back, so the stop-on-PM 32/50 rule cannot be checked; the allowlist is the only guard.
- A stuck write is reported but not killed; check that a module restart cannot open a second handle and interleave frames.
In the code: `docs/devices/lcd/protocol.md`, `core/src/modules/lcd/frame.rs` (check, MAX_JPEG), `core/src/modules/lcd/usb.rs` (connect).
