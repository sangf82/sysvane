---
type: process
status: verified
consumes:
  - ../objects/desktop/tauri-shell.md
  - ../objects/runtime/system-runtime.md
produces:
  - ../objects/runtime/system-runtime.md
---

# release-update

Version bump, tag-triggered NSIS build, updater signing, and GitHub `updates/latest.json` publication. Verified 2026-12-21 against `2edc59b`.

## Input → Movement → Output

Input: release changelog `docs/releases/vX.Y.Z.md`, matching version in `Cargo.toml` and `desktop/package.json`, and pushed tag `vX.Y.Z`. Movement: `.github/workflows/release.yml` runs tests, builds the signed NSIS installer with `TAURI_SIGNING_PRIVATE_KEY`, publishes a GitHub pre-release, and overwrites `latest.json` on the fixed `updates` tag. Output: installed clients read `updates/latest.json` and run `installer-hooks.nsh` (stopping old processes, ensuring SHA-256-verified PawnIO & OpenRGB, re-registering `SysVane Core`).

## Why this shape

GitHub's "latest release" link skips pre-releases, so beta updates use the fixed `updates` release tag. The updater private key stays strictly in GitHub Secrets.

## Steps

1. Draft and review `docs/releases/vX.Y.Z.md` (`.claude/commands/release.md` / `/release`).
2. Run `scripts/bump-version.ps1` so `Cargo.toml`, `desktop/package.json`, and tag `vX.Y.Z` match.
3. Push tag → `.github/workflows/release.yml` tests `sysvane-core`/`sysvane-wire`, runs `npx tauri build`, reads `docs/releases/$env:GITHUB_REF_NAME.md` (`release.yml:53`).
4. Uploads `latest.json` to tag `updates`.
5. On install/update, `desktop/src-tauri/installer-hooks.nsh` updates binaries, PawnIO 2.2.0, OpenRGB 1.1, and scheduled task `SysVane Core`.

## If you change this

- **Hits:** `docs/releases/`, `Cargo.toml`, `desktop/package.json`, `desktop/src-tauri/tauri.conf.json`, `desktop/src-tauri/installer-hooks.nsh`, `.github/workflows/release.yml`.
- **Does not hit:** `wire/src/*`, `core/src/modules/*`.

## Surfaces

| Surface | Role |
|---|---|
| GitHub Actions (`release.yml`) | Builds, signs, publishes pre-release and `updates/latest.json` |
| `desktop/src/lib/update.ts` | Client updater check |

## See

- Objects: [tauri-shell](../objects/desktop/tauri-shell.md), [system-runtime](../objects/runtime/system-runtime.md)
- Source: `.github/workflows/release.yml`, `desktop/src-tauri/installer-hooks.nsh`, `scripts/bump-version.ps1`
