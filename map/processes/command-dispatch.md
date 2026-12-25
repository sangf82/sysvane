---
type: process
status: verified
consumes:
  - ../objects/desktop/devices-ui.md
  - ../objects/wire/wire-contract.md
  - ../objects/core/trust-ipc.md
produces:
  - ../objects/core/modules-host.md
---

# command-dispatch

Sends a validated UI command over the ACL command pipe to a device module thread and surfaces the result on the next 1 s snapshot. Verified 2026-12-21 against `2edc59b`.

## Input → Movement → Output

Input: a user action in React (`sendCommand(device, control, value)`). Movement: Tauri relays one JSON line (`MAX_COMMAND_BYTES = 512`) over `\\.\pipe\sysvane-core-cmd`, where the core checks `PROTOCOL`, `deny_unknown_fields`, and routes it into the target `Host`'s bounded queue (`QUEUE = 4`). Output: the module validates & runs on its own thread and projects updated `controls`, `busy`, `error`, `rgb_devices`, or `cards` into the next `Snapshot` on `\\.\pipe\sysvane-core`.

## Why this shape

Fire-and-forget commands plus snapshot truth avoid deadlocks when hardware hangs and prevent the UI from ever forging "applied" state.

## Steps

1. React calls `sendCommand` (`desktop/src/lib/host.ts`).
2. `desktop/src-tauri/src/relay.rs` writes one JSON line to `COMMAND_PIPE_NAME`.
3. `core/src/ipc/commands.rs` enforces ACL, size, `PROTOCOL = 10`, and strict serde schema.
4. `core/src/modules/devices.rs` queues `Job::Set` on the target `Host` (`core/src/modules/mod.rs`).
5. `Host` executes `module.set(...)`, logs errors, and snapshots state (`core/src/modules/mod.rs:208`).

## If you change this

- **Hits:** `wire/src/command.rs`, `desktop/src/wire.ts`, `core/src/ipc/commands.rs`, `core/src/modules/mod.rs`, `desktop/src/lib/host.ts`.
- **Does not hit:** `core/src/modules/fan/` (unwired).

## Surfaces

| Surface | Role |
|---|---|
| `sysvane-ui` | Producer of commands, consumer of snapshots |
| `sysvane-core` | Sole validator and executor |

## See

- Objects: [wire-contract](../objects/wire/wire-contract.md), [trust-ipc](../objects/core/trust-ipc.md), [modules-host](../objects/core/modules-host.md)
- Source: `core/src/ipc/commands.rs`, `core/src/modules/mod.rs`
