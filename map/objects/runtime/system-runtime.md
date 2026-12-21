---
type: object
cluster: runtime
universe: live
status: verified
entity: desktop/src-tauri/installer-hooks.nsh
description: Installed runtime state, helper binaries (OpenRGB, PawnIO), scheduled task, and test read permissions
---

# system-runtime

Host-side files, services, and permissions outside the repo that the built app and tests interact with. Verified 2026-12-21 against `2edc59b`.

## Why this shape

An elevated core living in a user-writable folder would let a normal process hijack admin rights. Binaries install per-machine under `Program Files`; mutable config/logs live in `%ProgramData%\SysVane\`.

## Shape

- `C:\Program Files\SysVane\` — `sysvane-core.exe` & `sysvane-ui.exe`, started via scheduled task `SysVane Core` (`desktop/src-tauri/installer-hooks.nsh`).
- `C:\ProgramData\SysVane\` — per-module TOML config, LCD themes, RGB `.orp` profiles, rotating logs (checked by `core/src/system/trust.rs:59`).
- `C:\Program Files\PawnIO\` — pinned setup 2.2.0 + SHA-256 (`desktop/src-tauri/installer-hooks.nsh:4-6`); removed on uninstall only if `InstalledPawnIO = 1`.
- `C:\Program Files\OpenRGB\` — pinned 1.1 zip + SHA-256 (`desktop/src-tauri/installer-hooks.nsh:8-10`); removed on uninstall only if `InstalledOpenRGB = 1`.
- **Test-time system access (confirmed 2026-12-21):** no external app links into `C:\Projects\sysvane\`. Running tests/probes may request read permissions for hardware/system info (service list, USB enumeration, DXVA2/EDID); mutating tests use fake devices.

## Connected to

- **owns:** persisted user settings and third-party runtime installs
- **owned-by:** Windows host / NSIS installer
- **joins:** `core/src/system/trust.rs`, `core/src/modules/rgb/backend.rs`, `core/src/modules/rgb/conflicts.rs`, `core/src/sensors/cputemp.rs`
- **looks-like-but-is-not:** `captures/lcd/` (local gitignored test fixtures inside the repo, not installed runtime data)

## If you change this

- **Hits:** `installer-hooks.nsh`, `core/src/system/trust.rs`, `core/src/modules/rgb/backend.rs` (`locate()`), `core/src/system/install.rs`, `docs/handoff.md`.
- **Does not hit:** `desktop/src/wire.ts`, `docs/research/`.

## Surfaces

| Surface | Role |
|---|---|
| `installer-hooks.nsh` | Downloads/verifies PawnIO & OpenRGB, registers scheduled task |
| `sysvane-core` | Reads/writes `%ProgramData%\SysVane\`, spawns `openrgb.exe` |
| Owner / tests | Read-only system info permissions during tests/probes |

## See

- Source: `desktop/src-tauri/installer-hooks.nsh`, `core/src/system/trust.rs`
