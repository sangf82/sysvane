# SysVane

Low-RAM, tray-first Windows app (Rust core + Tauri/React UI) replacing ASUS Armoury Crate and vendor suites. One shared `AGENTS.md` for Claude Code, Antigravity, Pi, and other agents.

## Route by task

| Task | Read first |
|---|---|
| Current status / next step | `docs/handoff.md` |
| Milestones & roadmap | `docs/plan.md` |
| Repo layout & design rules | `docs/architecture.md` |
| Edit impact / nouns / verbs | `map/AGENTS.md` |
| Rust (`core/`, `wire/`) | `rust-core` agent; skill `rust-best-practices` |
| UI (`desktop/`, `DESIGN.md`, `branding/`) | `frontend-ui` agent; skills `animate-ui`, `agent-desktop`, `unslop` (`/unslop` only) |
| IPC / privilege / installer audit | skill `security-audit` |

## Commands

- Rust: `cargo fmt --all -- --check`, `cargo clippy -p sysvane-core -p sysvane-wire -p sysvane-ui-logic -p sysvane-gpui -p sysvane-cli --all-targets -- -D warnings`, `cargo test -p sysvane-core -p sysvane-wire -p sysvane-ui-logic -p sysvane-gpui -p sysvane-cli`
- CLI (test the core without a UI): `cargo build -p sysvane-core -p sysvane-cli`, then `target/debug/sysvane.exe start` (UAC), `status`, `watch`, `scan` or `set <device> <control> <value>` (changes real hardware); `--json` for the raw snapshot.
- GPUI UI: `cargo run -p sysvane-gpui`; without a core, run `cargo run -p sysvane-gpui --example fake_core` first. One module per page in `ui/src/pages/`.
- Quick build: `cargo build --profile quick -p sysvane-core` (thin LTO + 16 codegen units; use for daily optimized testing, keep `--release` for releases).
- UI: `cd desktop; npm run build` (`tsc && vite build`); `npm run tauri dev` (build core too).
- Release: only when asked (`/release`, drafts `docs/releases/vX.Y.Z.md` before bumping/tagging).
- Skills (`skills.sh`): canonical third-party skills live in `.agents/skills/` (tracked in `skills-lock.json`; `.claude/skills/` links via junctions).

## Invariants & Hardware Safety (irreversible)

- No Tauri, WebView, React, or async runtime in `sysvane-core`. UI never touches hardware; validate every command/profile in the core; tests use fake devices.
- Change `wire/` and `desktop/src/wire.ts` together (mirror test enforces parity).
- **Monitor DDC**: never write `0x04`/`0x05`/`0x06`/`0x08` (factory reset), `0xD6`/`0xC6` (off/standby), or `0x60` (input) unless the user accepts losing video; one guarded write function; read before writing.
- **LCD**: never send command types 4 or 5 (OTA); stop on PM 32 or 50.
- Hooks enforce `guard-monitor.ps1` (do not set `SYSVANE_ALLOW_UNSAFE=1` without explicit consent), `format-rust.ps1`, and `lint-on-stop.ps1`.
- **UI testing**: `agent-desktop` only on `sysvane-ui.exe`, headless (`set-value`, not `type`, `--timeout-ms 30000` cold start).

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
