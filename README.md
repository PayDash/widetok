# Widetok

Widetok tracks AI token usage and estimated costs across your Mac and Windows computers. It reads local logs from agent harnesses like Codex, Claude Code and OpenCode and stores your history in SQLite. Use the Rust desktop dashboard or CLI to see which models, projects and skills account for your usage.

[Run locally](#run) · [Dashboard](#dashboard) · [Profile](#profile) · [Subscription allowances](#subscription-allowances) · [Telegram setup](#telegram-setup) · [Supported harnesses](#agent-harnesses-and-attribution)

![Widetok Overview showing hourly token usage, estimated costs and a Mac and Windows PC side by side](docs/dashboard/overview.webp)

*The dashboard screenshots use sample data, including fictional devices, projects, subscription readings and a profile.*

<details>
<summary>All 11 tabs in Widetok and Noir</summary>

Select a screenshot to view it at full size.

| Tab | Widetok | Noir |
| --- | --- | --- |
| Overview | [![Overview in Widetok](docs/dashboard/overview.webp)](docs/dashboard/overview.webp) | [![Overview in Noir](docs/dashboard/noir-overview.webp)](docs/dashboard/noir-overview.webp) |
| Profile | [![Profile in Widetok](docs/dashboard/profile.webp)](docs/dashboard/profile.webp) | [![Profile in Noir](docs/dashboard/noir-profile.webp)](docs/dashboard/noir-profile.webp) |
| Agent harnesses | [![Agent harnesses in Widetok](docs/dashboard/agents.webp)](docs/dashboard/agents.webp) | [![Agent harnesses in Noir](docs/dashboard/noir-agents.webp)](docs/dashboard/noir-agents.webp) |
| Models | [![Models in Widetok](docs/dashboard/models.webp)](docs/dashboard/models.webp) | [![Models in Noir](docs/dashboard/noir-models.webp)](docs/dashboard/noir-models.webp) |
| Projects | [![Projects in Widetok](docs/dashboard/projects.webp)](docs/dashboard/projects.webp) | [![Projects in Noir](docs/dashboard/noir-projects.webp)](docs/dashboard/noir-projects.webp) |
| Devices | [![Devices in Widetok](docs/dashboard/devices.webp)](docs/dashboard/devices.webp) | [![Devices in Noir](docs/dashboard/noir-devices.webp)](docs/dashboard/noir-devices.webp) |
| Tools | [![Tools in Widetok](docs/dashboard/tools.webp)](docs/dashboard/tools.webp) | [![Tools in Noir](docs/dashboard/noir-tools.webp)](docs/dashboard/noir-tools.webp) |
| Skills | [![Skills in Widetok](docs/dashboard/skills.webp)](docs/dashboard/skills.webp) | [![Skills in Noir](docs/dashboard/noir-skills.webp)](docs/dashboard/noir-skills.webp) |
| Sessions | [![Sessions in Widetok](docs/dashboard/sessions.webp)](docs/dashboard/sessions.webp) | [![Sessions in Noir](docs/dashboard/noir-sessions.webp)](docs/dashboard/noir-sessions.webp) |
| Allowances | [![Allowances in Widetok](docs/dashboard/allowances.webp)](docs/dashboard/allowances.webp) | [![Allowances in Noir](docs/dashboard/noir-allowances.webp)](docs/dashboard/noir-allowances.webp) |
| Sync | [![Sync in Widetok](docs/dashboard/sync.webp)](docs/dashboard/sync.webp) | [![Sync in Noir](docs/dashboard/noir-sync.webp)](docs/dashboard/noir-sync.webp) |

</details>

## Run

Use Rust stable (1.99 or newer). On macOS, run the commands below in Terminal from the repository root.

```sh
cargo run -p wt-cli -- scan            # ingest harness logs into the local store (incremental)
cargo run -p wt-cli -- overview        # totals, harnesses, models, projects, tools, sessions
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

Choose **Today**, **This week**, **This month** or **This year** to filter every usage tab. The left arrow goes back one period, the right arrow moves forward and clicking the selected period returns to the current one. Older periods show their date, week, month or year. Weeks start on Monday. Dates use your computer's local time. The CLI still accepts trailing windows through `--days`.

> **Why do the totals match?** On the first day of each month, **Today** and **This month** cover the same hours. On January 1, **This year** also starts at midnight that day, so all three show the same token count, even with **All devices** selected. To see the previous year's total, select **This year** and click **‹** once.

- **Overview** – compare usage with the preceding calendar period. The chart groups a day by hour, weeks and months by day, and a year by week. The cost tile flags calls with missing prices. **Cache hit rate** is the percentage of input tokens read from cache. The badge shows the change in percentage points from the preceding period. Hover for the exact counts.
- **Agent harnesses / Models / Projects / Tools / Sessions** – see ranked breakdowns and recent sessions for the selected period. Filter by device and harness.
- **Devices** – every known computer, including ones with no recorded activity in the period, with its name and operating system. Device and harness filters on other tabs do not narrow this comparison.
- **Themes** – Widetok (blue on navy) and Noir (black / white / gray with low-contrast blue, red and green accents). The choice is remembered in `<data dir>/theme`.
- **Live data** – a worker scans changed logs at startup and every 60 seconds while the desktop is open. The title bar shows the last successful scan. Use **Scan now** for an immediate refresh. Set `WIDETOK_NO_AUTOSCAN=1` to disable automatic scans. Each scan checks file size and modification time, including SQLite WAL files. For growing Codex, Claude Code, OMP and Pi logs, Widetok verifies the previously scanned bytes and parses the new lines. It reads the full log again after a rewrite or an incomplete turn. Duplicate usage IDs are ignored.
- **Sessions** – Overview shows the latest six sessions. Open Sessions for pages of 14, search by project, model, harness, device or session ID, and select a row to see token counts, calls, and costs by model. The search matches any turn and keeps the entire session within the selected date range. The CLI report retains the latest 14 rows and includes the total session count.

### Skills

Rank skills by calls, turn tokens or known cost. Each skill receives the tokens and known costs of a turn once, regardless of repeated calls in that turn. Several skills on one turn can share those tokens. Hover over a row for the exact count, last use and unpriced turns.

![Widetok Skills ranked by calls, with columns for turns, tokens, tokens per turn and cost](docs/dashboard/skills.webp)

## Profile

Open **Profile** for the selected period’s tokens, the highest daily total, streaks and the longest session span. The span measures the time between the first and last recorded calls in a session. A streak counts consecutive local days with calls and stays current through the day after the last call. Choose **All devices** or a single computer. Select **Lifetime** to see totals for all history in the local database, including imported usage. The lifetime chart covers the last 365 days.

![Widetok Profile with a year of activity, harness and model logos, and ranked tools and skills](docs/dashboard/profile.webp)

The **Heatmap** shows a year of activity ending on the last day of the selected period. Hover over a square for tokens and calls. The other charts use the selected period. Choose **Hourly** for a day, **Daily** for a week or month, **Weekly** for longer periods or **Cumulative** for a running total. Harnesses and models rank by tokens. Tools and skills rank by calls. Widetok reads skill names from structured tool calls and explicit reads of a skill’s `SKILL.md`. Completed ZCode and OpenCode calls use the matching message metadata. Failed calls with a recorded failure status are excluded for those agents. Calls with no recoverable name are counted separately. A scan can repair earlier attribution from available logs without adding another usage record.

Use **Edit profile** to set your nickname, username, bio, HTTPS link and photo. In **Showcase**, choose **Add project** to create a card. Each of the three cards can have its own picture, name, bio and GitHub repository. Enter a GitHub URL or `owner/repo`, or leave the field blank to hide the link. Choose **Edit** on a card to change or remove it. Photos and project pictures accept PNG, JPEG and WebP up to 5 MB. These settings live in `<data dir>/profile.json`. Paired computers exchange the profile, avatar and Showcase through the same encrypted vault as usage. Install the updated app on each computer. Each field syncs independently, with the latest edit winning when both computers change the same field. Showcase cards sync as a single list. Removing a photo or project also syncs. Leaving a vault preserves the local profile.

**Preview & share** lets you choose a chart, copy the card directly or save a PNG at twice the preview resolution. Turn off **Identity** to hide your avatar, nickname, username and bio. You can also hide the bio, records or activity separately. Project names, links, device names, costs, subscription details and usage rankings stay outside the export.

![Profile share preview with sample data, a heatmap and Copy image and Save PNG controls](docs/dashboard/profile-share.webp)

## Subscription allowances

**Allowances** reads the most recent Codex rate-limit event from local rollouts. For ChatGPT Plus, the provider can report a five-hour window and a weekly window. The app shows the remaining percentage, the reported reset time in local time, and when the reading was recorded. After a reset passes, the app waits for a fresh reading. The next Codex activity and scan can supply it.

ChatGPT and Codex can share allowance. The provider percentages cannot be converted into a fixed number of tokens from local logs. Use **Settings → Usage** in ChatGPT for the account view. Widetok reads local logs without requesting an account password or API key.

**Subscription prices** show the monthly USD list price for an identifiable plan and the cost of 12 months rounded up to the next whole dollar. For example, [ChatGPT Plus](https://help.openai.com/en/articles/6950777-what-is-chatgpt-plus) costs $20 per month or $240 for 12 months. The app shows a dash when the reported plan has multiple prices or the price is unknown.

## Sync

Widetok keeps local usage in SQLite. Sync exchanges encrypted usage, profile and Showcase updates. Local sync works on your own network. Telegram lets each computer catch up independently.

### Local sync

1. Connect both computers to the same Wi-Fi or Ethernet network. Open **Sync** in Widetok on both computers. Allow local network access if prompted.
2. On the computer you keep online, choose **Start local sync**. For an existing host, choose **Pair a computer**.
3. On the other computer, enter the eight digits and press **Enter** or click **Pair**. The code works once and expires after five minutes. Choose **Pair a computer** again for a fresh code.

Keep Widetok open on the host. The other computer checks for changes every 15 seconds while connected. Check **Devices** after the first transfer.

If discovery fails, check that both computers can communicate on the local network. Guest Wi-Fi often isolates devices. Allow Widetok through your firewall on private networks. For older clients, networks that block discovery or a Tailscale connection, choose **Use long code** on the host and paste it into the same field. This code contains the vault key and stays valid, so keep it private.

### Telegram setup

Create **one bot and one private channel** for all your computers. If one computer is already connected, go straight to [pairing](#4-pair-another-computer).

#### 1. Create your bot

On your first computer, open **Sync → Use Telegram instead**. Click **Open @BotFather** or open [@BotFather](https://t.me/BotFather) in Telegram. Send `/newbot`. If you already have a bot, send `/mybots`, select it and open **API Token**.

<img src="docs/telegram/newbot.png" width="300" alt="BotFather commands to create a bot or manage an existing one">

For a new bot, enter a display name, then a unique username ending in `bot`. If Telegram says the username is taken, try another. You'll use this username to add the bot to your channel.

<img src="docs/telegram/bot-username.png" width="580" alt="BotFather asks for a username ending in bot">

Copy the full token from BotFather's reply, including the colon, and paste it into **Bot token** in Widetok. Keep it private. Anyone with the token can control the bot.

![Widetok's Open @BotFather button and empty token field](docs/telegram/token.png)

#### 2. Create a private channel and add the bot

1. In Telegram, choose **New Channel**, give it a name and select **Private**. Leave it free of pinned messages.
2. Open the channel name and choose **Edit** or **Manage Channel**. Check that **Channel Type** says **Private**.

   <img src="docs/telegram/edit.png" width="90" alt="Edit button in the top right of Telegram">

   If you see **Group Type**, you created a group. Go back to **New Channel**. Widetok requires a channel even when the group is private.

   <img src="docs/telegram/group-type.png" width="600" alt="Group Type set to Private identifies a group that Widetok cannot use">

3. Open **Administrators → Add Admin** and search for your bot by its @username. Select the bot, enable **Post Messages** and **Edit Messages**, then save. These permissions let Widetok publish and pin its file index.

   If the screen asks what group members can do, you're in the group permissions menu. Return to your channel and open the bot's entry under **Administrators**.

   <img src="docs/telegram/group-permissions.png" width="600" alt="Group member permissions with Send Messages and Pin Messages toggles">

#### 3. Connect the first computer

Post a short message such as `Widetok setup` in the channel. Right-click the post on desktop or press and hold it on mobile, then choose **Copy Message Link**.

Paste the entire link into **Channel message link or ID** in Widetok. The app extracts the ID for you. For example, `https://t.me/c/1234567890/2` gives `-1001234567890`. You can paste the negative ID directly if you already have it. If your link starts with `t.me/+`, copy the link from the post itself.

![Widetok's channel link field with an example ID and the Connect Telegram button](docs/telegram/connect.png)

Click **Connect Telegram**. Widetok checks the bot's permissions, then posts and pins the index. Keep that index pinned.

#### 4. Pair another computer

On the connected computer, choose **Sync → Show pairing code → Copy**. The code contains the bot token and vault key. Share it only with your own devices.

On the other computer, open **Sync → Use Telegram instead**, paste the code into the top field and choose **Join with code**.

![Empty pairing code field and Join with code button in Widetok](docs/telegram/pair.png)

#### 5. Check the transfer

Keep both apps open for the first transfer. **Sync** shows the estimated upload time and any Telegram retry countdown. Widetok resumes automatically after the wait and checks for changes every 15 seconds while idle. Compare the vault IDs in **Sync** and look for both computers in **Devices**.

| If you see… | What to check |
| --- | --- |
| Channel missing | Confirm the bot appears under **Administrators** and copy a fresh post link from that channel. |
| A pinned message | If Widetok already created the index, use the original computer's pairing code. For a new setup, choose a fresh channel with no pins. |
| Missing usage | Run **Scan now** on the source computer, then **Sync now** on the other one. Check the period and device filters. |

Widetok keeps local upload receipts and restores missing index entries after concurrent edits.

See [Telegram's bot tutorial](https://core.telegram.org/bots/tutorial), [channel message links](https://core.telegram.org/api/links#message-links) and [administrator permissions](https://core.telegram.org/bots/api#chatmemberadministrator).

### CLI

Use `widetok sync host` or `widetok sync telegram --token TOKEN --chat CHANNEL` to create a vault. Join using `widetok sync join --code CODE`. Use `widetok sync status` to list devices and `widetok sync run` to exchange updates. Leaving removes imported usage from the device and keeps local usage, the profile and encrypted frames.

## Snapshots

Snapshots use the stored report. On macOS, run `cargo run -p wt-app -- --size 900x680 --snap target/ui-widetok.png`.

```powershell
cargo run -p wt-app -- --snap target/ui-widetok.png
cargo run -p wt-app -- --scene noir --snap target/ui-noir.png
```

Scenes include `yesterday`, `week`, `month`, `noir`, `noir-overview`, `cost`, `agents`, `models`, `projects`, `devices`, `tools`, `skills`, `sessions`, `profile`, `profile-share`, `allowances`, `year`, `sync`, `sync-on`, and `sync-telegram`.

## Agent harnesses and attribution

Parsers live in `crates/wt-parsers`:

| Agent harness | Source | Notes |
|---|---|---|
| ZCode | `~/.zcode/cli/db/db.sqlite` | `model_usage` + `tool_usage`; cached prompt tokens subtracted from input; cost priced from the price table |
| OpenCode | `~/.local/share/opencode/opencode*.db` | 2.x `session_message` payloads; falls back to the 1.x `message` table |
| OMP, Pi | `~/.omp/agent/sessions`, `~/.pi/agent/sessions` | JSONL; shared parser; copied fork history dedupes by entry id + timestamp |
| Codex | `~/.codex/sessions`, `archived_sessions` | prefers `token_usage_record`, falls back to `token_count` deltas; plain and `.zst` rollouts |
| Claude Code | `~/.claude/projects` | assistant usage entries with cache creation/read tokens |

Only names are stored for attribution: tool call kind (`tool`, `mcp`, `skill`, `shell`, `subagent`), name, and MCP server. Prompts, code and command arguments never reach the store. Tool rows carry the full cost of each turn that used the tool, so those rows overlap.

Costs are integer micro-USD. Harnesses that report their own cost keep it (`cost_source = reported`); otherwise the price for the canonical model name is applied (`priced`, or `unpriced` when unknown; free models are zero). Bundled prices cover the common models and `pricing update` caches LiteLLM's full table.

## Layout

- `crates/wt-core` – record model, ids, tool classification, project keys, pricing.
- `crates/wt-parsers` – one module per harness, each with fixtures.
- `crates/wt-store` – SQLite schema (WAL), incremental scan checkpoints, repricing, aggregated reports.
- `crates/wt-cli` – `widetok` binary.
- `crates/wt-app` – `widetok-app` Rune dashboard. `worker.rs` handles background jobs, `sessions.rs` handles search and pagination, `profile.rs` handles local profiles and PNG previews, `allowance_ui.rs` shows subscriptions, `sync_ui.rs` handles pairing, and `theme.rs` holds the palettes.

Check: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

## Status

Local ingest, reports, pricing, encrypted sync, the CLI, and the desktop dashboard are available on Windows and macOS.

The desktop app runs scans and sync while open. Local usage history remains available offline.
