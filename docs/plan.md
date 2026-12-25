# SysVane plan

**Updated:** 2026-12-01
**Version:** `0.0.6` (beta), tagged and published (`main` ahead by 2 commits; M6 RGB uncommitted). `1.0.0` when all Armoury Crate hardware/control units pass parity gates and ASUS background services can be retired cleanly.
**Status:** M0–M5 done (`0.0.6`). M6 RGB (Take control/Restore, 3 tabs All/Per-device/Profile, OpenRGB 1.1 + PawnIO auto-install in NSIS) and LCD 3x auto-reconnect are implemented and pending final visual confirmation + commit (`docs/handoff.md`). M7 Fan Phase 2A (`SafeDuty` core logic) exists without UI wiring. **Direction update (2026-12-01):** expanded from minimal replacement to **Armoury Crate Hardware & Control Parity** (keeping M0–M6) using the [`rust-anything`](https://github.com/erkamyaman/rust-anything) piece-by-piece behavioral parity workflow (`analyze` -> `record` -> `front-door` -> `diff`/`gate` -> `enable`/`lift`), while dropping non-hardware bloatware (Game Library, Deals, News, Aura Wallpaper).
**Evidence:** [research notes](research/), [RGB research](devices/rgb/research.md), [Fan research](devices/fan/research.md), [Fan safety review](devices/fan/safety-review.md). RAM and timing numbers are targets unless marked measured.

## Decisions (2026-11-12 grilling + 2026-12-01 Armoury Crate parity pivot)

| Topic | Decision |
|---|---|
| Audience | The owner's PC now (ASUS TUF GAMING B850M-PLUS WIFI, Ryzen 9 9900X, RTX 5070 Ti, ROG Azoth, ROG Keris II Ace, ROG Omni Receiver, Corsair Vengeance RGB DDR5, 2x Acer AL258Q, Thermalright Levita Vision 360). Public and universal later, once parity is stable on the owner's hardware. |
| Parity scope | **Hardware & Control Parity + keep M0–M6:** copy all device control, lighting, fan curve, peripheral config, macro, and per-app Scenario Profile capabilities of Armoury Crate in low-RAM Rust; drop bloatware (Game Library, Featured/Deals, News, Content Platform, Aura Wallpaper). |
| Migration method (`rust-anything`) | Installed `rust-anything 5.1.0` (`node v24.16.0`, `cargo 1.99.0`, `pwsh 7.6.9`). Because Armoury Crate's core services/framework are **native C++** (not .NET/C#), `rust-anything` applies directly to localhost HTTP/WS bridges (`app record --http` / `replay` / `drift`), extracted JS/XML/SQLite state parsers (`ArmouryCrate_v1.5.db`, `LastProfile.xml`, `FanXpert/*.xml`, `Base64(URL-encoded JSON)` in `Framework/`), and pure Rust logic crates (`record` -> `diff` -> `gate`), while hardware-bus modules use read-only protocol captures into `cases.jsonl` + fake devices behind `TakeControl`/`Restore`. |
| Feature order | M0–M6 (Monitoring, Install, Updater, Module Host, DDC, Thermalright LCD, M6 RGB) -> M6.5 (`rust-anything` setup & Armoury Crate unit inventory/capture) -> M7 (Fan Xpert 4 parity) -> M8 (Aura Sync & Aura Creator parity) -> M9 (ROG Omni / Azoth / Keris II Ace parity) -> M10 (System Power, Scenario Profiles, Macros, read-only firmware/version status) -> M11 (`app lift`: retire ASUS services & `1.0.0`). |
| Process model | Two exes: `sysvane-ui.exe` and `sysvane-core.exe`. The core exe also plays worker roles (GPU worker, hang-prone code) through flags. |
| Privilege | The core runs as administrator. The UI runs as a normal user. All safety checks live in the core. |
| Start with Windows | A user switch, off by default, also offered in the installer. Implemented as a scheduled task "run at logon, highest privileges", created when switched on and deleted when off. A Run key cannot start an elevated exe. |
| UI stack | **GPUI (Rust only), decided 2026-12-25 (D-1)**, replacing "keep Tauri 2 + React". New window in `ui/` (`sysvane-gpui.exe`, GPUI Kit 1.1.0, Rust 1.100.1). Tauri in `desktop/` stays until GPUI has every feature. The window still exits when closed, so background RAM is unchanged; the gain is while it is open (23.6 MB against 180 MB private working set, measured 2026-12-25). |
| Licence | **AGPL-3.0** since 2026-12-25 (D-2, was MIT), so code may be copied from Argus (AGPL-3.0) and BatteryHub (GPL-3.0); each copy is listed in `THIRD-PARTY-NOTICES.md`. |
| Versions | SemVer, one version for the whole workspace. `main` is always releasable. Release = tag `vX.Y.Z` + GitHub Release. Pre-release (beta) channel only until `1.0.0`. |
| UI to core compatibility | An integer protocol version in every snapshot, every command and every profile (`schema`). On mismatch the UI says "update needed" and sends no commands. SemVer is for people only. |
| Pipes | Two pipes. Data pipe: core to UI, read only. Command pipe: UI to core, one JSON line per command, `device_id` + `control_id` + value, access limited to the current user by ACL, validated in the core. |
| Config | One file per module, never one merged config. Defaults ship with the release (read only). The user's saved settings live in `%ProgramData%\SysVane\<module>\` and override them. Updates never touch user files. |
| Profiles | Local only. Users configure/save profiles and import local Armoury Crate profiles (e.g. `LastProfile.xml`) validated in the core. No cloud downloads. Profiles are data, never code, and every load is validated: the module's hard safety rules always win. |
| Logs | Rotating files in `%ProgramData%\SysVane\logs`: errors and device state changes, raw commands only in debug mode. Buttons to open the folder and export a diagnostics pack. No telemetry, ever. |
| Install scope | All users only, into `C:\Program Files\SysVane`. No per-user install: an elevated core in a user-writable folder would let a normal process replace the exe and gain administrator rights. A "just me" mode may come later with an unelevated core, without fans, some RGB and PawnIO. |
| Conflict & incremental switchover (`front-door`) | SysVane acts as the incremental front door per bus using `TakeControl` / `Restore`: stop only the ASUS/Corsair service owning the unit being switched over (`LightingService`, `AsusFanControlService`, `ROGKBPlugin`, etc.), never edit/uninstall them until M11 `lift`, and hand control back cleanly on `Restore`. Without user consent, SysVane does not touch a bus owned by another suite. |
| Code signing | None for beta: installers are signed only with the updater key, so SmartScreen warns and the owner clicks Run anyway. Buy a code-signing certificate near `1.0.0` or when other people install. |
| Fast user switching | Another Windows user logging in counts as closing the app and starting it again for that user. Nothing special. |
| Uninstall | Removes exes, scheduled task, Run key, and anything SysVane installed. Asks whether to delete `%ProgramData%\SysVane`. Removes PawnIO and OpenRGB only if SysVane installed them (remembered), never if already present. |
| Test & gate strategy | Every module has a fake device plus recorded parity cases (`cases.jsonl` / `rust-anything diff` + `gate` checks: 100% behavioral match, `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, no stubbing/hardcoded answers, safety allowlist enforcement). Real-device checks are manual scripts in `docs/`. |

## Armoury Crate Unit Inventory (observed on this PC, 2026-12-01)

| Armoury Crate unit | Observed binary / port / driver | Responsibility to copy | Target SysVane milestone | `rust-anything` applicability |
|---|---|---|---|---|
| `LightingService.exe` + `AacAmbientLighting.exe` + `SONiXDDRService` | Service + `127.0.0.1:6850`, `52770` | Aura Sync, Gen2 ARGB (`0B05:19AF`), Corsair DDR5 (`1022:790B`), Ambient lighting | M6 (done) -> M8 (Aura parity) | Parser/effect math + `LastProfile.xml` import via `record`/`diff`/`gate`; hardware via OpenRGB / fake HID |
| `AsusFanControlService.exe` + `asComSvc` (`atkexComSvc.exe`) | Service + `AsIO3.sys` | Fan Xpert 4 curves, pump/fan RPM & temp telemetry | M7 (Fan Xpert 4 parity) | Curve interpolation/hysteresis/validation via `record`/`diff`/`gate`; hardware via PawnIO LPC + fake Super I/O |
| `ROGKBPlugin` + `ArmourySwAgent` | Process + `127.0.0.1:8885`, USB `0B05:1ACE` (`ROG OMNI`) / `0B05:1B16` | ROG Azoth & Keris II Ace keymap, Fn, OLED, DPI, polling, LOD, battery/sleep | M9 (ROG Peripherals) | Recorded HID payload codec & config mapping via `record`/`diff`/`gate`; packet capture + fake HID |
| `ArmourySocketServer` + `ArmouryHtmlDebugServer` + `ArmouryCrate.Service.exe` + `ArmouryCrate.UserSessionHelper.exe` | Native C++ services + `127.0.0.1:9012`, `9013`, `9014` (HTTP 200), `13031`, `13032`, `50100`, `51100` | Power/performance modes, Scenario Profiles (per-app), macro engine, SQLite `ArmouryCrate_v1.5.db` | M6.5 (capture) -> M10 (Scenario, Power, Macro) | **Direct candidate:** `app record --http` on `9012`/`9013`/`9014` + `ArmouryCrate_v1.5.db` / `Framework/` XML+JSON parsers (`record`/`diff`/`gate`) |
| `ROGLiveService.exe` + `GameSDK.exe` | Services + `127.0.0.1:13030`, `22112` | Device version/update metadata (`DeviceUpdateList.xml`), game/app triggers | M10 (read-only version check; drop GameSDK bloat) | `DeviceUpdateList.xml` parser via `record`/`diff`/`gate` |
| `asus_framework.exe` (x9 Chromium processes, ~594 MB) | CEF UI + `127.0.0.1:1042`, `59803–59884` | Desktop UI shell | Replaced continuously by `sysvane-ui.exe` (on-demand, 0 MB idle) | Replaced, not ported; React UI consumes `wire/` |

## Architecture

```
sysvane-core.exe (Rust, no Tauri, administrator, started by a scheduled task)
 ├─ tray icon, sensors, config, logs, scenario-profile watcher (WinEvent foreground hook)
 ├─ device modules (compiled in): DDC, LCD, RGB/Aura, fans/Fan Xpert, peripherals (Azoth/Keris), power/macro
 │   └─ each owns its device rules, default profile data, user config, fake device, and parity cases
 ├─ watchdog per module; hang-prone or driver code in a supervised child process
 ├─ power and device-arrival events: re-scan and re-apply saved state after sleep or replug
 └─ data pipe (out) and command pipe (in), both JSON lines, ACL for the current user
sysvane-ui.exe (Tauri 2 + React, normal user): flyout and dashboard, exits when closed
sysvane-gpui.exe (GPUI, normal user): its replacement, in progress
rust/ (staging workspace for rust-anything): unit crates, cases.jsonl parity recordings, audit.jsonl
```

- **`sysvane-wire`** (`wire/`) is the only code shared by both exes: pipe names, process names, protocol version, tick, snapshot and command types. `desktop/src/wire.ts` mirrors the types and a test fails if they differ.
- **Modules are compiled in.** No DLL or WASM plugins. Per device: a Rust driver for the protocol, plus data profiles for the parameters. A new device with the same protocol only needs a new profile. A universal backend (OpenRGB, VESA DDC/CI, standard HID LampArray) is one more module with its own profiles, used when it works well.
- **Write the first shared interface from real modules.** Extract traits from working drivers (`monitor/`, `lcd/`, `rgb/`, `fan/`, `peripherals/`) rather than designing abstractions upfront.
- **Safety lives in the core.** The UI only sends `device_id`, `control_id` and a value. The core refuses anything unsafe, whatever the UI, an imported Armoury Crate profile, or a macro says.
- **One owner per bus.** A third-party tool or remaining ASUS service may only run on a bus the core does not touch (`TakeControl`/`Restore`).
- **Sensors run on demand.** One sampler parks when no consumer holds a lease. Stale data counts as no data. Sensors can report "unavailable".
- **Module failure is contained.** A command past its deadline marks that module failed, stops sending to that device, shows the state in the UI and retries a limited number of times.
- **Release builds keep `panic = "unwind"`**, so a panic stays inside one module thread.

**Targets to measure:** core with all parity modules under 25 MB private (vs ~848 MB Armoury Crate + ~300 MB TRCC), no WebView2 process after the UI closes, flyout opens in under 1 s.

**Measured (2026-11-13, release build, no LCD yet, dev folder):** core alone 1.9 MB private (12.5 MB working set). With the flyout open: core 8.1 MB, GPU worker 22.3 MB (exists only while connected), temp worker 1.5 MB, UI 6 MB plus 6 WebView2 processes of about 164 MB private in total. After the UI closes: no sysvane WebView2 process and no GPU worker, but the core stays at 7.9 MB instead of returning to 1.9: 22 DLLs (WMI, PDH, network, user APIs) stay loaded and the heap is not returned. Stable over 6 connect and close cycles, so not a leak; accepted. Flyout window visible 457 ms after launch (window shown; content paint not measured). Earlier (2026-11-09): NVML inside the core cost about 20 MB that was never returned, hence the worker.

## Tech stack

| Part | Choice | Status |
|---|---|---|
| UI shell | Tauri 2 in `desktop/`; GPUI in `ui/` replacing it | Tauri working; GPUI shell and Overview built |
| Frontend | React 19, Vite 8, TypeScript 6; CSS variables from `DESIGN.md`, bundled Inter | Working |
| Core | Rust 2024, `std::thread` and channels, no async runtime | Working |
| Sensors | `sysinfo`, `nvml-wrapper` in a worker, PawnIO for AMD CPU temperature | Working. ADL untried |
| Tray | `tray-icon` | Built |
| Installer | Tauri bundler, NSIS, into `C:\Program Files\SysVane`, asks for administrator once | Working (M1 + OpenRGB in M6) |
| Auto update | `tauri-plugin-updater` in the UI only, signed `latest.json` on GitHub Releases | Working (M2) |
| Config and profiles | TOML/JSON with `serde`, one set per module | Built (M3/M4/M6) |
| LCD | `nusb`, `image`, `fontdue` | Working (M5 + 3x reconnect) |
| DDC/CI | `dxva2` + Win32 gamma/EDID | Working (M4) |
| RGB / Aura | Out-of-process `OpenRGB 1.1` CLI + `TakeControl`/`Restore` | Built (M6), pending final visual sign-off |
| Parity toolchain | `rust-anything` (`analyze`, `record`, `bridge`, `diff`, `fuzz`, `gate`, `app`) | Planned (M6.5) |

## Design system

`DESIGN.md` describes a marketing site, so the app adapts it: bundled Inter 13 to 14 px, canvas `#ffffff` and `#fafafa`, ink `#171717`, emerald `#3ecf8e` only for the primary action and the active state, derived dark theme on `#1c1c1c`, yellow and red for temperature warnings only. UI safety: input switching and `TakeControl` go through ConfirmDialog, and there is no factory-reset or display-off control.

## Milestones

Each milestone ends with something you can run and check. From M6.5 onward, every unit follows the `rust-anything` parity loop: **Inventory (`analyze`) -> Record baseline (`cases.jsonl`) -> Front-door (`TakeControl`/`Restore`) -> Port -> `diff`/`fuzz` -> `gate` -> `enable`**.

**M0 Monitoring — done 2026-11-13**
- Done: sensors, tray, pipe, dashboard, flyout, CPU temperature helper, wire crate.

**M1 Install, privilege, lifecycle (`0.0.2`) — done 2026-11-14**
- NSIS installer into `C:\Program Files\SysVane`, elevated core via scheduled task, "Start with Windows" switch, PawnIO download-at-install + LGPL-2.1 `COPYING` notice, ACL pipes, diagnostics export, clean uninstall.

**M2 Auto update, beta channel (`0.0.3`, `0.0.4`) — done 2026-11-14**
- Signed GitHub Releases pre-release channel and `latest.json`; in-app updater verified end-to-end.

**M3 Command channel and module framework (`0.0.5`) — done 2026-11-15**
- Command pipe with ACL, protocol version, `core/src/modules/config.rs`, hang watchdog, sleep/resume re-apply, fake device harness.

**M4 DDC module (`0.1.0`) — done 2026-11-16**
- Verified on both Acer AL258Q monitors: VCP allowlist + single guarded write function, EDID matching, capabilities-driven controls, percentage profiles, display modes/orientation 15 s trials, GPU gamma ramp, Identify.

**M5 LCD module (`0.2.0`) — done 2026-11-17 (reconnect hardened 2026-11-29)**
- Thermalright Levita Vision 360 ARGB (`87AD:70DB`): WinUSB handshake + `WinUsb_ResetPipe` + 3x silent reconnect (`RECONNECT = 4s`), Aurora/Dark/Mono themes, image & GIF upload + fit editor, draggable/resizable cards, brightness, carousel, 800x360 preview.

**M6 RGB base (`0.3.0`) — built 2026-11-29, pending final visual verification & commit**
- `TakeControl` / `Restore` service allowlist (stops/restores `ArmouryCrateService`, `LightingService`, `CorsairDeviceControlService`, `SONiXDDRService`, Windows Dynamic Lighting).
- `OpenRGB 1.1` + `PawnIO` auto-install in NSIS (`installer-hooks.nsh`), 3 tabs (`All devices` / `Per device` / `Profile`), auto-init 32 LEDs on 0-LED B850M Gen2 ARGB headers, `Direct` priority for Corsair DDR5, brightness hex scaling.

**GPUI UI (runs beside M6.5 and later; no version of its own yet)**
- Done 2026-12-25: window, navigation, light/dark theme, data pipe with reconnect and protocol check, Overview, placeholder pages.
- To do: the other pages, flyout, commands to the core, Vietnamese, process icons, tray opening the new exe, installer and updater.
- **Done when:** every `desktop/` feature works in `ui/`; only then is `desktop/` removed.

**M6.5 `rust-anything` Setup & Armoury Crate Capture Harness (`0.3.1`)**
- `rust-anything 5.1.0` is installed (`npm i -g rust-anything`); run `rust-anything setup` if MCP/skill integration with Claude/Gemini CLI is wanted.
- Verified Armoury Crate internals (2026-12-01, read-only):
  - All core service/host binaries (`ArmouryCrate.Service.exe`, `ArmouryCrate.ServiceCore.dll`, `ArmouryCrate.UserSessionHelper.exe`, `asus_framework.exe`, `LightingService.exe`, `AacAmbientLighting.exe`, `AsusFanControlService.exe`, `ROGLiveService.exe`) are **native C++** (no IL/.NET assembly); the UWP shell (`B9ECED6F.ArmouryCrate` 6.7.6.0) is WinUI/.NET Native with `.winmd` plugin boundaries (`AiSuitePlugin`, `AuraPlugin`, `DevicePlugin`, `Macros`, `ScenarioProfile`, `SystemFeature`, `MonitorPlugin`, `GPUMode`, `ThrottlePlugin`).
  - Local HTTP/socket surfaces: `ArmourySocketServer` (`9012`/`9013`), `ArmouryHtmlDebugServer` (`9014`), `asus_framework` (`1042`, `59803–59884`), `ArmouryCrate.Service` (`13031`/`13032`/`50100`), `UserSessionHelper` (`51100`), `ROGKBPlugin` (`8885`), `AacAmbientLighting` (`6850`), `ROGLiveService` (`13030`/`22112`), `LightingService` (`52770`).
  - Readable state & schemas on disk: `C:\ProgramData\ASUS\Armoury Crate Service\ArmouryCrate_v1.5.db` (`GameLibrary_v1.5`, `OP_SysInfo_v1.5`, `Peripheral_v1.5`, `SysInfo_v1.5`, `UserBehavior_v1.5`), `C:\ProgramData\ASUS\Dip\FanXpert\` (`FanCalibrationData.xml` headers `0: CPU Fan`, `1..3: Chassis Fan 1..3`, `4: AIO Pump`; `Profiles/*.xml` 8-point `(x=°C, y=0..255)` curves), `C:\Program Files (x86)\LightingService\LastProfile.xml`, `C:\ProgramData\ASUS\Framework\` (`Base64(URL-encoded JSON)` UI state for `AiSuiteSDK`, `ROG AZOTH`, `MouseSDK\P714`), `C:\ProgramData\ASUS\ArmourySDK\` (`P714` = Keris II Ace XMLs, `ROG AZOTH` `KeyInfomation_Profile0.xml` + `temp.bin`/`temp.png`), and `C:\Program Files\ASUS\ROG Live Service\DeviceUpdateList.xml`.
- Next in M6.5: inspect HTTP/WS message payloads on `9012`–`9014` (and `8885`), scaffold `rust/` staging crates for pure-logic/parser units (`LastProfile.xml`, `FanXpert/*.xml`, `Framework` Base64+JSON, `P714` XML), and pass `rust-anything gate` on the first unit.
- **Done when:** `rust-anything doctor` + agent setup (if used) pass, localhost API message formats are documented, and at least one pure-logic parser/curve unit passes `rust-anything gate`.

**M7 Fan Xpert 4 Parity (`0.4.0`) — retires `AsusFanControlService` & `asComSvc`**
- Follow `docs/devices/fan/research.md` §5 and `safety-review.md` §7 strictly before any hardware write:
  1. **Phase 2B (Read-only telemetry):** HWiNFO confirmation of Super I/O (`NCT6701D`?) and header map (especially `AIO_PUMP`), resolve `WinRing0x64.sys`/`CtiAIo64.sys`/`AsIO3.sys` conflicts, verify signed PawnIO LPC module (`LpcIO.bin`), read live RPM + board temps.
  2. **Phase 3 (Fan Xpert 4 curves):** Multi-point curves (CPU/motherboard/GPU temp source), hysteresis, spin-up/spin-down ramp time, Auto-Tuning calibration sweep (read-only RPM step characterization), Smart Fan profiles (`Silent`, `Standard`, `Turbo`, `Full Speed`, `Manual`), hard safety floors (`Pump >= 60%`, `CPU >= 20%`, emergency override `85°C`/`75°C`).
- **`rust-anything` gate:** Record Fan Xpert 4 curve outputs (duty % for temp timelines with hysteresis/step-up/step-down) into `cases.jsonl`; port curve/safety engine (`SafeDuty` Phase 2A -> full curve evaluator) until `rust-anything diff` + `gate` pass 100% and fake Super I/O safety tests refuse every unsafe write.
- **Done when:** Fan curves match recorded Fan Xpert 4 behavior on fake & real headers, `AsusFanControlService` stays stopped under `TakeControl`, and emergency temperature floors trigger in tests.

**M8 Aura Sync & Aura Creator Parity (`0.5.0`) — retires `LightingService`, `AacAmbientLighting`, `SONiXDDRService`**
- Extend M6 RGB to full Aura Sync + Aura Creator parity:
  - Effects parity: `Static`, `Breathing`, `Strobing`, `Color Cycle`, `Rainbow`, `Starry Night`, `Music` (audio reactive), `Smart` (CPU/GPU temperature gradient), `Adaptive Color` (screen-sampling Ambient replacement using Desktop Duplication at low FPS without 24/7 hooks), `Dark` (off).
  - Multi-layer / per-zone / per-LED timeline editor (Aura Creator style) compiled into frame streams for `OpenRGB` SDK / native `LampArray` (`0x59/0x01`) / `0B05:19AF` HID.
  - Import local `LastProfile.xml` Aura profiles into SysVane profiles.
- **`rust-anything` gate:** Record `LastProfile.xml` parsing + effect frame generation (RGB values over time `t` and temperature/audio inputs) via `rust-anything record`/`diff`/`gate` before sending frames to hardware.
- **Done when:** All Aura effects + Ambient + `LastProfile.xml` import match recorded outputs and `LightingService` + `AacAmbientLighting` + `SONiXDDRService` remain stopped across reboot/S3 sleep.

**M9 ROG Peripherals & Omni Receiver Parity (`0.6.0`) — retires `ROGKBPlugin` & `ArmourySwAgent`**
- Devices: **ROG Azoth**, **ROG Keris II Ace**, **ROG Omni Receiver** (`0B05:1ACE`), wired PID `0B05:1B16`.
- Record Armoury Crate / `ROGKBPlugin` (`127.0.0.1:8885` + USB HID `MI_02`/`MI_03`) commands & responses for every setting:
  - **ROG Azoth:** Key remapping, Fn layer, onboard profiles, macro assignment, OLED screen (custom image/GIF/animation, system stats, banner text), control knob modes, polling rate, wireless power/sleep timeout, battery % readout.
  - **ROG Keris II Ace:** Button remapping, 4–5 DPI stages (exact X/Y DPI), polling rate (up to 4K/8K), lift-off distance (LOD), angle snapping, debounce/sleep timeout, battery % readout.
- Clean-room Rust HID driver (never copy GPL-3.0 G-Helper code) behind fake HID device.
- **`rust-anything` gate:** Capture golden HID command packets & `ROGKBPlugin` API payloads per feature (`cases.jsonl`); verify byte-for-byte packet generation in `rust-anything diff` + `gate` before sending to real USB `0B05:1ACE`.
- **Done when:** Azoth and Keris II Ace settings + battery + Azoth OLED work in SysVane with `ROGKBPlugin` and `ArmourySwAgent` stopped.

**M10 System Power, Scenario Profiles & Macro Engine (`0.7.0`) — retires `ArmouryCrate.Service`, `UserSessionHelper`, `GameSDK`, `ROGLiveService`**
- **Performance / Power Modes:** Sync Windows Power Plan + CPU boost/EPP policies (`Silent`, `Performance`, `Turbo`, `Windows`).
- **Scenario Profiles:** Foreground-window watcher (`SetWinEventHook` `EVENT_SYSTEM_FOREGROUND`, zero polling cost) switching DDC monitor profile, Fan curve, Aura profile, Power mode, and Peripheral profile per active `.exe`, restoring defaults on exit.
- **Macro Engine:** Global macro recorder & editor (key down/up + delays, repeat modes, import/export) driving onboard peripheral macros and optional software shortcuts.
- **Device Version / Firmware Inventory:** Read-only comparison of local device firmware/driver versions against `DeviceUpdateList` metadata (alerts user when an official update exists, without background updater bloat).
- **`rust-anything` gate:** Use `rust-anything app record --http` / `record` on Scenario Profile rule resolution, macro serialization, and `DeviceUpdateList.xml` parsing (`100%` `diff` + `gate`).
- **Done when:** Switching games/apps automatically swaps all device profiles in < 100 ms with all ASUS services stopped.

**M11 `app lift` & Stable Release (`1.0.0`)**
- Complete `TakeControl` across every hardware bus; verify Omni pairing and any pending ASUS firmware updates are finalized; run official ASUS Armoury Crate Uninstall Tool on the owner's PC; verify clean boot and S3 sleep/resume across all modules.
- Universal backends & second-device test per module, contributor docs for adding device profiles, code signing (if distributed), stable release channel (`1.0.0`).
- **Done when:** Armoury Crate (`~848 MB`) and TRCC (`~300 MB`) are completely uninstalled, SysVane resident core RAM stays `< 25 MB`, and all hardware modules pass parity + safety gates.

## DDC behaviour to carry into Rust (implemented in M4, preserved)

- One guarded write function. It refuses factory-reset codes `0x04/05/06/08` and power-off values on `0xD6/0xC6`. No flag unlocks those.
- Input `0x60` needs an explicit per-call confirmation.
- Malformed profile entries are skipped. Corrupt files do not crash. Saves are atomic.
- A negative or out-of-range monitor index is an error. Applying a profile that writes nothing is an error.
- Filenames strip Windows-illegal characters.
- CVTE scalers: write `0x14 = 11` before `0x16/0x18/0x1A`.
- EDID names matched by device/handle identity rather than monitor index position.

## Open questions

Ask the owner before starting the milestone named.
- **M6 (closeout):** Does the latest `Direct` build drive Corsair DDR5 and all colors/modes properly, and does Apply turn Lighting on automatically?
- **M6.5:** Do we want `rust-anything` installed via `cargo install rust-anything` or `npm i -g rust-anything`, and should `rust/` staging crates live in this repo or a separate scratch folder?
- **M7:** Which Super I/O chip (`NCT6701D`?) and fan headers (especially `AIO_PUMP`) does HWiNFO report, and what are the final hard speed floors (tentative: Pump 60%, CPU 20%, emergency 85°C/75°C)?
- **M9:** Which ROG Omni pairing/firmware tools must stay with ASUS until uninstalled (never replicate risky vendor MCU firmware flashing without vendor binaries)?
- **M10:** Which Scenario Profile triggers and Macro features are actually used weekly?

## Not verified

- `rust-anything` compatibility on Windows for C# / `app record --http` against `ArmourySocketServer` (`9012`/`9013`) and `ArmouryCrate.Service` (`13031`/`13032`).
- `ROG OMNI RECEIVER` HID reports (`MI_02`/`MI_03`) for Azoth OLED, keymap, and Keris II Ace 4K/8K settings while wireless devices are awake.
- Super I/O chip identity (`NCT6701D`?), `--probe-scaling`, and S3 sleep persistence for M6 RGB.
- Whether `nvmlDeviceSetFanSpeed_v2` works on RTX 5070 Ti on Windows.
- Whether Windows driver policy keeps allowing PawnIO.
