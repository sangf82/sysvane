---
name: handoff
description: End the session and rewrite docs/handoff.md cleanly so a new Antigravity or Claude session can continue without questions.
---

# SysVane Handoff

Run when the user invokes `/handoff [optional note for the next session]`. The next session starts cold and reads `docs/handoff.md` first, so it must be enough on its own.

1. **Collect.** Run `git status --short`, `git log --oneline -5`, `git diff --stat`, review open tasks and what this session did. Include any free-text note the user supplied after `/handoff`. Read the current `docs/handoff.md`.
2. **Language.** If the handoff has no `Language:` line, ask the owner once: write the handoff in English or Vietnamese, and reply in which language? Then keep that choice on the line `Language: <en|vi>` and write the whole handoff in it.
3. **Rewrite `docs/handoff.md` from scratch, not append** (replace the old text; target under 40 lines, every token is read by `/status`). Drop finished items, history, and anything the code, `docs/`, or trail learnings already say (move lasting facts there, one line each). Keep only what the next session needs:
   - `Updated <date>`, `Language: <en|vi>`, and one-line **State**: milestone, what works, branch.
   - **Uncommitted**: each changed file or group and why; say whether it is ready to commit.
   - **Next**: the single next step, then 2 to 4 more, each concrete (file, command, "done when").
   - **Decisions**: only choices made this session that the code does not show, with the reason.
   - **Open questions**: what the owner must answer, with the options and your recommendation.
   - **Not verified**: what was not run or only partly checked, and on which hardware.
   - **Gotchas**: dead ends and traps seen this session, so the next session does not repeat them.
4. **Trail.** Save each lasting decision or dead end with `trail note` (not status, not what the diff shows).
5. **Check.** Run nothing heavy; if code changed and was not tested, say so under `Not verified`. Do not run release steps.
6. **Close.** Use the handoff language. Show the owner a 5-line summary and ask whether to commit the handoff (and any ready changes). Do not commit or push without a yes. Finish with: `Next session: run /status.`
