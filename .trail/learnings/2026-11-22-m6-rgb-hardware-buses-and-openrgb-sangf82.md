---
title: M6 RGB hardware buses and OpenRGB vs LampArray boundaries
author: Sangf82
date: 2026-11-22
branch: main
id: l-1aa9a20b
scope: repo
status: active
src: agent
touches:
  - docs/handoff.md
  - core/src/sensors/cputemp.rs
---

Decided: inspect OpenRGB 1.0+ out-of-process CLI/SDK (--noautoconnect --profile, port 6742) first before writing native HID/SMBus drivers, preserving the GPL-2.0 process boundary and 0 MB idle RAM in sysvane-core. Board TUF B850M-PLUS WIFI Aura (0B05:19AF) exposes MI_00 WinUSB and MI_02 HID FF72:00A1 (no 0x59 LampArray); ROG Omni Receiver (0B05:1ACE) exposes MI_04 HID LampArray 0x59/0x01 alongside vendor MI_02/MI_03; Corsair CMH32GX5M2E6000Z36 DDR5 uses AMD PIIX4 SMBus (1022:790B) needing PawnIO SmbusPIIX4.bin (not AMDFamily17.bin in core/src/sensors/cputemp.rs). Ruled out: touching RGB buses while LightingService, ArmouryCrateService, CorsairDeviceControlService, SONiXDDRService, or Windows Dynamic Lighting (AmbientLightingEnabled=1) holds them, or copying GPL-2.0 OpenRGB / GPL-3.0 G-Helper code into SysVane.
