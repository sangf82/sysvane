---
title: Agents only preload skills that are not marked user-invocable-only
author: Sangf82
date: 2026-11-16
branch: main
cost: { minutes: 95, tokens: 352473 }
id: l-cda76550
scope: repo
status: active
src: agent
touches:
  - AGENTS.md
  - desktop/src-tauri/capabilities/default.json
  - desktop/src-tauri/src/lib.rs
  - desktop/src-tauri/tauri.conf.json
  - desktop/src/App.tsx
  - desktop/src/lib/i18n.ts
  - desktop/src/lib/theme.ts
  - desktop/index.html
  - desktop/src/components/UpdateNotice.tsx
  - desktop/src/components/layout.tsx
---

## Decided
rust-core and frontend-ui preload their skills, so those skills must not be hidden from the main session. impeccable and rust-best-practices were removed from the hiding list; unslop and logo-design stay hidden.
The release workflow joins the release body into one string before writing latest.json.
`beforeDevCommand` builds the release core first, so the copy Tauri makes is current.

## Tried and ruled out
Hiding the preloaded skills to keep the main session small: a skill set to user-invocable-only is not injected into the agent either. rust-core did not see rust-best-practices and frontend-ui did not see impeccable until the setting was removed.
Writing the body as printed by gh: PowerShell turns multi-line output into an array, so notes became a JSON array and the Tauri updater could not read the manifest. The UI swallows a failed check on purpose, so an installed 0.0.3 showed no update at all.
Building only the debug core: the `resources` entry in tauri.conf.json points at target/release/sysvane-core.exe, and the Tauri build script copies it over target/debug/sysvane-core.exe at every dev start. A stale release core (older protocol) gave the "SysVane needs an update" screen in dev, and a running core locks the copy (os error 32), which fails the build.

## Watch out
Check a new preload by asking the agent, with no tools, whether the skill text is in its context. Hiding a skill that an agent lists under `skills:` silently breaks that agent.

In the code: `.claude/settings.json` (`skillOverrides`), `.claude/agents/rust-core.md`, `.claude/agents/frontend-ui.md`, `AGENTS.md` (Agents and skills).
A wrong manifest is silent for users. After a release, download latest.json and check that notes is a string and version is the new tag. A bad manifest is repaired by re-uploading it to the `updates` release, no retag needed.

In the code: `.github/workflows/release.yml` (the `$notes` line), `desktop/src/lib/update.ts`.
Stop every sysvane-core before tauri dev; an elevated one needs an admin terminal to stop. The core in a debug build starts without the scheduled task and without administrator rights, so "Restart as administrator" cannot work in dev and CPU temperature appears only when tauri dev runs from an admin terminal. That button is only testable on an installed build.

In the code: `desktop/src-tauri/tauri.conf.json` (beforeDevCommand, resources), `desktop/src-tauri/src/core_proc.rs` (`start`, debug branch).
