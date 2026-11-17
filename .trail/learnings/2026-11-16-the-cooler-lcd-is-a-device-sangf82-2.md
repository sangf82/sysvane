---
title: The cooler LCD is a device on the Displays page; its protocol comes from captures and the send guard is an allowlist
author: Sangf82
date: 2026-11-16
branch: main
cost: { minutes: 51, tokens: 472621 }
id: l-928abb35
scope: repo
status: active
replaces: l-15d3ceb8
src: agent
touches:
  - docs/devices/lcd/protocol.md
  - docs/handoff.md
  - docs/research/2026-11-08-armoury-replacement-plan.md
---

## Decided
- The AIO LCD (Levita Vision) is one more device on the existing Displays page, not a separate page (owner request). Background is an image or GIF only (no video, low-RAM core) with an overlay of PC values (CPU, GPU, RAM); 3 minimal built-in themes.
- The protocol comes from a USB capture of the original app, not from probing. The device does reply once: a handshake (64 byte request, command 0; 64 byte reply with PM at byte 24 = 64 and SUB at byte 36 = 3). Frames are command 2, 1600x720, a JPEG after a 64 byte header, resent about every 150 ms; the original app sends a zero-length packet exactly when a frame length is a multiple of 512.
- The send guard is an allowlist, not a denylist: handshake request, then only frames of the observed format, and only after a reply with PM 64 and SUB 3. OTA (4, 5) and every other command type are refused; PM 32/50 stop. Brightness has no command, so the image is dimmed before sending; rotation is done in software (not captured, the original app crashes at 90 degrees).
- LCD process model: a dedicated thread under the module host watchdog; a stuck transfer is reported, not killed; use a supervised child only if a write ever ignores its timeout.
- Frames must be encoded like the original app: baseline, 4:2:0, quality 95, JFIF 1.1 96 dpi, DQT before SOF, component ids 1, 2, 3, no restart interval. A different stream left ghosts of the old app's image on the panel (suspected, not yet confirmed on the panel). A test compares our frames against constants taken from the captures and decodes them back.
- The LCD folder under ProgramData is created by the core as admin-only. A normal user can create files and folders in the parent, so a planted junction would make the elevated core write or delete through it.

## Tried and ruled out
- Treating the descriptor packets at the start of a capture as the app's init: they come from the capture tool's option that replays descriptors of an open device. The real init was only visible in a capture that starts before the app launches (no injection).
- `--devices 13` (the Port number from the tool's menu): captured nothing. It takes the bus address (5 here), not the port.
- Force-killing the capture: lost buffered packets and left 0 or 24 byte files. Stop with a console Ctrl+C.
- Capturing the whole USB root hub: keystrokes end up in the file; capture only the LCD address.
- A denylist guard, and a fake transport to learn whether WinUSB hangs (a fake cannot show that; measure on the owner's PC).
- The device lookup first used a USB device list and asked it for interfaces: that list holds devices only, so the lookup always said "not found". Read the interface GUID from the device key, then list interfaces by that GUID.
- A fake transport cannot show these problems; the first run on the real panel found the lookup bug.

## Watch out
- An idle capture is empty unless the original app is running.
- The original app and its startup task must be fully off while SysVane drives the LCD; the first real send is one frame with the owner watching, run by the owner, never an agent.
- Check a module restart cannot open a second handle on the pipe while a stuck write holds the old one.
In the code: docs/devices/lcd/protocol.md, core/src/modules/lcd/{frame,mod,usb}.rs, captures in captures/lcd/ (gitignored); capture command `USBPcapCMD.exe -d \.\USBPcap1 --devices 5 -o <file>`.
- Same unsafe pattern exists in older modules (config dir, monitor profiles, log folder): not fixed here.
In the code: core/src/modules/lcd/{render,secure,usb}.rs, docs/devices/lcd/protocol.md.
