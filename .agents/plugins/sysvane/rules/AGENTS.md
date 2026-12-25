# SysVane Antigravity Harness

Root `AGENTS.md` remains the canonical project contract. This plugin adds the Antigravity-specific workflow, subagent, hook, and MCP wiring.

## Execution & Verification Model

- **Primary execution**: The active Antigravity model leads, plans, and executes directly (or delegates domain work to `rust-core`, `frontend-ui`, and read-only discovery to `scout`).
- **Testing & risky verification**: For milestone test/review gates, multi-file verification, or changes that write to hardware (DDC, LCD, fans) or modify safety guards (`guard-monitor.ps1`), delegate testing and review to a stronger verification/review model via `delegate_task` (or use `verify` for trimmed command output) before declaring done.

## Skills & MCP Discipline

- Third-party skills follow the `skills.sh` layout in `.agents/skills/` (tracked in `skills-lock.json`; `.claude/skills/` links to it via NTFS junctions).
- Use `unslop` only when the user invokes `/unslop` for a polish/review pass.
- For UI component lookup in `desktop/`, prefer the `sysvane-shadcn` MCP tools when available.

## Safety & Lifecycle Hooks

- Hook scripts live in `.claude/hooks/` (single source of truth; `.agents/plugins/sysvane/hooks.json` invokes them with `-Format agy`).
- `.claude/hooks/guard-monitor.ps1` guards `run_command`, `call_mcp_tool` (`fastsh`), and `mcp__fastsh__*` against unsafe DDC/CI VCP writes (`0x04`/`0x05`/`0x06`/`0x08`, `0x60`, `0xC6`/`0xD6`, plus literal Win32 `SetVCPFeature(...)` calls) and restricts `agent-desktop` to `sysvane-ui.exe` headless usage. It fails closed on unreadable payloads. Never set `SYSVANE_ALLOW_UNSAFE=1` unless the user explicitly accepts losing video.
- `.claude/hooks/format-rust.ps1` runs `rustfmt --edition 2024` after `.rs` edits/writes.
- `.claude/hooks/lint-on-stop.ps1` checks changed Rust (`cargo fmt --check`, `cargo clippy -D warnings`) and TS (`tsc --noEmit`) files before finishing a turn, using `git status --porcelain -uall` and a per-worktree stamp in the git dir.
