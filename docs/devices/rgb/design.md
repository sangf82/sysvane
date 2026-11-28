# M6 RGB: architecture and design spec (Phase 1)

Status: design only, written 2026-11-28. No code written, no hardware touched. Read with `research.md` (buses, device IDs, services) and the learning `2026-11-22-m6-rgb-hardware-buses-and-openrgb-sangf82`.

## 0. Phase 1 read-only findings (this PC, 2026-11-28)

| Check | Result |
|---|---|
| `openrgb.exe` on PATH | Not found |
| `C:\Program Files\OpenRGB\openrgb.exe`, `C:\Program Files (x86)\OpenRGB\openrgb.exe`, `%LOCALAPPDATA%\OpenRGB\openrgb.exe`, `%USERPROFILE%\Downloads\openrgb.exe` | All absent |
| `ArmouryCrateService` | Running (Automatic) |
| `LightingService` | Running (Automatic) |
| `CorsairDeviceControlService` | Running (Manual) |
| `SONiXDDRService` | Running (Automatic) |
| Services matching `*Aura*`, `*Corsair*`, `*Lighting*` | `LightingService`, `CorsairDeviceControlService` (Running). No `*Aura*` service. |
| Other running ASUS services (not in research list) | `AsusCertService`, `AsusFanControlService`, `ROG Live Service` (decide in §3.3) |
| `HKCU:\Software\Microsoft\Lighting\AmbientLightingEnabled` | **1** (Windows Dynamic Lighting on) |
| `HKCU\...\Lighting\Devices` | Entries for `HID#VID_0B05&PID_1ACE&MI_04` and `HID#VID_0B05&PID_1B16&MI_03` |

Consequence: on this PC every RGB write is refused by the design below until the owner stops the four services and turns Dynamic Lighting off. That is the intended behaviour.

No services were started, stopped or changed. No hardware was written. `SYSVANE_ALLOW_UNSAFE` was not set.

## 1. Decisions

1. **Backend = out-of-process `openrgb.exe`, one-shot CLI only.** SysVane runs `openrgb.exe --noautoconnect --profile <abs .orp>` and polls it to exit. No SDK socket (port 6742) in v1. Nothing from OpenRGB is copied; the only contract is the command line and the `.orp` file name.
2. **One wire device, `DeviceId::Rgb`.** Controls reuse existing ids: `Enable` (bool, off by default) and `Profile` (`Text`, one of `Device.profiles`). **No new `ControlId`.** Adding a `DeviceId` is a wire shape change, so `PROTOCOL` goes 6 → 7.
3. **Fail closed.** Any conflict check that cannot read its answer (SCM error, missing registry hive) counts as "blocked".
4. **Guard in one function.** Every path that launches `openrgb.exe` (`set`, `start`, `reapply`) goes through one private `run_profile` that does, in order: enabled check → still-running check → data-folder trust refusal (`trust::refusal()`) → conflict check → listed-profile check → path resolution → spawn. Nothing else spawns the process.
5. **Off means nothing spawned.** `enabled = false` (the default): no conflict query, no spawn. Reading the config and listing the profile folder (names only, no file contents) is allowed while off, so the UI can show the choices. Same off-by-default rule as the LCD.
6. **Profiles are owner-supplied files.** SysVane never writes `.orp` files. The owner builds profiles in OpenRGB and copies them into `%ProgramData%\SysVane\rgb\profiles\`. The UI sees only file stems.
7. **One OpenRGB process at a time.** A new run is refused while a previous child is still alive, including one that overran (§4).

## 2. Rust core layout

```
core/src/modules/rgb/
├─ mod.rs        Rgb<B: Backend, C: Conflicts> : Module. id=DeviceId::Rgb. Controls Enable, Profile.
│                 profiles() = stems of *.orp in the profiles folder. The one guarded run_profile().
│                 Holds the running child (if any); wake() = 200 ms while one runs, else none.
├─ config.rs     Config { enabled: bool, profile: String } (serde deny_unknown_fields, default).
│                 Profile-name validation (§4). profile_path(folder, name) -> Result<PathBuf, String>.
├─ backend.rs    trait Backend { fn start(&self, orp: &Path) -> Result<Box<dyn Run>, String>; }
│                 trait Run { fn poll(&mut self) -> Option<Result<(), String>>; }   None = still running.
│                 OpenRgbCli { exe: PathBuf }: spawns the child; Run wraps std::process::Child.
│                 #[cfg(test)] pub mod fake { FakeBackend, FakeRun }  (scripted exit, can hang, counts starts).
└─ conflicts.rs  trait Conflicts { fn blocker(&self) -> Option<String>; }   Some(reason) = refuse.
                  #[cfg(windows)] WinConflicts: SCM + registry (§3).
                  #[cfg(test)] pub mod fake { FakeConflicts { blocked: Option<String> } }.
```

Registration (same pattern as the LCD):
- `core/src/modules/mod.rs`: add `pub mod rgb;`.
- `core/src/main.rs` `modules()`: add `modules::Host::spawn(rgb::Rgb::new(DeviceId::Rgb, OpenRgbCli::default(), WinConflicts, modules::config::dir().join("rgb.toml"), profiles_dir))`. Always registered, off until `Enable`.
- Debug-only `Fake` stays as is.

Config file: `%ProgramData%\SysVane\config\rgb.toml` (via `modules::config::load/save`, which already refuse untrusted folders). Profile folder: `%ProgramData%\SysVane\rgb\profiles\` (§5.3 adds it to the trusted folder list).

Module behaviour:
- `start()` / `reapply()`: if `enabled` and a profile is saved, `run_profile(saved)`. Otherwise `Ok(())`. `reapply` runs after sleep and device change (`Devices::resume`), so the saved profile is applied again.
- `set(Enable, Bool(on))`: save config first. If `on` and a profile is saved, `run_profile`. If `off`, nothing is sent and the saved profile is kept (the LCD rule).
- `set(Profile, Text(name))`: validate name (§4) against the listed stems, save the name. **Run it only if `enabled`.** While off, the name is saved and nothing runs (`FakeBackend.starts == 0`).
- `set` with another type or control: `Err("that control does not take this value")`.
- `tick()`: while a child is running, poll it (§4). Otherwise nothing.

## 3. Conflict refusal rules

### 3.1 Services (any running ⇒ refuse)
Fixed list: `ArmouryCrateService`, `LightingService`, `CorsairDeviceControlService`, `SONiXDDRService`.
Plus enumeration match (`EnumServicesStatusExW`, running state only): any service whose name contains `Aura`, `Corsair`, or `Lighting` and is `SERVICE_RUNNING` (covers `*Aura*`, `*Corsair*`, `*Lighting*` from the brief).
Only `SERVICE_QUERY_STATUS` / `SC_MANAGER_ENUMERATE_SERVICE` rights are needed; the core does not change the services.
Error text names the first blocking service, e.g. `refused: LightingService is running`.

### 3.2 Windows Dynamic Lighting (refuse the whole call)
- Read `AmbientLightingEnabled` from `HKCU\Software\Microsoft\Lighting`. The core runs as the logged-on user through its scheduled task, so `HKCU` is that user's hive. (Reaching a different console user's hive would need `WTSQueryUserToken` and SYSTEM rights, which the core does not have. Confirm the scheduled task runs as the logged-on user: O-5.)
- Value `1` ⇒ refuse. Missing key or unreadable value ⇒ refuse (fail closed).
- **Why the whole call and not just `0B05:1ACE`:** `openrgb --profile` applies a profile to every device OpenRGB finds, and this spec does not rely on per-device selection in the CLI. Dynamic Lighting holds `1ACE` (Omni receiver, `MI_04` LampArray), so the only safe rule is: Dynamic Lighting on ⇒ no OpenRGB call.
- Verified only by reading on this PC: `AmbientLightingEnabled = 1` now. Whether turning it off releases `1ACE` for OpenRGB is **unverified** (research §4); the manual checklist (§7) settles it.

### 3.3 Other ASUS services (decision for owner)
`AsusCertService`, `AsusFanControlService`, `ROG Live Service` run now and are not in the research list. Proposal: **not** blocking in v1. Open question O-3.

### 3.4 When the check runs
Every `run_profile` call reads the services and the registry afresh. No cache, because the owner may stop a service at any moment.

## 4. Security, validation, and running the child

**Executable (`OpenRgbCli`):**
- Fixed candidates only: `%ProgramFiles%\OpenRGB\openrgb.exe`, then `%ProgramFiles(x86)%\OpenRGB\openrgb.exe`. Absolute paths; no `PATH` lookup, no `%LOCALAPPDATA%`, no Downloads, no user-set path in v1.
- Must be a plain file (`symlink_metadata`, so no link is followed). Missing ⇒ `Err("OpenRGB 1.0 or later is not installed")`.
- When the core is elevated, the exe must also pass `trust::trusted_file` (owned by SYSTEM or Administrators, not a link). Otherwise `Err("OpenRGB is not owned by an administrator; refused")`.
- Shortcut: no ACL check on the exe's folder (user-writable installs are not refused). Upgrade if the owner wants the core to refuse a non-admin-writable install.

**Profile name (from UI or disk), `config::profile_path`:**
- Max 64 bytes (commands are already capped at 512).
- Reject: empty; `..`; `/`; `\`; `:`; `< > " | ? *`; any control char (< 0x20); trailing `.` or space; Windows reserved names (`CON PRN AUX NUL COM1-9 LPT1-9`, with or without extension).
- The name must **equal one of the listed stems** of `*.orp` in the profiles folder.
- Path: join `<name>.orp` to the folder and pass that **plain joined absolute path** to OpenRGB. Do not pass a canonicalised path: `std::fs::canonicalize` returns a `\\?\C:\…` form on Windows, which a Qt app may not accept.
- Containment check only: canonicalise the joined path and confirm it still starts with the canonicalised profiles folder. This catches a planted symlink or junction with a valid name. The canonical path is used for this check and then discarded.
- Name checks are not a substitute for the listed-stem check; both run.

**Process launch (`OpenRgbCli::start`):**
- `std::process::Command::new(abs_exe).args(["--noautoconnect", "--profile", abs_orp])`. No `cmd /c`, no shell, no string concatenation. Each argument is one argv element.
- Set `creation_flags(CREATE_NO_WINDOW)` (0x0800_0000) so no window appears from the elevated core (verify, see O-2).
- stdin, stdout and stderr all `Stdio::null()`. Nothing is left unread in a pipe, so the child cannot block on a full buffer. The exit code is the only result read.

**Running and polling (no kill):**
- `set`/`start`/`reapply` spawn the child and **return at once**. The module thread never waits, so the 5 s watchdog `DEADLINE` (`modules/mod.rs`) is not in play.
- `wake()` returns 200 ms while a child is tracked, and that stays the rate after an overrun; `tick()` calls `poll()`. On exit: zero ⇒ clear the child, `Ok`; non-zero ⇒ clear the child, `Err("OpenRGB exited with code N")`.
- **Overrun is not a kill.** A child still running after `OVERRUN = 30 s` is reported once as `Err("OpenRGB still running after 30 s; not stopped")`, kept tracked, and polled every 200 ms. A kill can land in the middle of an SMBus or Aura USB write, which research §2.1 says can freeze the MCU. This matches the LCD module's "not killed" shortcut.
- While a child is tracked, any new `run_profile` returns `Err("OpenRGB is still running")` and does not spawn. This keeps one process at a time (decision 7).
- Exit zero does **not** prove the LEDs changed. Say so only if the owner asks for it (not in v1).

Never cut: validation at each trust boundary (UI command, `rgb.toml`, folder listing).

## 5. Exact change list

### 5.1 `wire/` (Task A)
- `wire/src/command.rs` `DeviceId`: add `Rgb` with doc: `/// OpenRGB lighting (external openrgb.exe). Off until ControlId::Enable turns it on.`
- `wire/src/command.rs` `ControlId` docs only: `Enable` doc gains "RGB too"; `Profile` doc gains "RGB: applies the `.orp` profile named by a `Text`; `Device.profiles` lists them." (No new variant.)
- `wire/src/consts.rs`: `PROTOCOL: u32 = 6` → `7`.
- Snapshot `Device` struct: no change.

### 5.2 `desktop/src/wire.ts` (Task A, required by the drift test)
- `export type DeviceId = "core" | "fake" | "lcd" | "rgb" | { monitor: number };`
- `export const PROTOCOL = 7;`
- `ControlId` unchanged.
- The test `ui_types_match_the_snapshot` in `wire/src/lib.rs` (around line 196) checks `DeviceId` and `ControlId` against `wire.ts`, along with `PROTOCOL` and `TICK_S` (`ui_knows_the_temperature_kinds_and_the_tick`). So the `"rgb"` line is required, and a missing one fails `cargo test -p sysvane-wire`.

### 5.3 `core/` (Task A)
- New: `core/src/modules/rgb/{mod.rs, config.rs, backend.rs, conflicts.rs}` (§2).
- `core/src/modules/mod.rs`: `pub mod rgb;`.
- `core/src/main.rs` `modules()`: register `Rgb` next to the LCD.
- `core/src/system/trust.rs`: add `"rgb"` and `"rgb/profiles"` to `FOLDERS` and change its length from `5` to `7`. `prepare` creates and locks both (only `config/monitor` is skipped), so the owner only copies `.orp` files in. Without this, the profiles folder is not secured by `prepare_data()`, and a non-admin user could plant an `.orp` that the elevated core hands to OpenRGB. (Check the trust test for any hard-coded folder count when editing.)
- `core/src/modules/devices.rs`: no change (`resume` already calls `reapply`).
- `core/src/system/power.rs`: no change.
- Hardware safety: `guard-monitor.ps1` is not touched.

### 5.4 `desktop/` UI (Task B)
- `desktop/src/pages/Devices.tsx`:
  - `const isRgb = (d: Device) => d.id === "rgb";`
  - `info(d)`: add an `isRgb` branch returning `short: t("Lighting")`, `sub: t("OpenRGB")`, `ok: on`, `status` from `d.error` or On/Off.
  - `Card` and `DeviceList`: glyph `palette` for RGB (glyph name already used in this page).
  - `CATEGORIES`: add `{ title: "Lighting", has: isRgb }` after Cooling.
  - `all = [...monitors, lcd, rgb]` (rgb found with `devices.find(isRgb)`).
  - Detail pane: `current === rgb ? <RgbSettings key={key(current)} d={current} /> : …`.
- New `desktop/src/components/Rgb.tsx` exporting `RgbSettings`: mirrors `Lcd.tsx` (`send` through `sendCommand(d.id, …)`, `Switch` for `enable`, `Dropdown` over `d.profiles` for `profile`, error line from `d.error`). Keep it ~60 lines. No new host call.
- `desktop/src/lib/i18n.ts`: `Msg = keyof typeof VI`, so every new string must be a key of `VI`: `"Lighting"`, `"OpenRGB"`, the Switch label, the apply button label, and any status text. Check which already exist before adding.
- `desktop/src/components/Flyout.tsx` (~line 89): leave alone in v1. Nit: add RGB status later if wanted.
- `desktop/src/lib/host.ts`: no change.

## 6. Subtask split for Phase 2

**Task A: core module + contract (rust-core, Sonnet).** Owns `core/src/modules/rgb/*`, `modules/mod.rs`, `main.rs` registration, `system/trust.rs` `FOLDERS`, and the `wire/` + `wire.ts` lines in §5.1–5.2.
- Tests with `FakeConflicts` and `FakeBackend` (no real OpenRGB, no real services):
  1. Off by default: `Enable` never queries conflicts; `FakeBackend.starts == 0`.
  2. `enabled` + profile, conflict `None` ⇒ one `start` with the expected `.orp` path.
  3. Conflict `Some` ⇒ `Err` containing the reason, `start` not called (`set`, `start`, `reapply`).
  4. Profile name table: `..`, `/`, `\`, `:`, `<`, `CON`, `NUL.txt`, trailing dot, 65 bytes, control char, unlisted stem ⇒ `Err`, no `start`.
  5. Planted symlink or junction named as a listed profile pointing outside the folder ⇒ `Err` (Windows test; mirror the `mklink /J` approach in `config.rs` tests).
  6. Polling: a `FakeRun` that never exits is reported once at `OVERRUN` (use a short injected duration in tests), is **not** killed (`FakeRun.killed == false`), and a second `set` during that time is refused without a second `start`. A `FakeRun` with a non-zero exit ⇒ `Err` with the code, and the child is cleared so the next run starts.
  7. `Profile` set while off saves the name and calls no `start`.
  8. Config corruption ⇒ defaults (off), as `config::load` already does.
  9. `reapply` after resume re-applies only when enabled.
- Gates: `cargo test -p sysvane-core -p sysvane-wire`, `cargo clippy -p sysvane-core -- -D warnings`, and `cargo clippy --release -p sysvane-core -- -D warnings` (learning 2026-11-14: dead code in release).
- Also `cd desktop; npm run build` (the wire drift test reads `wire.ts`).

**Task B: UI integration (frontend-ui, Sonnet).** Owns §5.4 only. Starts after Task A's `wire.ts` change is merged or in the same branch. Uses the existing `sendCommand` and `d.profiles` / `d.error` only. Gates: `npm run build`, `tsc`, `agent-desktop` headless check per AGENTS.md (`--timeout-ms 30000`), never the whole desktop.

Lead (this thread) reviews both diffs. Opus advisor is required before finishing code that writes to RGB hardware or changes `guard-monitor` (AGENTS.md).

## 7. Manual hardware test checklist (owner only)

Agents do none of this. Every step is the owner's, on the owner's PC.

Preconditions (the owner stops these themselves; SysVane never stops a service):
1. Note the current state of `ArmouryCrateService`, `LightingService`, `CorsairDeviceControlService`, `SONiXDDRService`; stop them; record it so they can be restored.
2. Turn Windows Dynamic Lighting off (Settings → Personalization → Dynamic Lighting). Confirm `AmbientLightingEnabled = 0`.
3. Install OpenRGB 1.0+ to `C:\Program Files\OpenRGB\`.

Read-only first:
4. Launch OpenRGB GUI once; record detected devices: `0B05:19AF` (TUF B850M-PLUS WIFI + Gen2 headers), both `CMH32GX5M2E6000Z36` DIMMs (PawnIO `SmbusPIIX4`), `ROG Azoth` and `ROG Keris II Ace` via `0B05:1ACE`. Record any that are missing.
5. Confirm `PawnIO` is present and the PawnIO version OpenRGB uses.

Writes (only with a profile the owner built, LEDs only):
6. Build a single-colour profile (one colour, all devices). Save it as `test-static.orp`. Copy to `%ProgramData%\SysVane\rgb\profiles\`.
7. From the shell, run `"C:\Program Files\OpenRGB\openrgb.exe" --noautoconnect --profile "<full path>\test-static.orp"`. Record: does the process exit on its own? Does a window appear? Exit code? Wall-clock time. (Answers O-1 and O-2.)
8. Repeat for `ROG Azoth` and `ROG Keris II Ace` separately if OpenRGB allows (tests whether the whole-call refusal in §3.2 is too coarse).
9. Turn Dynamic Lighting back on, rerun step 7: confirm whether it is blocked or only partly blocked (verifies §3.2's unverified claim).

Restore:
10. Restart the four services they were before. Turn Dynamic Lighting back on if it was on.
11. Sleep and resume with a profile applied: observe whether LEDs revert (the research's "sleep reverts" finding); record.

Stop immediately and do not continue if: a device stops responding, USB `0B05:19AF` drops off, or a PM/SUB or SMBus error appears in the log. Do not try to recover by writing more profiles; power-cycle per research §2.1.

## 8. Open questions and risks

- **O-1 Timing and one-shot behaviour.** Does `openrgb --noautoconnect --profile` exit by itself, and how long does it take with SMBus DIMMs? The polling design (§4) does not need a short time, but if the process never exits on its own, the 30 s overrun path becomes the normal path and the design must change (e.g. to the SDK). Unverified.
- **O-2 Headless flags.** The web search (standard mode) confirmed `--noautoconnect`, `--profile` (full path accepted), `--server`, `--startminimized` ([OpenRGB wiki FAQ](https://openrgb-wiki.readthedocs.io/en/latest/Frequently-Asked-Questions/), [Debian openrgb(1) man page](https://dyn.manpages.debian.org/testing/openrgb/openrgb.1), [Ubuntu man page](https://manpages.ubuntu.com/manpages/questing/man1/openrgb.1.html)). It did **not** confirm a flag that keeps the GUI from opening on a one-shot profile load, and found no `--gui-minimize` flag. Verify with step 7. Do not invent flags. The search results are for OpenRGB 0.9–1.0 docs; re-check against the installed 1.0+ `--help`.
- **O-3 Other ASUS services** (`AsusCertService`, `AsusFanControlService`, `ROG Live Service`): block or not? Proposed: not. Owner decides.
- **O-4 Elevated child process.** The core runs elevated; OpenRGB's SMBus path needs admin. Confirm the child runs with the same token and that PawnIO works from it (research §4 open item).
- **O-5 Scheduled task user.** §3.2 reads `HKCU` on the basis that the scheduled task runs as the logged-on user. Confirm on the owner's PC (task "SysVane Core", run-as account) and that `HKCU` shows `AmbientLightingEnabled = 1` from inside the elevated core. If the task runs as a different account, the check must be redesigned, and until then the fail-closed rule refuses.
- **O-6 Profile location.** `%ProgramData%\SysVane\rgb\profiles\` vs OpenRGB's own profile folder. Proposed: SysVane's own folder, so the core never reads the user's `%APPDATA%`.
- **R-1 License boundary.** Only the CLI string and the `.orp` file name are used. No OpenRGB source, no GPL-3.0 G-Helper source. Confirm before any SDK work (v2).
- **R-2 Stale Lighting data.** The registry and services are checked at every call, but the owner may start Armoury Crate between checks. Acceptable: each run is one short call, and the watchdog covers hangs.
- **R-3 Not verified:** `AmbientLightingEnabled` release behaviour for `1ACE` (research §4), BIOS S4/S5 persistence, Corsair Device Memory Mode across S3 (research §4). None blocks Phase 2 code; all block a "works after sleep" claim.

## 9. Not done in Phase 1 (by instruction)

- No Rust or TypeScript implementation.
- `docs/handoff.md` and `docs/plan.md` not edited.
- No commits, no pushes.
- Pre-existing uncommitted changes in `.claude/settings.json` and `.trail/hook.cjs` were already in the worktree before this session and were left as they were.
