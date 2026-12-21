# SysVane

Very low-RAM, tray-first Windows app replacing ASUS Armoury Crate and vendor device suites. Rust core plus a React UI. Status and plan: `docs/handoff.md` (read first, update when a step ends), `docs/plan.md`, `docs/architecture.md` (tree and rules).

## Start a task

1. `trail ask "<task>" --source` before grepping. Past decisions, dead ends and gotchas live in `.trail/learnings/`; they replace long rule lists here.
2. Work in the right place: Rust in `core/`, `wire/` (agent `rust-core`); UI in `desktop/`, `DESIGN.md`, `branding/` (agent `frontend-ui`). `wire/` and `desktop/src/wire.ts` change together.
3. Before commit, push or PR: `trail check`. Save what the code cannot say (a cause found after failed attempts, an approach dropped and why) with `trail note`.

## Commands

- `cargo test -p sysvane-core -p sysvane-wire`, `cargo clippy -p sysvane-core -- -D warnings`
- `cd desktop; npm run build` (type-check and build), `npm run tauri dev` (run; build the core too, the UI starts `sysvane-core.exe` from its own folder)
- Release: only when the user asks (`/release`, `.claude/commands/release.md`). It drafts `docs/releases/vX.Y.Z.md`, waits for the user's review, and only then bumps, tags, pushes and lets CI build. During normal work ask about commits, never about releases. Signing key and update channel: see trail learnings on updates.

## Invariants

- No Tauri, WebView, React or async runtime in `sysvane-core`; background RAM is the goal.
- The UI never touches hardware. Each module enforces its own safety in the core. Validate every command and profile from the UI or disk in the core.
- Tests use fake devices, never real hardware.

## Hardware safety (irreversible, always applies)

- Monitor DDC: never write `0x04`/`0x05`/`0x06`/`0x08` (factory reset), `0xD6`/`0xC6` off or standby, or `0x60` (input) unless the user explicitly accepts losing video. All writes go through one guarded function; no flag unlocks them. Never guess a value before reading it.
- LCD: never send command types 4 or 5 (OTA); stop if the panel reports PM 32 or 50.
- `.claude/hooks/guard-monitor.ps1` blocks these in shell calls. `SYSVANE_ALLOW_UNSAFE=1` bypasses it only when the user accepts losing the display.

## UI testing

`agent-desktop` only on SysVane: `agent-desktop snapshot --app sysvane-ui.exe -i`, headless (`set-value`, not `type`), `--timeout-ms 30000` on cold start. Run `agent-desktop skills get desktop` and `skills get platform` first. Never another app or the whole desktop.

## Model roles

- Sonnet leads and decides. Opus advises: call the advisor before choosing an approach for a milestone, before finishing code that writes to hardware (DDC, LCD, fans) or changes `guard-monitor`, and before pushing a release. Haiku does cheap legwork: `scout` (read, find, trace, answers with `file:line`) and `verify` (runs fmt, clippy, tests, build; returns only failures). `rust-core` and `frontend-ui` write code on Sonnet.
- Delegate lookups to `scout` and test runs to `verify` instead of reading files or test output in the main session.
- Flow: `/status` (new session briefing) → `/milestone` (grill the owner, plan, develop, test, review) → `/handoff` (end the session: rewrite `docs/handoff.md`, trail notes) → `/release` (changelog review, tag, CI). Between them, ask only about commits.

## Agents and skills

- `rust-core` preloads `rust-best-practices`; `frontend-ui` preloads `impeccable`, `animate-ui`, `agent-desktop`. `impeccable` and `rust-best-practices` are not hidden (hiding them blocks preload); prefer delegating to the agents. The user types `/unslop` for a review pass.
- Hooks (`.claude/hooks/`): `format-rust` after `.rs` edits; `lint-on-stop` runs fmt, clippy and `tsc` on files edited since the last clean pass, and blocks the stop once on failure.
- Claude Code questions: use the `claude-code-guide` MCP first.
<!-- pane-agent-context:start -->
## Pane

This repository is used with [Pane](https://runpane.com). Drive it with the CLI or the `pane` MCP server.

Pane: one per feature (one worktree, one branch). Before creating one, find the feature's Pane (`runpane panes list --json`, match the branch) and create one only when none exists. Tab: reviews, review reruns, QA, fixes and follow-ups for a feature go in new tabs in its Pane (`runpane panels create --pane <id>`), never a new Pane or a plain `git worktree`. With the MCP tools, open a tab with `panels_create`, or `agents_start` with `pane`.

When you need the person (a choice, an approval, a short answer), call the `notify` MCP tool (or `runpane notify`) instead of asking in the terminal. If it returns `waiting`, call it again with `resume`; if it returns `unavailable`, ask in the terminal. Claude's own card (AskUserQuestion) is only for a quick question in the chat the person is typing in, about their latest message, that steers only this turn; everything else is an approval card, and Codex and other agents always use one. A worker in a Pane Session (`PANE_SESSION_DIR` set, `PANE_ORCHESTRATION_SESSION_ID` unset) doesn't call `notify`: it reports blocked to its orchestrator with `runpane report --state blocked --question "<question>"`. Its orchestrator relays that card with `runpane notify --relays <item> ...`, the answer goes straight to the worker's tab, and the orchestrator records it with `runpane inbox ack <item> --decision <D-n>`. For an API key, token or password, call `secrets_request` (or `runpane secrets request`), never `ask`; if that returns `unavailable`, ask the person to save it in Pane under Settings > Secrets. For a secret from 1Password, call `secrets_lease` (or `runpane secrets lease`) and wait; on `SECRET_LEASE_ENDED`, run the next step it names.

To free disk or memory, run `runpane machine health` and delete only with `runpane machine cleanup` (a dry run until `--yes`), never `rm`. Put QA roots and test instances in the Pane's scratch folder (`$PANE_SCRATCH_DIR`).

Loops: before `runpane loops create` or `loops update`, read its `--help`. A loop runs while the person is away, so it reaches them only through cards that wait, keeps a ledger so it never repeats itself, and keeps its prompt in a file.

CLI: `npm i -g runpane` (or `npx --yes runpane@latest`), then `runpane doctor --json`. Full command reference: `runpane agent-context --json`.

Devices: the `device_*` MCP tools (or `runpane devices`) open an iOS simulator or Android emulator as a tab in the calling Pane, then drive it. `runpane docs read --doc docs/DEVICES.md` has the rest.

Browser work in Pane: for any work in a web page (opening it, reading a signed-in page, clicking, typing, screenshots, checking your own change), use Pane's browser tools, browser_* or runpane browser. They drive Pane's browser, which is shared with the person and signed in as them. Use another browser tool (Claude in Chrome, Playwright MCP, a Playwright or Puppeteer script, curl on a page that needs sign-in) only when browser_* is unavailable, when it fails twice on the same step, or when the person names that tool. Public pages you only need to read may use web fetch.

MCP: packaged Pane registers a stdio server named `pane` with Claude Code, Codex, and Cursor. Check the connection with `claude mcp list`, `codex mcp list`, or `agent mcp list`. Cursor may ask you to enable `pane` with `agent mcp enable pane`. If tools are missing, add it in the agent's MCP settings: Claude Code `claude mcp add --scope user pane -- npx --yes runpane@latest mcp`; Codex (`~/.codex/config.toml`) table `[mcp_servers.pane]` with `command = "npx"` and `args = ["--yes", "runpane@latest", "mcp"]`; Cursor (`~/.cursor/mcp.json`) uses `mcpServers.pane` with the same `npx` command and args; any other stdio client uses them too.
<!-- pane-agent-context:end -->
