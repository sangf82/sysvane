---
title: "Displays becomes Devices, grouped by category; monitor settings split into General and Advanced; GPU scaling goes through the OS first"
author: Sangf82
date: 2026-11-17
branch: main
cost: { minutes: 2, tokens: 1775 }
id: l-1b052e0a
scope: repo
status: active
replaces: l-7c3da972
src: agent
touches:
  - docs/handoff.md
  - core/src/modules/monitor/vcp.rs
  - core/src/modules/monitor/profile.rs
---

## Decided
- The page is Devices, not Displays. The grid groups by category (Display, Cooling); only categories with a device show. Mouse, Keyboard and Headphone are added when a module exists, not as empty groups. Category is derived in the UI from the device kind, no wire field.
- Monitor detail has two tabs. General: resolution, refresh rate, orientation, brightness, contrast. Advanced: colour (monitor/GPU switch stays inside it), picture extras, and generic controls drawn from the capability scan by value type (range = slider, two values = switch, list = dropdown). Profiles, the keep-or-revert alert and the error line stay outside the tabs.
- Scaling is done on the GPU side for NVIDIA and AMD. Try the Windows display-config path first (one vendor-neutral code path); NVAPI/ADLX only if the OS path cannot choose GPU scaling. Route it through the keep-or-revert countdown.
- Generic monitor controls (extras in core/src/modules/monitor/vcp.rs, `offered`) come in two kinds, range and list; kind comes from a per-code name table, never from how many values a monitor declares. A boolean kind is added only with the first real boolean code.
- Gamma (0x72) is left out of vcp.rs: per ddcutil's feature table it is a composite selector (absolute/relative per channel, plus a mode that disables gamma correction), not a list of curves. Sharpness (0x87) is a range only when the monitor declares no value list for it, because in MCCS 2.0 it selects an algorithm.
- Profile apply in core/src/modules/monitor/profile.rs writes picture mode (0xDC, 0xB6) first, then the preset, then continuous codes, so a mode change cannot reset values written before it.
- GPU scaling gets a read-only probe first (core/src/modules/monitor/scaling.rs, `--probe-scaling`; vendor DLLs loaded only then). The write batch starts only if the probe's values move with the vendor control panel.

## Tried and ruled out
- Stacking monitor and GPU colour groups in one panel: read as duplicate settings (see the colour-source learning).
- Empty Mouse/Keyboard/Headphone groups: nothing to show.
- Reading the ADLX vtable by C++ class order: base-interface slots shift the index, and one slot too high on the scaling interface turns a read into a write. Use the C `*Vtbl` structs; scaling.rs has no constant for the setter.

## Watch out
- Whether NVIDIA and AMD drivers honour a display-config scaling write was not checked. The dev PC is hybrid (AMD iGPU plus NVIDIA dGPU), so one vendor's path cannot be hand-checked.
- Monitor-side scaling over DDC has no entry in the write allowlist; adding one is a hardware-safety change and needs the advisor.
In the code: the page is Displays.tsx; the allowlist is vcp.rs; mode.rs calls only ChangeDisplaySettingsExW.
- Scaling revert must restore the saved scaling value in the core; the resolution revert in mode.rs (ChangeDisplaySettingsExW) does not.
In the code: docs/devices/monitor/gpu-scaling.md holds the API research.
