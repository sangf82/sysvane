---
type: object
cluster: desktop
universe: live
status: verified
entity: desktop/src-tauri/src/lib.rs
description: Tauri 2 shell relaying named pipes, launching core, handling updater and NSIS config
---

# tauri-shell

Thin Tauri 2 shell (`desktop/src-tauri/`) wrapping the React UI. Verified 2026-12-21 against `2edc59b`.

## Why this shape

Separating shell IPC (`lib/host.ts`, `lib/update.ts`) keeps React portable and ensures the heavy WebView2 process disappears when closed while `sysvane-core` stays resident.

## Shape

- `desktop/src-tauri/src/{lib,core_proc,relay,lcd,window,icon,main}.rs` — starts `sysvane-core.exe` from its own folder when missing, relays JSON lines between named pipes and WebView, manages flyout/dashboard windows.
- `desktop/src-tauri/tauri.conf.json` — `mainBinaryName: "sysvane-ui"`, `perMachine` NSIS, `installerHooks: "installer-hooks.nsh"`, updater endpoint (`updates/latest.json`) and public key.
- `desktop/src/lib/host.ts` & `desktop/src/lib/update.ts` — the only frontend files allowed to call Tauri APIs.

## Connected to

- **owns:** WebView window lifecycle, pipe relay, Tauri updater plugin
- **owned-by:** root Cargo workspace (`Cargo.toml`)
- **joins:** `wire/`, `desktop/src/lib/host.ts`, `desktop/src/lib/update.ts`, `.github/workflows/release.yml`
- **looks-like-but-is-not:** `sysvane-core.exe` (background daemon)

## If you change this

- **Hits:** `desktop/src-tauri/tauri.conf.json`, `desktop/src/lib/host.ts`, `desktop/src-tauri/installer-hooks.nsh`, `.github/workflows/release.yml`.
- **Does not hit:** `core/src/sensors/*`, `core/src/modules/fan/`.

## Surfaces

| Surface | Role |
|---|---|
| `desktop/src/lib/host.ts` | Only command/snapshot bridge for React |
| `tauri-plugin-updater` | Checks signed `latest.json` on GitHub tag `updates` |

## See

- Source: `desktop/src-tauri/src/lib.rs`, `desktop/src-tauri/src/relay.rs`, `desktop/src-tauri/tauri.conf.json`
