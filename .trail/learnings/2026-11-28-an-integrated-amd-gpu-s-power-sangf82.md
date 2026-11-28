---
title: "An integrated AMD GPU's power reading is left out because it reported 130 W while idle"
author: Sangf82
date: 2026-11-28
branch: main
cost: { minutes: 4, tokens: 43294 }
id: l-6dccba23
scope: repo
status: active
src: agent
touches:
  - docs/handoff.md
  - desktop/src/styles.css
  - desktop/src/components/Flyout.tsx
  - desktop/src/lib/host.ts
  - desktop/src-tauri/src/window.rs
  - desktop/src-tauri/src/lib.rs
  - desktop/src-tauri/src/core_proc.rs
  - core/src/system/tray.rs
  - desktop/src/pages/Overview.tsx
  - core/src/sensors/gpu.rs
---

## Decided
GPU power is not reported for an integrated GPU. The AMD path (ADLX) read 130 W on the Ryzen 9 9900X's Radeon Graphics at 0% load and 51 C, which cannot be the graphics part alone; it is probably package power. Discrete GPUs keep their reading.
A Tauri command that waits (such as the UAC prompt) must be `async` and use `spawn_blocking`, because a plain `fn` command runs on the main thread and freezes the window. To try the app without `tauri dev`, build with `npm run tauri build -- --debug --no-bundle` (UI embedded, no localhost:1420) and start `target\debug\sysvane-core.exe` from an administrator terminal.

## Tried and ruled out
Hiding it in each page: Overview, Performance and the history series all read `power_w`, so one fix in the core covers them. Not checked: which ADLX metric (board power or power) returned the number; both should be logged side by side before showing power for an integrated GPU again.
Reading a tray click that does nothing as a flyout bug: the cause was the core skipping any click while a UI process existed, even a minimized one, so it raises that window instead. Packaging locally to test the installed path: it needs the signing key in `TAURI_SIGNING_PRIVATE_KEY` and a UAC click.

## Watch out
The clippy failure seen in the same session was an unrelated bad import in the tray code (`BOOL` is a plain `i32` in windows-sys 0.61), not this change.

In the code: core/src/sensors/gpu.rs (`power_w` filter in the ADLX sample), desktop/src/pages/Overview.tsx, desktop/src/lib/series.ts.
A debug build ignores the "SysVane Core" scheduled task and starts the core directly, so "Restart as administrator" cannot grant admin there; only an installed build can verify it. `tauri dev` serves the UI from localhost:1420, so a flyout opened after the dev window closes shows "localhost refused to connect".

In the code: desktop/src-tauri/src/core_proc.rs (`restart_core_elevated`, `start`), core/src/system/tray.rs (`launch_ui`, `raise_window`).
