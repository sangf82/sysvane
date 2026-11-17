---
title: Card size is stored as a decimal in themes but reported to the UI as a whole number
author: Sangf82
date: 2026-11-17
branch: main
cost: { minutes: 33, tokens: 502308 }
id: l-c8e1d7b2
scope: repo
status: active
src: agent
touches:
  - core/src/modules/lcd/theme.rs
  - core/src/modules/lcd/render.rs
  - core/src/modules/lcd/display.rs
  - wire/src/command.rs
  - desktop/src/components/Lcd.tsx
  - desktop/src/styles.css
  - desktop/src/lib/i18n.ts
  - docs/handoff.md
  - wire/src/snapshot.rs
  - desktop/src/wire.ts
---

## Decided
Card resize goes through the existing move command as an optional fourth field, and the size is kept as a decimal in the theme. The UI only ever sends whole numbers.
The LCD background is chosen with an upload button that opens the system file dialog. The UI sends only the chosen path; the core opens the file itself, checks it and copies it into its themes folder. This replaces the earlier rule that the core never reads a path the UI sends, and the typed-path field.
Turning the preview on makes the core draw again on its next update, and the UI polls every 200 ms until the first picture arrives, then once a second. The UI also keeps the last picture between visits, so reopening the page shows it at once.
The old TRCC overlay and logo ghost seen on the cooler LCD is treated as image retention of the panel itself. SysVane does not try to fix it in the protocol. The remedy is full-screen solid colours for a while.
The retention ghost on the cooler LCD is accepted for now: use dark backgrounds, where it does not show. It is noted for later, not a blocker for closing the LCD milestone.
When the core is elevated it locks every folder it uses under the data folder (root, config, logs, lcd, lcd themes) to administrators and SYSTEM, with Users read only, creates missing ones that way, re-locks the ones that exist, and refuses a tree that holds a link or a folder not owned by an administrator or SYSTEM. A refusal stops all writes to the data folder (the log too) and keeps the LCD off. Unelevated runs only refuse links.

## Tried and ruled out
Adding a separate resize control: it would have meant a new control id on both sides of the wire for one field. The first test run failed to compile because the test compared the reported size with a decimal literal; the reported size is an integer.
- A per-user image folder written directly by the UI: needs no administrator, but reopens the link-in-a-shared-folder escalation hole that made the themes folder administrator-only.
- Keeping the typed relative path and only adding a Browse button: still unusable for a normal user, since the themes folder is not writable by them.
- Sending the file bytes over the command pipe: the pipe line is limited to 512 bytes and images go up to 8 MB.
Keeping the preview file on disk when the preview is turned off, so it shows instantly: it would show a stale picture, and the core's rule is that it leaves no file while idle.
- Host side differences: the frame header, resend cadence, zero-length packet, JPEG structure and frame size all match TRCC in the startup capture, and the log shows no send errors.
- Another process writing to the panel: TRCC was not running; the only core processes are the main one and its GPU and temperature workers.
- Clearing the panel first or varying the frames: TRCC does neither, so it would have been a guess.
Running solid-colour GIFs for a few hours made the ghost only slightly lighter; it stayed clearest on grey, white and red and least on blue and black. It had not got worse over a long time, which points to permanent or very slow-fading retention.
- Fixing only `write_atomic` in config: it covers new folders but leaves every existing install open, because the folders made earlier inherit rights that let any user create entries in them.
- Re-locking with `SetNamedSecurityInfo` on the root: it propagates inherited rules to children, so a link planted earlier would pass the new ACL on to whatever it points at.

## Watch out
In the code: `Card.size` is `f32` in core/src/modules/lcd/theme.rs, but `LcdCard.size` is `u32` in wire/src/snapshot.rs. A decimal size is therefore truncated in what the UI sees. Keep test assertions on reported sizes as integers.
In the code: `import_background` in core/src/modules/lcd/display.rs accepts only a local drive path (no `\` share or device path), a png/jpg/gif extension, matching first bytes, a regular file, at most 8 MB; it writes `themes/imported/bg.<ext>` and then goes through the normal `background` path check. The core must run as administrator to write there; otherwise the error is shown in the LCD banner. The `imported` folder is not a theme: scan skips it and a theme cannot be saved under that name. The dialog is `lcd_pick_image` in desktop/src-tauri/src/lcd.rs. Earlier LCD learnings still say the core never reads UI paths; this one supersedes that.
In the code: `Renderer::update` in core/src/modules/lcd/render.rs skips drawing when the shown texts are unchanged, and the preview is only encoded while drawing, so a preview turned on later waited for the next change (a digit or the minute) before the first picture. `set_preview` now clears `key` and `drawn`. The first build error of this change was only an unused argument in the new background editor, nothing to learn from it.
In the code: the evidence is in docs/devices/lcd/protocol.md. The ghost shows on light flat backgrounds and not on dark ones, survives toggling Enable, shows the time-averaged static layout of TRCC's rows and the standby logo, and is still seen when TRCC itself drives the panel. Running TRCC with its usual theme hides it only because it draws the same layout. A plain light theme is the way to see it. A power-off test was not done.
In the code: a refresh mode would be a new control handled in `Display::set` in core/src/modules/lcd/display.rs; the evidence is in docs/devices/lcd/protocol.md. Not tried: a fast white/black flashing GIF for 20 to 30 minutes, a power-off test, and replacing the module under warranty. A one-click refresh button writes to the panel, so it needs the owner's go-ahead and an advisor pass first.
In the code: `prepare` and `relock_handle` in core/src/system/trust.rs. Each folder is opened as itself (open-reparse-point), checked through that handle, its ACL set on that handle only, and its entries listed after it is locked. `config::write_atomic` removes any stale `.tmp` and creates it new; the log moves a planted log file aside. The re-lock path was only compiled here, never run elevated: run `cargo test -p sysvane-core trust` from an admin terminal. A data folder made by an unelevated dev run belongs to the user, so the elevated core refuses it; delete it once.
