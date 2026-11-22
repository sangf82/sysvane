---
name: release
description: Prepare a SysVane release: verify checks, draft docs/releases/vX.Y.Z.md for review, then bump, tag, push and watch CI after explicit approval.
---

# SysVane Release

Release flow for `/release [X.Y.Z, default: next patch]`. Run only when the user explicitly invokes `/release`. Never start it unasked, and during normal work ask about commits only.

1. **Check.** Must be on `main`, tree clean (list anything else and stop), and `git fetch` shows nothing to pull. Run `trail check`, `cargo test -p sysvane-core -p sysvane-wire`, `cd desktop; npm run build` (optionally via a stronger verification agent with `delegate_task`). Stop on any failure and report it.
2. **Version.** Use the version argument if provided; otherwise take the latest `vX.Y.Z` tag (`git tag --sort=-v:refname`) and increment patch by 1. State it.
3. **Changelog.** Read `git log <last tag>..HEAD` and diff stats. Write `docs/releases/v<version>.md` for users, not developers: short sections (`Added`, `Changed`, `Fixed`), one line each, plain words, no commit hashes. Mention hardware or safety changes explicitly. Show the full text to the user.
4. **Wait.** Stop and ask the user to review. Edit the file on request. Do nothing further until they approve.
5. **Release (after approval only).**
   - Review the changelog and the diff since the last tag with a stronger review agent via `delegate_task` before pushing; fix anything it finds.
   - Run `powershell -NoProfile -File scripts\bump-version.ps1 <version>`.
   - Commit the bump and the changelog: `Release v<version>`.
   - Create tag `git tag v<version>`.
   - Before either `git push` (`git push origin main` and `git push origin v<version>`), ask the user once more and wait for an explicit yes. Changelog approval alone is not enough.
   - Watch the Release workflow (`gh run watch`), where CI builds the signed installer and publishes the pre-release with the changelog as notes.
6. **Report.** Share the release URL or the failing CI step. If CI fails, do not retag or force-push: report and ask. Rollback for a bad release (`gh release delete`, `git push --delete origin v<version>`) happens only on the user's explicit word.
