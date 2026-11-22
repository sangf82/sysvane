# SysVane Antigravity Harness

Root `AGENTS.md` remains the canonical project contract. This plugin adds the Antigravity-specific workflow, subagent, hook, and MCP wiring.

## Execution & Verification Model

- **Primary execution**: The active Antigravity model leads, plans, and executes directly (or delegates domain work to `rust-core`, `frontend-ui`, and read-only discovery to `scout`).
- **Testing & risky verification**: For milestone test/review gates, multi-file verification, or changes that write to hardware (DDC, LCD, fans) or modify safety guards (`guard-monitor.ps1`), delegate testing and review to a stronger verification/review model via `delegate_task` (or use `verify` for trimmed command output) before declaring done.

## Skills & MCP Discipline

- Third-party skills in `.claude/skills/` are loaded via `.agents/skills.json` without duplication.
- Use `unslop` only as an explicit polish/review pass when requested; do not mix its direction with `impeccable` in the same pass.
- For UI component lookup in `desktop/`, prefer the `sysvane-shadcn` MCP tools when available.

## Safety & Lifecycle Hooks

- `hooks/guard-monitor.ps1` guards `run_command` against unsafe DDC/CI VCP writes (`0x04`/`0x05`/`0x06`/`0x08`, `0x60`, `0xC6`/`0xD6`) and restricts `agent-desktop` to `sysvane-ui.exe` headless usage. Never set `SYSVANE_ALLOW_UNSAFE=1` unless the user explicitly accepts losing video.
- `hooks/format-rust.ps1` runs `rustfmt --edition 2024` after `.rs` edits/writes.
- `hooks/lint-on-stop.ps1` checks changed Rust (`cargo fmt --check`, `cargo clippy -D warnings`) and TS (`tsc --noEmit`) files before finishing a turn.
- `hooks/trail-session-start.ps1` injects `.trail` / `.trail/learnings/` context at session start. Run `trail ask "<task>" --source` before exploring and `trail check` before commits.
