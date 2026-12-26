# SysVane

A very low-RAM, tray-first Windows app for hardware monitoring, displays, peripherals, RGB, fans, and AIO LCD screens — replacing ASUS Armoury Crate and vendor device suites. Copyright (c) 2026 sangf82. Licensed under [AGPL-3.0-or-later](LICENSE); see [third-party notices](THIRD-PARTY-NOTICES.md).

**Status:** Monitoring, installer/auto-update, DDC/CI monitor control, Thermalright Levita Vision LCD, and M6 RGB (OpenRGB CLI + `TakeControl`/`Restore`) are implemented (`M0`–`M6`). M7 Fan safety logic (`SafeDuty`) is compiled without UI wiring yet. See [docs/plan.md](docs/plan.md) and [docs/handoff.md](docs/handoff.md).

## Layout

- `core/` — background daemon (`sysvane-core.exe`, Rust): sensors, tray, IPC pipes, trust checks, and device modules.
- `wire/` — shared IPC contract (`sysvane-wire`): pipe names, protocol version, command & snapshot types.
- `desktop/` — on-demand flyout and dashboard (`sysvane-ui.exe`, Tauri 2 + React/Vite) and TS mirror `desktop/src/wire.ts`.
- `ui/` — the GPUI window (`sysvane-gpui.exe`), in progress; replaces `desktop/` once it has every feature.
- `map/` — ICM system map of objects, processes, and change-impact waterfalls (`map/AGENTS.md`).
- `docs/` — architecture, plan, handoff, device specs, release notes, and dated research.
- `branding/logo/` — logo kit and icon build scripts.
- `tools/` — read-only hardware probes; `scripts/` — release helpers (`bump-version.ps1`).
- `DESIGN.md` — design system.
- `AGENTS.md`, `skills-lock.json`, `.agents/skills/` — shared agent instructions and `skills.sh` skills.

## Requirements

- Windows 11.
- Rust with the MSVC toolchain and Visual Studio C++ Build Tools.
- Node.js.

## Development

```powershell
cargo build -p sysvane-core   # the UI starts sysvane-core.exe from its own folder
cd desktop
npm install
npm run tauri dev
```
