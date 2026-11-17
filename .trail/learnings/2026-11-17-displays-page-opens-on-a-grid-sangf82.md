---
title: "Displays page opens on a grid of devices grouped as monitors and cooler, then a narrow device list beside the main screen"
author: Sangf82
date: 2026-11-17
branch: main
cost: { minutes: 8, tokens: 21236 }
id: l-7c3da972
scope: repo
status: active
src: agent
touches:
  - Cargo.lock
  - core/Cargo.toml
  - core/src/main.rs
  - core/src/modules/config.rs
  - core/src/modules/devices.rs
  - core/src/modules/lcd/display.rs
  - core/src/modules/lcd/frame.rs
  - core/src/modules/lcd/jpegcheck.rs
  - core/src/modules/lcd/mod.rs
  - core/src/modules/lcd/render.rs
---

## Decided
Users could not tell monitors from the cooler LCD: same glyph, same card, raw "PM 64, SUB 3". The page becomes a landing grid grouped Monitors and Cooler (USB), with a distinct LCD glyph; opening a device shows a narrow collapsible second-level list beside the main screen. One device only: skip the landing. LCD gets one tab level (Theme, Layout, Playback). Built in four steps, one at a time, owner tests by hand between steps.

## Tried and ruled out
Reviewing with agent-desktop alone: headless clicks on device cards do not change the selection, so Display 2 and the LCD view cannot be captured; LCD findings came from the code. A frontend-ui agent that starts the app itself launched it wrongly and the UI never came up: the owner starts the app, the agent only snapshots.

## Watch out
In the code: docs/ui-review.md holds the findings and the agreed structure; desktop/src/pages/Displays.tsx and desktop/src/components/Lcd.tsx. DESIGN.md bans gradients but the slider track uses linear-gradient.
