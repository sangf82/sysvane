# Effects — change-impact index

Open the listed cards **before** editing the area. Waterfalls live on the cards themselves; do not copy them here.

| If you change… | Open first |
|---|---|
| `wire/src/*` or `desktop/src/wire.ts` | [wire-contract](../objects/wire/wire-contract.md), [command-dispatch](../processes/command-dispatch.md) |
| `core/src/modules/mod.rs`, `device.rs`, `safety.rs`, `registry.rs`, `hid.rs` (`DeviceDriver` / `Host`) | [modules-host](../objects/core/modules-host.md), [command-dispatch](../processes/command-dispatch.md) |
| `core/src/modules/monitor/*` (DDC, EDID, modes, gamma) | [monitor](../objects/core/monitor.md), [wire-contract](../objects/wire/wire-contract.md) |
| `core/src/modules/lcd/*` (frame, WinUSB, display, render) | [lcd](../objects/core/lcd.md), [lcd-frame-send](../processes/lcd-frame-send.md) |
| `core/src/modules/rgb/*` or `Rgb.tsx` | [rgb](../objects/core/rgb.md), [take-control-restore](../processes/take-control-restore.md), [system-runtime](../objects/runtime/system-runtime.md) |
| `core/src/modules/fan/*` | [fan](../objects/core/fan.md) *(ghost — safety review required before wiring)* |
| `core/src/system/trust.rs` or `core/src/ipc/*` | [trust-ipc](../objects/core/trust-ipc.md), [command-dispatch](../processes/command-dispatch.md) |
| `desktop/src/*` or `desktop/src-tauri/*` | [devices-ui](../objects/desktop/devices-ui.md), [tauri-shell](../objects/desktop/tauri-shell.md) |
| `desktop/src-tauri/installer-hooks.nsh`, `Cargo.toml`, `docs/releases/` | [release-update](../processes/release-update.md), [system-runtime](../objects/runtime/system-runtime.md) |

## Outside-the-tree consumers (confirmed 2026-12-21)

- **No external app or repo** links directly into `C:\Projects\sysvane\`.
- **Host interactions during testing/runtime:** tests and live runs request Windows permissions to read hardware/system info (USB/WinUSB enumeration, SCM service list, DXVA2/EDID, PawnIO/OpenRGB when installed). Installed runtime paths are tracked on [system-runtime](../objects/runtime/system-runtime.md).
- **CI / release automation:** `.github/workflows/release.yml:53` reads `docs/releases/vX.Y.Z.md` and publishes `latest.json` to the fixed GitHub tag `updates`.
