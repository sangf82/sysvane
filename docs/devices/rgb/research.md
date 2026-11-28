# M6 RGB Research: Hardware Inventory, Buses, Protocols, and Backend Options

Researched 2026-11-23 from live read-only device/service inspection on the owner's PC plus primary sources (OpenRGB 1.0/SDK docs, Microsoft USB HID LampArray docs, PawnIO.Modules, Corsair/ASUS docs). Nothing was written to RGB hardware.

## 1. Observed Hardware & Active Conflicts on This PC

From `Win32_BaseBoard`, `Win32_PhysicalMemory`, `Get-PnpDevice -PresentOnly`, `HKCU:\Software\Microsoft\Lighting`, `Win32_Service`, and `C:\Program Files (x86)\LightingService\LastProfile.xml`:

| Target device | Observed hardware / bus | Interface / Usage | Active competing owner | LEDs / zones observed |
|---|---|---|---|---|
| **Motherboard + AIO/case fans** (`ASUS TUF GAMING B850M-PLUS WIFI`) | USB `0B05:19AF` (`AURA LED Controller`) | `MI_00`: `WINUSB`<br>`MI_02`: `HidUsb`, Usage Page `0xFF72`, Usage `0x00A1` | `ArmouryCrateService`, `LightingService.exe` (Automatic) | `Mainboard_Master` + 3x `AddressableStrip` Gen2 headers (`argb_id` `0..2`, config count `120` in `LastProfile.xml`) |
| **ROG Azoth** & **ROG Keris II Ace** | USB `0B05:1ACE` (`ROG OMNI RECEIVER`)<br>Cached wired mouse PID `0B05:1B16` | `MI_00`: Keyboard (`0x01/0x06`)<br>`MI_01`: Mouse (`0x01/0x02`)<br>`MI_02`: Vendor (`0xFF00..0xFF02`)<br>`MI_03`: Vendor (`0xFFC0..0xFFC2`)<br>`MI_04`: **HID LampArray (`0x59/0x01`)**<br>(Wired `0B05:1B16&MI_03` also in WDL registry) | Windows Dynamic Lighting (`AmbientLightingEnabled = 1`), `LightingService` (`Keyboard`, `WDL_Mouse`) | Standard Dynamic Lighting (`WDL`) enabled; Omni multi-device routing on `MI_02`/`MI_03` |
| **Corsair Vengeance RGB DDR5** (`2x CMH32GX5M2E6000Z36`) | AMD PIIX4 SMBus `PCI\VEN_1022&DEV_790B` (`AMD SMBUS`) | SMBus / I2C (no native Windows user-mode API) | `CorsairDeviceControlService` (Running, Manual), `SONiXDDRService_x64.exe` (`Aac_SnDDR`, Automatic), `LightingService` (`GSkillDram`) | 10 LEDs per DIMM (`CMH` SKU), 20 LED entries (`led key="2".."21"`) in `LastProfile.xml` |

> **Critical bus-ownership rule (`docs/plan.md`):** SysVane must **never** touch any RGB bus while `LightingService.exe`, `ArmouryCrateService`, `CorsairDeviceControlService`, `SONiXDDRService`, or iCUE is running. Simultaneous writes cause Aura USB lockups (`0B05:19AF` dropping off USB) or SMBus `NACK`/controller hangs (`0xFF` reads requiring a full PSU power drain).

---

## 2. Protocol & Bus Findings per Device Class

### 2.1 Motherboard & Gen2 ARGB (`USB\VID_0B05&PID_19AF`)
- **Transport:** USB HID on `MI_02` (`UsagePage 0xFF72`, `Usage 0x00A1`), 65-byte reports prefixed with Report ID `0xEC` (config query `0xB0`, state/update `0x35`, `0x3B`, direct/commit `0x40`/`0x3F` in OpenRGB's `AsusAuraMainboardController`).
- **Persistence / Sleep:** Reports across B650/B850/AM5 Aura USB controllers indicate software/direct modes reset to default rainbow on sleep (`S3`) or shutdown unless hardware state is committed or re-applied on startup and resume (`system/power.rs`). Shutdown LED behaviour also depends on BIOS UEFI settings (`Onboard Devices Configuration -> LED Lighting`: S0 `Aura Only`, S4/S5 `Stealth Mode` or `Aura Off`, plus `ErP Ready` to cut `+5VSB` standby power).
- **Risk:** Writing malformed configuration/EEPROM commit packets or racing `LightingService` can freeze the Aura MCU until a cold PSU power drain. Must never port GPL-2.0 OpenRGB controller code directly into SysVane if SysVane is non-GPL.

### 2.2 Peripherals (`0B05:1ACE` ROG Omni Receiver & `0B05:1B16`)
- **Option 1 — USB HID LampArray (`UsagePage 0x59, Usage 0x01`):**
  - Standardized in USB-IF HID Usage Tables 1.5 (`LampArrayAttributesReport`, `LampAttributesRequestReport`, `LampMultiUpdateReport`, `LampRangeUpdateReport`, `LampArrayControlReport` with `AutonomousMode`).
  - Both `HID#VID_0B05&PID_1ACE&MI_04` (Omni Receiver) and `HID#VID_0B05&PID_1B16&MI_03` already appear under `HKCU:\Software\Microsoft\Lighting\Devices`.
  - **Conflict with Windows 11 Dynamic Lighting:** Microsoft documents that `Windows.Devices.Lights.LampArray` background control requires MSIX/sparse package identity + `com.microsoft.windows.lighting` `AppExtension` + user priority ranking, and foreground apps override background apps by default. Raw HID access to `0x59/0x01` avoids packaging **only** when Windows Dynamic Lighting (`AmbientLightingEnabled = 0`) yields the device.
- **Option 2 — ASUS Vendor HID (`MI_02` / `MI_03`):**
  - Because `0B05:1ACE` shares one USB PID across paired ROG devices, identifying keyboard vs mouse requires querying sub-device signatures over vendor reports (`0x03 0x12 ...` / `0x51` as documented in G-Helper). Note G-Helper is GPL-3.0 (cannot copy code into non-GPL SysVane).

### 2.3 RAM (`Corsair CMH32GX5M2E6000Z36` DDR5 over `AMD SMBUS 1022:790B`)
- **Transport:** Motherboard SMBus (`PIIX4` architecture on AMD B850, PCI `1022:790B`), probing Corsair DRAM controller addresses (`0x58`/`0x59` region vs standard SPD/PMIC addresses `0x50`–`0x53` / `0x48` and `SPD5118`). Each `CMH` DDR5 DIMM has 10 LEDs.
- **Kernel Driver Requirement:** Windows provides no user-mode SMBus API; Administrator rights + a signed kernel driver are required.
  - **PawnIO (`C:\Program Files\PawnIO\PawnIOLib.dll`):** Already used by SysVane for CPU temp (`AMDFamily17.bin` in `core/src/sensors/cputemp.rs`). `namazso/PawnIO.Modules` provides `SmbusPIIX4` (`SmbusPIIX4.bin`, LGPL-2.1, must be author-signed). OpenRGB 1.0 (released 2026-09-11) officially adopted PawnIO for Windows SMBus RAM control in place of WinRing0/InpOut32.
- **Persistence / Risk:** RAM stays powered in `S3` sleep; without setting Corsair's onboard `Device Memory Mode` (e.g. static color or off/black) or re-applying via software on wake, sticks revert to default rainbow. Any custom SMBus implementation also risks bus collisions with HWiNFO/other sensors without strict global SMBus mutex discipline.

---

## 3. Recommended Architecture for M6 (Decision Comparison)

| Backend approach | License / binary impact | Resident RAM impact | Dev & safety risk |
|---|---|---|---|
| **A. Out-of-process `OpenRGB` CLI/SDK** (`openrgb --noautoconnect --profile <file>.orp`, or local SDK v6 TCP `127.0.0.1:6742` `"ORGB"`) | GPL-2.0-or-later isolated as external executable (`docs/research/2026-11-08-universal-pc-control-tools.md`); user installs OpenRGB 1.0+ | **0 MB** resident in CLI one-shot mode (run at logon + `system/power.rs` sleep resume) | **Lowest.** Reuses battle-tested OpenRGB 1.0 + PawnIO `SmbusPIIX4` + `0B05:19AF` code without copying GPL code or risking custom EEPROM/SMBus bricking |
| **B. Native Rust per-device (`LampArray 0x59/0x01` + `0B05:19AF` HID + `PawnIO SmbusPIIX4`)** | Clean-room / MIT / LGPL-2.1 (`SmbusPIIX4.bin` + notice); no GPL-2.0 dependency | Minimal (~0–1 MB inside `sysvane-core`) | **High.** Must clean-room `0B05:19AF`, Corsair DDR5 SMBus registers, and Omni `1ACE` sub-device routing; risks SMBus lockups or Aura hangs; needs author-signed `SmbusPIIX4.bin` |
| **C. Windows Dynamic Lighting + BIOS/Device Memory (no SysVane RGB driver)** | None | **0 MB** | Only covers `0B05:1ACE` / `0B05:1B16` dynamically; cannot sync motherboard `0B05:19AF` ARGB or Corsair DDR5 dynamically without Aura/iCUE |

### Recommendation (`M6` Phased Path)
1. **First verify OpenRGB 1.0+ on the owner's PC** (one manual test after temporarily stopping `ArmouryCrateService`, `LightingService`, `CorsairDeviceControlService`, `SONiXDDRService` and toggling Windows Dynamic Lighting off if needed): check whether OpenRGB detects:
   - `0B05:19AF` (TUF B850M-PLUS WIFI + 3 Gen2 ARGB headers),
   - both `CMH32GX5M2E6000Z36` DIMMs (via PawnIO),
   - `ROG Azoth` + `ROG Keris II Ace` through `0B05:1ACE`.
2. **If OpenRGB 1.0+ detects them cleanly:** implement M6 as a thin supervised `rgb` module in `sysvane-core` driving external `openrgb.exe` (one-shot `--noautoconnect --profile` on startup, profile switch, and `system/power.rs` wake, plus optional SDK v6 socket only if live UI color picking is wanted), gated behind the Armoury Crate / iCUE conflict check (`docs/plan.md:25`).
3. **If OpenRGB misses `0B05:1ACE` sub-devices or B850M `19AF`:** keep OpenRGB for SMBus RAM + motherboard if supported, and add a targeted native Rust HID `LampArray` (`0x59/0x01`) backend for peripherals (or keep peripherals on Windows Dynamic Lighting).

---

## 4. Unverified (Must Check Before Writing Code)
- Whether OpenRGB 1.0/1.1 detects `0B05:19AF` on `TUF GAMING B850M-PLUS WIFI`, `CMH32GX5M2E6000Z36` over AMD `1022:790B` + installed `PawnIO`, and `ROG Azoth` / `Keris II Ace` behind `0B05:1ACE`.
- Whether `C:\Program Files\PawnIO\PawnIOLib.dll` on this PC works directly with OpenRGB 1.0+ or requires upgrading PawnIO; and how PawnIO fares under Microsoft's April 2026 WHCP driver policy (`docs/research/2026-11-08-universal-pc-control-tools.md:277`).
- Whether BIOS `Stealth Mode` / `Aura Off` + Corsair `Device Memory Mode` persist static/off states across S3 sleep once `LightingService` / `CorsairDeviceControlService` are stopped.
- Exact HID report descriptors of `HID\VID_0B05&PID_1ACE&MI_04` (`0x59/0x01`) — e.g. `LampCount`, and whether disabling `AmbientLightingEnabled` cleanly releases exclusive access for raw HID writes.

## 5. Sources
- OpenRGB 1.0 release & PawnIO SMBus migration: https://openrgb.org/ ; https://github.com/OpenRGBorg/OpenRGB/blob/master/Documentation/OpenRGBSDK.md
- PawnIO & `PawnIO.Modules` (`SmbusPIIX4`): https://pawnio.eu/ ; https://github.com/namazso/PawnIO.Modules/blob/master/src/SmbusPIIX4.cpp
- Microsoft HID `LampArray` (`0x59`) & Dynamic Lighting: https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/lighting-dynamic-lamparray ; https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/dynamic-lighting-devices
- ASUS Aura BIOS S4/S5 & Corsair Device Memory Mode: https://www.asus.com/ ; https://www.corsair.com/
- Coexistence & G-Helper / RIGStats license & Omni behavior: https://github.com/dvalfrid/rigstats ; https://github.com/seerge/g-helper
