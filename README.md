# Widetok

Local AI token and cost tracker in pure Rust: CLI + a Rune-native desktop dashboard. No JavaScript, no Electron, no web UI.

## Run

```powershell
cargo run -p wt-cli -- scan            # ingest agent logs into the local store (incremental)
cargo run -p wt-cli -- overview        # totals, agents, models, projects, tools, sessions
cargo run -p wt-cli -- pricing update  # refresh prices from LiteLLM and reprice stored rows
cargo run -p wt-app                    # desktop dashboard
```

Prebuilt binaries come from tagged releases (`v*`), built by `.github/workflows/release.yml`:

- `widetok-windows-x64.zip` – `Widetok.exe` (dashboard), `widetok-cli.exe` (CLI), README/LICENSE/NOTICE.
- `widetok-macos-<arch>.dmg` – `Widetok.app` (dashboard, CLI at `Widetok.app/Contents/MacOS/widetok-cli`) and an Applications shortcut. The build is ad-hoc signed only: right-click → Open the first time, or `xattr -dr com.apple.quarantine /Applications/Widetok.app`.

`wt-cli` commands: `scan [--full]`, `overview|daily|agents|models|projects|tools|sessions [--days N] [--json]`, `export --json`, `pricing update|show`, `paths`. The first CLI argument defaults to `overview`.

Data lives in `%APPDATA%\Widetok` (Windows), `~/Library/Application Support/Widetok` (macOS), or `$XDG_DATA_HOME/widetok`; override with `WIDETOK_DATA_DIR`.

## Dashboard

- **Overview** – tokens, cost, calls and active days against the previous equal window; daily tokens/cost chart; token share by agent; top models, projects, tool attribution and recent sessions.
- **Agents / Models / Projects / Tools / Sessions** – full tables for the selected period (7d / 30d / 90d).
- **Themes** – Widetok (blue on navy) and Noir (black / white / gray with low-contrast blue, red and green accents). The choice is remembered in `<data dir>/theme`.
- **Live data** – the UI thread only holds a `Report` snapshot; a worker thread owns SQLite, runs the startup scan and answers period changes. `Scan now` triggers another incremental scan.

Snapshots for UI review:

```powershell
$env:WIDETOK_NO_AUTOSCAN = "1"   # keep headless snapshots in the resting state
cargo run -p wt-app -- --snap target/ui-widetok.png
cargo run -p wt-app -- --scene noir --snap target/ui-noir.png
```

Scenes: `noir`, `noir-overview`, `cost`, `agents`, `models`, `projects`, `tools`, `sessions`.

## Agents and attribution

Parsers live in `crates/wt-parsers`:

| Agent | Source | Notes |
|---|---|---|
| ZCode | `~/.zcode/cli/db/db.sqlite` | `model_usage` + `tool_usage`; cached prompt tokens subtracted from input; cost priced from the price table |
| OpenCode | `~/.local/share/opencode/opencode*.db` | 2.x `session_message` payloads; falls back to the 1.x `message` table |
| OMP, Pi | `~/.omp/agent/sessions`, `~/.pi/agent/sessions` | JSONL; shared parser; copied fork history dedupes by entry id + timestamp |
| Codex | `~/.codex/sessions`, `archived_sessions` | prefers `token_usage_record`, falls back to `token_count` deltas; plain and `.zst` rollouts |
| Claude Code | `~/.claude/projects` | assistant usage entries with cache creation/read tokens |

Only names are stored for attribution: tool call kind (`tool`, `mcp`, `skill`, `shell`, `subagent`), name, and MCP server. Prompts, code and command arguments never reach the store. Tool rows carry the full cost of each turn that used the tool, so those rows overlap.

Costs are integer micro-USD. Agents that report their own cost keep it (`cost_source = reported`); otherwise the price for the canonical model name is applied (`priced`, or `unpriced` when unknown; free models are zero). Bundled prices cover the common models and `pricing update` caches LiteLLM's full table.

## Layout

- `crates/wt-core` – record model, ids, tool classification, project keys, pricing.
- `crates/wt-parsers` – one module per agent, each with fixtures.
- `crates/wt-store` – SQLite schema (WAL), incremental scan checkpoints, repricing, aggregated reports.
- `crates/wt-cli` – `widetok` binary.
- `crates/wt-app` – `widetok-app` Rune dashboard (`theme.rs` holds the palettes).

Check: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

## Status

Working now: local ingest, store, reports, pricing, CLI, dashboard with live data, period picker and theme switcher.

Not built yet: encrypted Google Drive sync, live quota widgets, budgets/forecasts, tray/background daemon, packaging, the 3D compositor layer and the extra Codex-style / Claude-style skins. macOS is untested on real hardware.
