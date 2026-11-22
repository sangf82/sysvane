---
name: milestone
description: Start the next SysVane milestone: read the plan, grill the owner on open questions, then plan, implement, test with a stronger verifier agent, and review.
---

# SysVane Milestone

Run when the user invokes `/milestone [M5|M6|...; default: Next in docs/handoff.md]`. The active Antigravity model leads and implements (using `rust-core`, `frontend-ui`, and `scout` as needed); for testing and safety-critical verification, delegate to a stronger verification/review agent via `delegate_task`.

1. **Orient.** Read `docs/handoff.md` (`State`, `Next`, `Not verified`) and the target milestone in `docs/plan.md`. Use `scout` for code lookups. If the tree has uncommitted work, ask whether to commit first.
2. **Grill.** List the milestone's "Open questions" and "Not verified" items. Ask the owner with `ask_question`, one decision at a time (max 4 per round), recommending an option. Do not guess an answer the plan says to ask about. Record answers in the handoff.
3. **Plan.** Break the milestone into 3 to 8 concrete tasks, each with a "done when" check from the plan. If the plan touches hardware-writing code (DDC, LCD, fans) or `guard-monitor.ps1`, review the plan with a stronger model via `delegate_task` before writing code.
4. **Develop.** Rust in `core/` or `wire/`: implement directly or delegate to `rust-core`; UI in `desktop/`: implement directly or delegate to `frontend-ui`. One task at a time; ensure `wire/` and `desktop/src/wire.ts` stay in sync.
5. **Test & Verify.** After implementation, delegate test execution and edge-case verification to a stronger model via `delegate_task` (role `test`, running `cargo fmt --all -- --check`, `cargo clippy -p sysvane-core -p sysvane-wire --all-targets -- -D warnings`, `cargo test -p sysvane-core -p sysvane-wire`, `cd desktop; npm run build`, or `verify` for quick trimmed checks). Fix any reported failures. Tests use fake devices only; real-hardware checks are listed for the owner and never run by an agent.
6. **Review.** Run a diff review (and delegate safety-relevant reviews—DDC, LCD, fans, `guard-monitor`—to a stronger review model via `delegate_task`).
7. **Close.** Update `docs/handoff.md` (`State`, `Next`, `Not verified`), run `trail note` for decisions and dead ends, then ask the owner whether to commit. Do not mention release; that is `/release`.
