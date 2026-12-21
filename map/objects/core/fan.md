---
type: object
cluster: core
universe: ghost
status: verified
entity: core/src/modules/fan/mod.rs
description: Unwired M7 Fan Phase 2A pure-logic safety engine (SafeDuty, curves) awaiting hardware check
---

# fan

Pure-logic M7 Fan Phase 2A engine (`core/src/modules/fan/`). Compiled and unit-tested, **not wired** to `Module`, `wire/`, or `desktop/` yet. Verified 2026-12-21 against `2edc59b`.

## Why this shape

Super I/O fan writes carry thermal damage risk if colliding with `WinRing0x64.sys` / `AsIO3.sys` / `CtiAIo64.sys`. Keeping `SafeDuty` pure and unwired prevents any write until real headers (`AIO_PUMP`, `NCT6701D`?) and floors are confirmed.

## Shape

- `core/src/modules/fan/mod.rs:3` — `// shortcut: no caller until Phase 2B`.
- `core/src/modules/fan/curve.rs:11-14` & `safety.rs:16-28` — contain `TODO(owner): confirm before Phase 3`.
- `core/src/modules/fan/{backend,config,curve,safety}.rs` — fake backend trait and safety floor tests only.

## Connected to

- **owns:** `SafeDuty` invariants, curve evaluation, fake backend
- **owned-by:** `core/src/modules/mod.rs` (exported module only; not spawned in `devices.rs`)
- **joins:** none yet
- **looks-like-but-is-not:** a live hardware controller (do **not** wire to UI before Phase 2B read-only check!)

## If you change this

- **Hits:** `core/src/modules/fan/*` unit tests, `docs/devices/fan/{research,safety-review}.md`.
- **Does not hit:** `wire/`, `desktop/`, installed runtime, other device modules.

## Surfaces

| Surface | Role |
|---|---|
| `cargo test -p sysvane-core` | Pure-logic tests against fake backend |

## See

- Source: `core/src/modules/fan/mod.rs`, `core/src/modules/fan/safety.rs`
- Research & safety: `docs/devices/fan/research.md`, `docs/devices/fan/safety-review.md`
