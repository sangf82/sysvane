# Levita Vision LCD protocol (observed)

Source: USBPcap captures of the original TRCC 2.1.6.0, 2026-11-17, device `87AD:70DB` ("USBDISPLAY", WinUSB, bus address 5 at capture time). Files are in `captures/lcd/` (gitignored, not in the repo). Everything below is observation, not a vendor spec.

## Device

- Vendor-bulk, one configuration, one interface (class `ff`), two bulk endpoints: `0x01` OUT and `0x81` IN, 512 byte packets.
- The GET_DESCRIPTOR and SET_CONFIGURATION packets at the start of the other captures are what `--inject-descriptors` writes, not TRCC traffic. `startup.pcap` (TRCC launched after the capture began, no injection) shows the real start: a handshake, then frames.

## Handshake (startup.pcap, observed once)

1. Host to OUT `0x01`, 64 bytes: magic `12 34 56 78`, command `0`, zero, with u32 `1` at offset 56. (Frames carry `2` at offset 56.)
2. Host reads IN `0x81` (64 bytes). Reply: magic, then ASCII `SSCRM-V3` at 4..11, then values: offset 20 `90 4b 90 95`, 24 `0x40`, **28 `0x20` (32)**, 32 `0x0f`, 36 `3`, 40 `3`, 44 `1`, 56 `1`.
3. Frames follow at once.

PM and SUB: per `docs/research/2026-11-08-armoury-replacement-plan.md` section 6.1 (third-party notes, not verified), PM is byte 24 and SUB is byte 36 of the reply. Here PM = `0x40` (64) and SUB = 3, so this panel is not PM 32 or 50 (the RGB565, command 3 panels that AGENTS.md says to stop on). The `0x20` at offset 28 is not PM. The same notes say the reply is valid when byte 24 is non-zero, and that PM and SUB decide resolution and encoding; this capture shows 1600x720 JPEG with command 2.

## Frame (the only command seen)

One bulk OUT transfer to `0x01` per frame: a 64 byte header, then a JPEG.

| Offset | Size | Value |
|---|---|---|
| 0 | u32 | `0x78563412` magic (bytes `12 34 56 78`) |
| 4 | u32 | `2` command (the only value seen in all captures) |
| 8 | u32 | `1600` width |
| 12 | u32 | `720` height |
| 16 to 55 | | zero |
| 56 | u32 | `2` (image format; JPEG here) |
| 60 | u32 | JPEG length in bytes |
| 64 | | JPEG data (`ff d8` ... `ff d9`, JFIF) |

Each frame OUT completes with a zero length IN completion. Apart from the handshake reply, no data from the device was seen.

## Cadence

- Idle (theme on screen): a frame about every 159 ms (min 153, max 187), frame size about 176 KB.
- GIF background: about every 70 ms.
- TRCC keeps sending the same image; the plan's 150 ms resend matches.

## What was not seen

- Brightness: no separate command. In `brightness.pcap` only frames changed (smaller JPEGs, 18 KB), so TRCC applies brightness to the image before sending. SysVane should do the same.
- Angle: not captured (TRCC 2.1.6.0 crashes at 90 degrees). Assume the image is rotated before sending until a capture shows otherwise.
- No OTA, firmware or other command types appeared. Commands seen: `0` (handshake) and `2` (frame) only.

## Rules for SysVane (from AGENTS.md)

- The send function is an allowlist: only a frame with magic, command `2`, size 1600x720 (or what the owner later approves), format `2` and a JPEG length that matches the transfer. Anything else, including command types 4 and 5, is refused.
- Stop-on-PM 32/50: the module reads the handshake reply, takes PM from byte 24, and refuses to send any frame if PM is 32 or 50, or if byte 24 is zero (reply not valid). It also refuses unless PM is 64 with SUB 3, the only pair captured (allowlist). A refusal latches: no new handshake until a resume or device change. Resolution comes from the PM, never guessed. First-run note: the firmware reverts to the logo about 2 to 3 s after the last frame, so a single test frame flashes and goes back; that is expected.
- Other command types named in the third-party notes (3 Logo, 6 Rotate, 7 Screen Settings, 8 Backlight, 9 Logo State, 4 OTA, 5 Upgrade State) were not seen in any capture and stay refused.
- Never send during an unverified state; do not send before the host sequence above has succeeded.

## Module behaviour (core)

- The LCD module is off by default (`lcd.toml`, `enabled = false`). Only the `Enable` control opens the device. The render thread and the preview file need no device: `Preview` alone renders and writes `preview.jpg`, with 0 connects, 0 handshakes and 0 frames.
- Toggling `Enable` off and on clears a latched handshake refusal (PM 32/50, unknown PM or SUB, bad reply). Each deliberate owner click therefore costs one more handshake (one identity read) and nothing else. A refusal never retries by itself.
- The resend stops when the renderer's heartbeat is older than about 5 s (the panel falls back to its logo) and the device reports failed once.
- Files live in `%ProgramData%\SysVane\lcd` (`lcd.toml`, `preview.jpg`, `themes\`). The core creates it with SYSTEM and Administrators full, Users read and execute, inheritance cut. It refuses a folder that is a link, or (when elevated) that an administrator or SYSTEM does not own; the LCD then stays off and the log says why.
- Import and export are out of scope for this milestone. An administrator copies a theme folder into `lcd\themes`, then sends `Scan`. The UI cannot write there, and the core takes no UI-supplied path.

## JPEG structure TRCC sends (all captured frames, 500+)

One structure in theme, startup, gif, idle and brightness: SOI, APP0 JFIF 1.1 (units 1, 96x96 dpi, no thumbnail), DQT 0 and DQT 1 as separate segments (the libjpeg quality 95 tables: luminance starts `2 1 1 1 1 1 2 1`, chroma `2 2 2 2 2 2 5 3`), SOF0 baseline 8 bit 1600x720 with components 1, 2, 3 at 2x2, 1x1, 1x1 (4:2:0), four standard DHT (12, 162, 12, 162 codes), no DRI, one SOS (components 1, 2, 3; spectral 0 to 63), EOI. Captures are cut at the 65535 byte snap length, so only the headers of big frames are complete in them. `core/src/modules/lcd/jpegcheck.rs` reads them (`cargo test -p sysvane-core capture_structure -- --ignored --nocapture`); the renderer's test `our_frames_have_the_structure_of_trccs` asserts the same structure for what we send.

The first SysVane frames used the `image` crate's encoder: JFIF 1.2 with aspect-ratio density, SOF before DQT, components numbered 0 to 2, 4:4:4, quality 85. The panel then showed ghosts of the previous TRCC content. The structure now matches TRCC's byte for byte in every header; the ghosts were then found to be image retention of the panel itself (2026-11-17): they show on light flat backgrounds and not on dark ones, survive Enable off and on, show the time-averaged static layout of TRCC (its CPU/GPU rows) and the standby logo, and are still seen when TRCC itself drives the panel. Host side matches TRCC (headers, 150 ms resend, zero-length packet, JPEG structure, frame size). No protocol change removes it; the remedy is to run full-screen solid colours for a while.
