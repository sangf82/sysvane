---
type: object
cluster: core
universe: live
status: verified
entity: core/src/system/trust.rs
description: Named-pipe ACLs, command validation, and SYSTEM/Admin ownership checks for data and executables
---

# trust-ipc

Security boundary between unelevated `sysvane-ui` (or any Medium-integrity process under the same user) and elevated `sysvane-core`. Verified 2026-12-21 against `2edc59b`.

## Why this shape

`sysvane-core` runs as Administrator. Both pipes and every executable/data directory it loads (`openrgb.exe`, `%ProgramData%\SysVane\`) must reject untrusted ACLs, symlinks, and oversized/unknown commands.

## Shape

- `core/src/system/trust.rs:59` — `pub fn refusal() -> Option<String>` (checks data-folder trust before RGB/LCD writes).
- `core/src/system/trust.rs:315` — `pub fn trusted_file(path: &Path) -> bool` (checks SYSTEM/Administrators ownership when elevated).
- `core/src/ipc/{access,commands,hub,pipe}.rs` — user-scoped ACLs on `\\.\pipe\sysvane-core` and `\\.\pipe\sysvane-core-cmd`, `MAX_COMMAND_BYTES = 512`, `deny_unknown_fields`.

## Connected to

- **owns:** pipe ACLs, `PROTOCOL` check on inbound commands, trusted-file/folder gate
- **owned-by:** `sysvane-core`
- **joins:** `core/src/modules/rgb/`, `core/src/modules/lcd/display.rs`, `desktop/src-tauri/src/relay.rs`
- **looks-like-but-is-not:** per-module input validation (`valid_mode`, `vcp::write`, `frame::send`)

## If you change this

- **Hits:** `core/src/ipc/*`, `core/src/system/trust.rs`, `desktop/src-tauri/src/relay.rs`, `rgb`/`lcd` callers of `trust::refusal()`.
- **Does not hit:** `desktop/src/styles.css`, `core/src/modules/fan/`.

## Surfaces

| Surface | Role |
|---|---|
| `desktop/src-tauri/src/relay.rs` | Connects to data/command pipes as current user |
| `security-audit` skill | Review checklist for changes here |

## See

- Source: `core/src/system/trust.rs`, `core/src/ipc/commands.rs`, `core/src/ipc/access.rs`
