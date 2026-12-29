# Widetok

Local AI token and cost tracker in pure Rust: CLI + a Rune-native desktop dashboard. No JavaScript, no Electron, no web UI.

## Run

Use Rust stable (1.99 or newer). On macOS, run the commands below in Terminal from the repository root.

```sh
cargo run -p wt-cli -- scan            # ingest agent logs into the local store (incremental)
cargo run -p wt-cli -- overview        # totals, agents, models, projects, tools, sessions
cargo run -p wt-cli -- pricing update  # refresh prices from LiteLLM and reprice stored rows
cargo run -p wt-app                    # desktop dashboard
```

For local builds, run `cargo build --locked --release -p wt-app -p wt-cli`. On Windows the dashboard is `target\release\widetok-app.exe`. On macOS the binary is `target/release/widetok-app`. Close the previous copy before starting a new one.

## Release policy

Only publish a release when the owner explicitly requests one. Regular pushes run CI checks. They do not create tags, change versions, or publish binaries. See [AGENTS.md](AGENTS.md) for the same rule on both computers.

For an approved release, select the requested `v*` tag in the manual release workflow and enter that exact tag in `release_tag`. A tag push alone does not start packaging. Release artifacts include

- `widetok-windows-x64.zip` – `Widetok.exe` (dashboard), `widetok-cli.exe` (CLI), README/LICENSE/NOTICE.
- `widetok-macos-<arch>.dmg` – `Widetok.app` (dashboard, CLI at `Widetok.app/Contents/MacOS/widetok-cli`) and an Applications shortcut. The build is ad-hoc signed only: right-click → Open the first time, or `xattr -dr com.apple.quarantine /Applications/Widetok.app`.

`wt-cli` commands: `scan [--full]`, `overview|daily|agents|models|projects|devices|tools|sessions [--days N] [--json]`, `export [--out FILE]`, `sync`, `pricing update|show`, `paths`. The first CLI argument defaults to `overview`.

Data lives in `%APPDATA%\Widetok` (Windows), `~/Library/Application Support/Widetok` (macOS), or `$XDG_DATA_HOME/widetok`; override with `WIDETOK_DATA_DIR`.

## Dashboard

- **Overview** – choose **Today**, **This week** (Monday through today) or **This month** (first of the month through today) for the headline. The comparison uses the preceding calendar day, week or month. The top bar controls the trailing period for the other cards, charts and tables.
- **Agents / Models / Projects / Tools / Sessions** – ranked breakdowns and recent sessions for 7, 30, 90 or 365 local calendar days, including today. Filter by device and agent. The cost tile flags calls with missing prices.
- **Skills** – rank by calls, turn tokens or known cost. Each skill receives the tokens and known costs of a turn once, regardless of repeated calls in that turn. Several skills on one turn can share those tokens. Hover over a row for the exact count, last use and unpriced turns.
- **Devices** – every known computer, including ones with no recorded activity in the period, with its name and operating system. Device and agent filters on other tabs do not narrow this comparison.
- **Themes** – Widetok (blue on navy) and Noir (black / white / gray with low-contrast blue, red and green accents). The choice is remembered in `<data dir>/theme`.
- **Live data** – a worker scans changed logs at startup and every 60 seconds while the desktop is open. The title bar shows the last successful scan. Use **Scan now** for an immediate refresh. Set `WIDETOK_NO_AUTOSCAN=1` to disable automatic scans. Each scan checks file size and modification time, including SQLite WAL files. A changed file is parsed again and duplicate usage IDs are ignored.
- **Sessions** – Overview shows the latest six sessions. Open Sessions for pages of 14, search by project, model, agent, device or session ID, and select a row to see token counts, calls, and costs by model. The search matches any turn and keeps the entire session within the selected date range. The CLI report retains the latest 14 rows and includes the total session count.

## Profile

Open **Profile** for lifetime tokens, the highest daily total, streaks and the longest session span. The span measures the time between the first and last recorded calls in a session. A streak counts consecutive local days with calls and stays current through the day after the last call. Choose **All devices** or a single computer. The profile has its own device selection and uses all history in the local database, including imported usage.

Switch between **Daily**, **Weekly** and **Cumulative** for the last 365 days. Hover over a day for its exact token and call counts. Agents and models rank by tokens. Tools and skills rank by calls. Widetok reads skill names from structured tool calls and explicit reads of a skill’s `SKILL.md`. Completed ZCode and OpenCode calls use the matching message metadata. Failed calls with a recorded failure status are excluded for those agents. Calls with no recoverable name are counted separately. A scan can repair earlier attribution from available logs without adding another usage record.

Use **Edit profile** to set your nickname, username, bio, HTTPS link and photo. In **Showcase**, choose a suggested project or **Add project** to create a card. Each of the three cards can have its own picture, name, bio and GitHub repository. Enter a GitHub URL or `owner/repo`, or leave the field blank to hide the link. Choose **Edit** on a card to change or remove it. Photos and project pictures accept PNG, JPEG and WebP up to 5 MB. These settings live in `<data dir>/profile.json`. Paired computers exchange the profile, avatar and Showcase through the same encrypted vault as usage. Install the updated app on each computer. Each field syncs independently, with the latest edit winning when both computers change the same field. Showcase cards sync as a single list. Removing a photo or project also syncs. Leaving a vault preserves the local profile.

**Preview & share** lets you hide the bio, records or activity before saving a PNG. The preview includes your identity and lifetime token total. Project names, links, device names, costs, subscription details and usage rankings stay outside the export.

## Subscription allowances

**Allowances** reads the most recent Codex rate-limit event from local rollouts. For ChatGPT Plus, the provider can report a five-hour window and a weekly window. The app shows the remaining percentage, the reported reset time in local time, and when the reading was recorded. After a reset passes, the app waits for a fresh reading. The next Codex activity and scan can supply it.

ChatGPT and Codex can share allowance. The provider percentages cannot be converted into a fixed number of tokens from local logs. Use **Settings → Usage** in ChatGPT for the account view. Widetok reads local logs without requesting an account password or API key.

**Monthly counters** automatically show each agent with activity this calendar month. These totals reset on the first day of each month in local time. To follow a subscription cycle, select the agent, enter its renewal day and optionally a token limit. Choose **Use calendar month** to remove the override. The counter uses all recorded tokens for that agent across devices in this database, including cached tokens. A renewal on the 31st falls on the final day of shorter months. The settings stay local. These are estimates and can differ from provider usage when an agent connects to multiple accounts or models.

## Sync

The Sync tab supports direct LAN or Tailscale hosting, a shared cloud folder, and a dedicated private Telegram channel. The desktop app checks for updates every 15 seconds while idle. Keep the host app open for direct sync.

For Telegram, open **Sync → Use Telegram instead**. Send `/newbot` to @BotFather and paste the token it returns. Create a private channel, add the bot as an administrator with permission to post and edit messages, and post an unpinned test message. Copy the message link and paste it into Widetok. The app accepts private `t.me/c/…` links, negative channel IDs, and public @usernames. Keep the app open during the first upload. Sync shows an estimate and automatically retries after Telegram's requested wait.

The Telegram index is a pinned document shared by both computers. Each computer retains local upload receipts and checks the published index. If concurrent edits hide an upload, a later sync restores its entry without sending the same file again. Both computers should run the updated build. Keep the app open so it can retry after interruptions.

Use `widetok sync host`, `widetok sync init --folder PATH` or `widetok sync telegram --token TOKEN --chat CHANNEL` to create a vault. Join using `widetok sync join --code CODE` and add `--folder PATH` for a shared folder. Pairing codes contain the vault key and, for Telegram, the bot token. Use a channel with no pinned messages and grant the bot permission to post and pin.

`widetok sync status` lists devices. `widetok sync run` exchanges records. Leaving a vault removes imported records from this device and keeps local usage and encrypted shards.

## Snapshots

Snapshots use the stored report. On macOS, run `cargo run -p wt-app -- --size 900x680 --snap target/ui-widetok.png`.

```powershell
cargo run -p wt-app -- --snap target/ui-widetok.png
cargo run -p wt-app -- --scene noir --snap target/ui-noir.png
```

Scenes include `noir`, `noir-overview`, `cost`, `agents`, `models`, `projects`, `devices`, `tools`, `skills`, `sessions`, `profile`, `allowances`, `year`, `sync`, `sync-on`, and `sync-telegram`.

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
- `crates/wt-app` – `widetok-app` Rune dashboard. `worker.rs` handles background jobs, `sessions.rs` handles search and pagination, `profile.rs` handles local profiles and PNG previews, `allowance_ui.rs` shows subscriptions, `sync_ui.rs` handles pairing, and `theme.rs` holds the palettes.

Check: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

## Status

Local ingest, reports, pricing, encrypted sync, the CLI, and the desktop dashboard are available on Windows and macOS.

The desktop app runs scans and sync while open. Local usage history remains available offline.
