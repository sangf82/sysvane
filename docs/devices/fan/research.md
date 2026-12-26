# M7 Fan: hardware research (Phase 1)

Researched 2026-11-28 on the owner's PC by read-only inspection (CIM/WMI queries, `Get-Service`, service and driver lists, uninstall registry) plus the repo's own notes. Nothing was written to hardware, no service was started, stopped or changed. Primary-source lookups by a read-only web agent: LibreHardwareMonitor master (`Mutexes.cs`, `LpcPort.cs`, `LpcIO.cs`). Those are unverified against the owner's chip until a read-only check runs.

Historical inputs (not re-verified here): `docs/research/2026-11-08-universal-pc-control-tools.md` §4.1, §4.2, §4.5, §8.1.

## 1. Observed on this PC (2026-11-28)

| Item | Observed | Source |
|---|---|---|
| Board | ASUSTeK `TUF GAMING B850M-PLUS WIFI`, Rev 1.xx, serial present | `Win32_BaseBoard` |
| BIOS | AMI "ALASKA", version `0327`, released 2024-09-12 | `Win32_BIOS` |
| CPU | AMD Ryzen 9 9900X | `Win32_Processor` |
| Session | Not elevated (`IsInRole(Administrator)` = False) | whoami check |
| Win32_Fan | 0 instances | `Get-CimInstance Win32_Fan` (non-admin, but the class is readable) |
| MSAcpi_ThermalZoneTemperature (root\WMI) | "The requested operation is not supported" | inconclusive: may need admin |
| Super I/O chip | Not read. Research §4.2 says the sibling boards use Nuvoton **NCT6701D**; unconfirmed for this model | needs HWiNFO or the read-only check in §5 |

Unrelated but noted: `AMD SMBUS` present (the same bus M6 RGB will need).

### 1a. First real reads on this PC (2026-12-26)

Read with a one-off script (since removed), BIOS 0327, `AsusFanControlService` stopped for about 1.5 s and started again each time.

| Read | Answer |
|---|---|
| `ASUSManagement.asio_hw_fun21` (ACPI `RHWM`, ports 0x295/0x296), 15 calls: identity bytes and CPU_FAN's tachometer, duty and mode, 3 passes | All 0, no error. CPU_FAN's mode was written as 0x40 by ASUS's service and its duty is never 0, so **this register path does not work on this board**. It was removed |
| `GetFanPolicy` `FanType` 0..=3 | `ErrorCode` 0, `Mode` `AUTO`, `Profile` `STANDARD`, `LowLimit` 200 (unit unknown, not shown), `Source` null for 0 and `CPU` for 1..=3. Under 8 ms |
| `GetFanPolicy` `FanType` 4 | `ErrorCode` 3: this BIOS has no policy for the AIO pump header. Not asked again |

From this PC's ACPI tables: `RHWM` unlocks the monitor's I/O space (CR 0x28 bit 4) around each access, writes the bank to index 0x4E and reads at 0x295/0x296, under the mutex `ASMX`. `GetFanPolicy` and `GetManualFanCurve` are SMIs under `WMTX`.

From `AsusFanControlService`'s log: the chip is an NCT6701D; five fans (CPU, Chassis 1 to 3, AIO pump) on chip channels 1, 0, 2, 3 and 6; curves are written at service start, and nothing is logged while it idles.

### 1b. Reading speeds through PawnIO (2026-12-26, written and tested with a fake chip; not yet run here)

`LpcIO.bin` from the official `namazso/PawnIO.Modules` release 0.2.12 (LGPL-2.1), SHA-256 `b3896a1cab0d808fca31fe2ebcae045d59dac690da87b17c858bb8da357eb45e`, is in `core/assets/pawnio/`. It lets its caller write any Super I/O register, so `core/src/modules/fan/lpc.rs` holds the write allow-list. NCT6701D (chip id 0xD806 per LibreHardwareMonitor c1b6a53): monitor at logical device 0x0B, base 0x290, index 0x295, data 0x296, bank register 0x4E. The driver does not unlock or enable the monitor. `tools/fan-probe.ps1` is the one-off real read, with ASUS's service paused; four bytes all 0x00 or all 0xFF count as unreadable.

### 1c. First PawnIO read on this PC (2026-12-26 13:56): the monitor is locked

`tools/fan-probe.ps1` at `b0ea552`, BIOS 0327, AsusFanControlService paused for 0.8 s:

| Register | Value |
|---|---|
| chip id (0x20) | 0xD806 |
| monitor enable (LDN 0x0B, 0x30) | 0x03 (on) |
| base (0x60, read twice) | 0x0290 |
| CR 0x64 (read twice) | 0x0A00 |
| CR 0x28 | 0x10: hardware-monitor I/O space locked |

No fan register was read. To read, bit 4 of CR 0x28 has to be cleared:

- Linux `nct6775` (GPL-2.0, facts only), `nct6791_enable_io_mapping`: if bit 4 is set, writes the value without it, and leaves it so.
- LibreHardwareMonitor (MPL-2.0, facts only), `NuvotonDisableIOSpaceLock`, used for NCT6701D too: the same, also left open.
- This board's ACPI `RHWM` opens it and then restores it.
- The 0x0A00 address at CR 0x64 is not a way round: `LpcIO.bin` opens ports only for the addresses at CR 0x60 and 0x62.

`tools/fan-probe.ps1 -Unlock` does what `RHWM` does: clear the bit, read, write the old value back, each checked by reading. Only the probe (a test build) can; the driver cannot. A probe that is killed while the chip is open leaves bit 4 clear, expected until the machine is powered off (not verified). Not yet run here.

### 1d. Unlocked read on this PC (2026-12-26 14:17), and reading from the Fan page (D-20)

`tools/fan-probe.ps1 -Unlock`: CR 0x28 0x10 -> 0x00 -> 0x10, `relocked: true`.

| Channel | Header | RPM | Duty |
|---|---|---|---|
| 1 | CPU_FAN | 1112 | 58% |
| 6 | AIO_PUMP | 2947 | 88% |
| 0, 2, 3 | CHA_FAN1..3 | 0 (tach 0xFF/0x1F) | 82% |
| 4 | unknown header | 1491 | 60% |
| 5 | unknown | no signal | |

Channel 4 turns but is not tied to a header name yet, so the driver does not show it.

Owner's decision D-20: SysVane may read the speeds from the chip only while the Fan page is on screen, also while AsusFanControlService runs (stopped or absent; or running, with its process and the machine awake for 60 s); each visit unlocks, reads and locks again under the ISA bus mutex. Fan writes stay forbidden (D-8). The BIOS methods (SMI) are still called only while the service is stopped.

## 2. PawnIO state

- The PawnIO driver is in the DriverStore (`pawnio.inf_amd64_a72a2f969b8b7496\PawnIO.sys`). Its service `PawnIO` is **Stopped / Manual**.
- `C:\Program Files\PawnIO` **does not exist**, so `PawnIOLib.dll` is missing. `core/src/sensors/cputemp.rs` `pawnio_installed()` returns false.
- **Consequence:** CPU temperature is null on this PC today. The safety review treats "no temperature / no PawnIO" as the normal startup state.
- The repo ships only `core/assets/pawnio/AMDFamily17.bin` (CPU temperature, family 17h to 1Ah). A Super I/O read needs a **different** module, which LibreHardwareMonitor loads as its LPC/Super I/O module (`PawnIo.LpcIo` in LHM source). Its exact filename was not confirmed from source; treat `LpcIO.bin` as the expected name to verify against the official PawnIO.Modules release.

## 3. Competing owners and bus conflicts

Running on this PC (queried, not changed):

| Component | State | Relevance |
|---|---|---|
| `AsusFanControlService` 2.05.06 (LocalSystem, Auto) | **Running** | Direct fan control software. Competing owner |
| ROG FAN XPERT 4 4.02.09 and ASUS AIOFan HAL 1.5.10.0 | Installed (uninstall registry) | Fan curves and the AIO fan/pump stack |
| `ArmouryCrateService` 6.7.6.0, `asComSvc`, `GameSDK Service`, `AsusCertService` | Running | Armoury Crate stack; research §4.5 says it is the main conflict |
| `LightingService` | Running | RGB owner (M6 conflict), no fan write |
| `Asusgio3` = `AsIO3.sys` (System start) | **Running** | ASUS port-I/O kernel driver. Can reach the same Super I/O ports |
| `WinRing0x64` (`WinRing0x64.sys`, Auto) | **Running**, owner unknown | WinRing0 is CVE-2020-14979 and on Microsoft's blocklist (research §4.1). Also an unrestricted port/MSR accessor |
| `CTIAIO` (`CtiAIo64.sys`, System) | Running, owner unknown | Possibly another I/O driver; not identified |
| `HWiNFO_204` driver (in user Temp) | Running (manual start) | HWiNFO sensor driver is loaded now |
| `ROGKB`, `ROGMS`, `SONiXDDR_ASUS` | Running | Peripheral and RAM-RGB drivers; not fan owners |

**Bus conflict risk.** Super I/O hardware monitor is reached through LPC I/O ports `0x2E/0x2F` or `0x4E/0x4F`. Any process that writes those ports at the same moment as another (ASUS fan software through `AsIO3`, WinRing0, HWiNFO) can select the wrong register or bank. LHM serialises its own access with the named mutex `Global\Access_ISABUS.HTP.Method` (source: LHM `Mutexes.cs`). Nothing shows that ASUS software or WinRing0 honours it. So SysVane must not write fan registers while any of the owners above is running.

## 4. Trade-off: BIOS Q-Fan vs read-only RPM vs software curves

| Option | What it does | Safety | Cost on this PC |
|---|---|---|---|
| **A. BIOS Q-Fan only** (what the board does by default) | Firmware curves on CPU_FAN / CPU_OPT / chassis headers. `AIO_PUMP` defaults to full speed (manual excerpt, research §4.5) | Highest. No software writes, nothing to revert | Nothing to install. Curves are edited in BIOS, not in SysVane |
| **B. Read-only RPM / temperature monitoring** (Phase 2B) | Reads Super I/O tach and temperature registers; no PWM write | Low risk if the write set is only index/bank-select (see §5) | Needs a signed PawnIO LPC module and the PawnIO install. Adds one resident reader in the core |
| **C. Software curves driven by CPU/GPU temperature** (Phase 3) | SysVane writes PWM (Super I/O) or a vendor path | Highest risk: writes to a chip with no undo. A dead process leaves the last PWM in place | Only if BIOS curves are not enough. Research §4.5 says a resident fan tool is likely unnecessary unless curves must follow GPU temperature |

Recommendation: finish with A plus B. Do not write PWM (C) until the ASUS fan stack is removed and the owner confirms the header map (research §4.5 and §7 of `safety-review.md`).

## 5. Read-only owner verification (run before any backend is coded)

All steps are read-only. Steps 3 and 6 change nothing but must be done by the owner.

1. **Board and chip:** run HWiNFO (read-only sensors) and record the Super I/O name and whether it shows fan RPM for CPU, pump and chassis headers. Record the HWiNFO version. This is the only evidence that needs no SysVane code.
2. **Service and driver owners:** `Get-CimInstance Win32_SystemDriver` and `Win32_Service` for `Asusgio3`, `WinRing0x64`, `CTIAIO`, `HWiNFO_204`. Record file version and signer (`Get-AuthenticodeSignature`). Do not stop or delete anything.
3. **ASUS fan stack:** the owner decides whether to disable Fan Xpert and `AsusFanControlService`, then reboot (the LHM and FanControl reports say this helps readings, research §4.2). Any uninstall is a separate owner decision (`ASUS Armoury Crate Uninstall Tool`, research §4.5).
4. **PawnIO:** only if option B is wanted, the owner installs the official PawnIO release (signed). Then confirm `PawnIOLib.dll` exists and the service starts. Check the module list against the official PawnIO.Modules repository and its signature. Do not download a module from an unofficial mirror.
5. **Read-only port check (Phase 2B gate):** only after step 3 and with the ASUS services stopped by the owner, the first probe reads the chip ID under the ISA-bus mutex. Note: the enter-config key (`0x87` written twice to `0x2E`/`0x4E`) and the register select are **port writes**. That is why the Phase 2B write allowlist in `safety-review.md` exists. There is no read-only way to find the chip without them.
6. **Owner check of the header map:** which connector drives the AIO pump (`AIO_PUMP` or a USB/SATA controller), and which headers are the case fans. The answer decides whether a `Pump` type maps to a Super I/O channel at all.
7. **Windows tach source:** `Win32_Fan` and `MSAcpi_ThermalZoneTemperature` were empty or unsupported from a non-admin session. Repeat them elevated; if they still return nothing, the Super I/O path is the only source.

## 6. Licensing and signing constraints

- PawnIO driver and modules are by namazso. The repo's `core/assets/pawnio/COPYING` is the LGPL-2.1 notice for the bundled module (the `cputemp.rs` header says LGPL-2.1). Research §4.1 says the driver is GPL-2.0 with an exception for independent modules using its IOCTL interface, plus commercial licences.
- Modules must be **signed by the author**. Do not bundle, build or patch a module. SysVane loads only the official signed file, and must refuse a file with a different hash.
- The 2025 FACEIT certificate incident (research §4.1) is the reason the module must be the author-signed build. Treat a module that fails to load as "no backend", never as a reason to fall back to WinRing0.
- Do not copy LHM (MPL-2.0) or FanControl code into SysVane. Reading their approach is fine; code reuse needs a licence review first.

## 7. Open questions for the owner

1. Which connector drives the AIO pump (AIO_PUMP, a USB/SATA controller, or the AIO's own controller)?
2. Who owns `WinRing0x64` (running, Auto) and `CTIAIO`? Remove them before any port write?
3. Is ASUS fan control (Fan Xpert, `AsusFanControlService`) to be disabled, and is Armoury Crate uninstall in scope? (That is irreversible for its settings; confirm first.)
4. Is option B (read-only RPM) wanted now, which means installing PawnIO, or is HWiNFO-only enough for the owner?
5. Desired pump minimum and CPU fan minimum (safety floors, §2 of `safety-review.md` proposes placeholders).
