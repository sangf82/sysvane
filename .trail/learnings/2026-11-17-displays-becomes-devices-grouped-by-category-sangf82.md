---
title: "Displays becomes Devices, grouped by category; monitor settings split into General and Advanced; GPU scaling goes through the OS first"
author: Sangf82
date: 2026-11-17
branch: main
cost: { minutes: 1, tokens: 1775 }
id: l-1b052e0a
scope: repo
status: active
replaces: l-7c3da972
src: agent
---

## Decided
- The page is Devices, not Displays. The grid groups by category (Display, Cooling); only categories with a device show. Mouse, Keyboard and Headphone are added when a module exists, not as empty groups. Category is derived in the UI from the device kind, no wire field.
- Monitor detail has two tabs. General: resolution, refresh rate, orientation, brightness, contrast. Advanced: colour (monitor/GPU switch stays inside it), picture extras, and generic controls drawn from the capability scan by value type (range = slider, two values = switch, list = dropdown). Profiles, the keep-or-revert alert and the error line stay outside the tabs.
- Scaling is done on the GPU side for NVIDIA and AMD. Try the Windows display-config path first (one vendor-neutral code path); NVAPI/ADLX only if the OS path cannot choose GPU scaling. Route it through the keep-or-revert countdown.

## Tried and ruled out
- Stacking monitor and GPU colour groups in one panel: read as duplicate settings (see the colour-source learning).
- Empty Mouse/Keyboard/Headphone groups: nothing to show.

## Watch out
- Whether NVIDIA and AMD drivers honour a display-config scaling write was not checked. The dev PC is hybrid (AMD iGPU plus NVIDIA dGPU), so one vendor's path cannot be hand-checked.
- Monitor-side scaling over DDC has no entry in the write allowlist; adding one is a hardware-safety change and needs the advisor.
In the code: the page is Displays.tsx; the allowlist is vcp.rs; mode.rs calls only ChangeDisplaySettingsExW.
