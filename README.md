<h1 align="center">
  <img src="docs/widetok.webp" alt="Widetok" width="100%">
</h1>

<h3 align="center">See where your AI tokens go.</h3>

<p align="center">
  Track tokens, estimated costs and cache hits across your Mac and Windows PC.<br>
  Widetok reads your local agent logs and keeps your history in SQLite.
</p>

<p align="center">
  <a href="https://github.com/PayDash/widetok/releases/latest/download/widetok-macos-arm64.dmg"><img src="docs/download-macos.png" width="212" alt="Download Widetok for macOS on Apple silicon"></a>
  <a href="https://github.com/PayDash/widetok/releases/latest/download/widetok-windows-x64.zip"><img src="docs/download-windows.png" width="212" alt="Download Widetok for Windows x64"></a>
</p>

<p align="center">
  <a href="#run">Get started</a> ·
  <a href="#dashboard">Dashboard</a> ·
  <a href="#profile">Profile</a> ·
  <a href="#sync">Sync</a> ·
  <a href="#cli">CLI</a> ·
  <a href="#build-from-source">Build from source</a>
</p>

<p align="center">
  <a href="docs/dashboard/overview.webp"><img src="docs/dashboard/overview.webp" alt="Widetok Overview with hourly tokens, costs, cache hits and a comparison of two computers" width="100%"></a>
  <br>
  <sub>All dashboard screenshots use sample data. Click any screenshot to enlarge it.</sub>
</p>

<p align="center">
  <a href="#agent-harnesses-and-attribution"><img src="docs/harnesses.png" alt="Supported agent harnesses include Codex, Claude Code, OpenCode, Pi, OMP and ZCode" width="100%"></a>
</p>

## Run

1. **Install.** On macOS, open the DMG and drag Widetok into Applications. On Windows, extract the ZIP and run `Widetok.exe`.
2. **Open Widetok.** It scans existing logs automatically. You can use it offline without an account or API key.
3. **Pick a period.** Choose **Today**, **This week**, **This month** or **This year**. Use **Scan now** after a new session, or let Widetok refresh every minute while open.

<details>
<summary>First launch on macOS and other downloads</summary>

The Mac build uses an ad hoc signature. If macOS blocks it, open **System Settings → Privacy & Security** and use **Open Anyway** for Widetok if available. For Intel Macs, [build from source](#build-from-source). Find previous builds in [Releases](https://github.com/PayDash/widetok/releases).

</details>

## Dashboard

| What do you want to know? | Where to look |
| --- | --- |
| How much did I use today? | **Overview** plots tokens by hour, compares the previous period and shows the share of input tokens served from cache. |
| Which model or project used the most? | **Models** and **Projects** rank usage. Narrow the results by device or agent harness. |
| What happened in one session? | **Sessions** searches by project, model, harness, device or session ID. Open a session for its calls, tokens and cost by model. |
| Which skills used the most tokens? | **Skills** ranks calls, turn tokens and cost. Hover for the last use and unpriced turns. |
| How much of my plan is left? | **[Allowances](#subscription-allowances)** shows the latest Codex limits and reset times. |

<table>
  <tr>
    <td width="50%"><a href="docs/dashboard/skills.webp"><img src="docs/dashboard/skills.webp" alt="Skills ranked by calls with per-turn tokens and cost"></a></td>
    <td width="50%"><a href="docs/dashboard/noir-sessions.webp"><img src="docs/dashboard/noir-sessions.webp" alt="Session search and model breakdowns in Noir"></a></td>
  </tr>
  <tr>
    <td align="center"><b>Skills</b> · Widetok</td>
    <td align="center"><b>Sessions</b> · Noir</td>
  </tr>
</table>

<details>
<summary><b>Explore all 11 tabs in both themes</b></summary>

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

### Reading the numbers

The arrows move one calendar period at a time. Click the period label to return to the present. Weeks start on Monday in your local time zone. **Devices** compares every known computer, including those with no activity.

> [!TIP]
> **Why do the totals match?** On the first of the month, **Today** and **This month** cover the same hours. On January 1, **This year** also begins at midnight, so all three totals match even with **All devices** selected. Choose **This year** and click **‹** once for last year.

A skill gets credit for a turn's tokens and known cost once, even if you call it repeatedly. Two skills used in the same turn can both receive credit for those tokens.

## Profile

See a year of activity in the heatmap, your longest streak and your busiest day. Select **Lifetime** for all recorded usage, including imported sessions.

<p align="center">
  <a href="docs/dashboard/profile-share.webp"><img src="docs/dashboard/profile-share.webp" alt="Share preview with a heatmap, identity and visibility controls" width="100%"></a>
</p>

Use **Edit profile** to change your photo, name, username, bio and link. Add up to three projects to **Showcase** with a picture, description and optional GitHub repo.

**Preview & share** lets you choose a chart, hide your identity or individual stats, then copy the card or save a high-resolution PNG. The export excludes project and device names, links, costs, subscriptions and rankings.

<details>
<summary>Profile settings, charts and sharing</summary>

- **Heatmap** ends on the last day of your selected period. Hover over a square for calls and tokens. The other charts show hourly, daily, weekly or cumulative activity. The lifetime chart covers the last 365 days.
- **Streaks** count consecutive local days with calls and stay current through the next day. Session length runs from the first to the last recorded call.
- **Images** accept PNG, JPEG and WebP up to 5 MB. Use an HTTPS profile link and a GitHub URL or `owner/repo` for each project. Leave the repo field empty to hide it.
- **Sync** merges profile fields independently using the latest edit. Showcase cards sync together as one list. Removing a photo or project also syncs. Leaving a vault preserves your local profile.

</details>

## Subscription allowances

[![Codex allowance windows and reset times](docs/dashboard/allowances.webp)](docs/dashboard/allowances.webp)

**Allowances** reads the latest Codex rate-limit event from your local logs. For ChatGPT Plus, you may see a five-hour window and a weekly window. Each shows the percentage remaining, the reset time and when Codex reported it. After a reset, Widetok waits for the next reading.

ChatGPT and Codex can share an allowance. Local logs provide percentages for each window and no fixed token budget. Open **Settings → Usage** in ChatGPT for the account view.

**Subscription prices** show the monthly USD list price and the cost of 12 months rounded up to the next dollar. [ChatGPT Plus](https://help.openai.com/en/articles/6950777-what-is-chatgpt-plus) is $20 per month or $240 for 12 months. A dash means the price is unknown or the plan has multiple prices.

## Sync

Pair your computers to see their combined totals under **All devices**. Widetok encrypts usage, profile and Showcase updates before sending them.

| Same network | Different locations |
| --- | --- |
| **[Local sync](#local-sync)** uses an eight-digit code over Wi-Fi or Ethernet. Keep the host online. | **[Telegram](#telegram-setup)** uses a private channel so each computer can catch up independently. |

[![The Sync tab with local pairing and a Telegram option](docs/dashboard/sync.webp)](docs/dashboard/sync.webp)

### Local sync

1. Connect both computers to the same Wi-Fi or Ethernet network. Open **Sync** in Widetok on both computers. Allow local network access if prompted.
2. On the computer you keep online, choose **Start local sync**. For an existing host, choose **Pair a computer**.
3. On the other computer, enter the eight digits and press **Enter** or click **Pair**. The code works once and expires after five minutes. Choose **Pair a computer** again for a fresh code.

Keep Widetok open on the host. The other computer checks for changes every 15 seconds while connected. Check **Devices** after the first transfer.

If discovery fails, check that both computers can communicate on the local network. Guest Wi-Fi often isolates devices. Allow Widetok through your firewall on private networks. For older clients, networks that block discovery or a Tailscale connection, choose **Use long code** on the host and paste it into the same field. This code contains the vault key and stays valid, so keep it private.

### Telegram setup

Create **one bot and one private channel** for all your computers. If one computer is already connected, open the guide and jump to [pairing](#4-pair-another-computer).

<details>
<summary><b>Open the illustrated Telegram guide</b></summary>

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

</details>

## CLI

Run these examples with `widetok` from a [source build](#build-from-source). For a downloaded release, substitute `./widetok-cli.exe` in the extracted Windows folder or `/Applications/Widetok.app/Contents/MacOS/widetok-cli` on macOS.

```sh
widetok scan
widetok overview --days 7
widetok models --agent codex --days 30
widetok export --out report.json
```

The CLI counts trailing days. The dashboard uses calendar periods. Run `widetok` alone for the default 30-day overview.

<details>
<summary>Reports, pricing and sync commands</summary>

| Command | What it does |
| --- | --- |
| `scan [--full]` | Import local usage and sync if connected. Use `--full` to reread every source. |
| `overview`, `daily`, `agents`, `models`, `projects`, `devices`, `tools`, `sessions` | Report usage. Add `--days N`, `--agent NAME`, `--device NAME` or `--json`. |
| `export --out FILE` | Write a JSON report. |
| `pricing show` / `pricing update` | Inspect prices or refresh from LiteLLM and reprice stored usage. |
| `paths` | Show local storage paths. |
| `sync status` / `sync run` | List devices or exchange updates. |

Create a vault using `widetok sync host` or `widetok sync telegram --token TOKEN --chat CHANNEL`. Join with `widetok sync join --code CODE`. Keep tokens and pairing codes private. Leaving removes imported usage and preserves local usage, your profile and encrypted frames.

</details>

## Agent harnesses and attribution

Widetok stores usage counts and attribution metadata. For tools it keeps the kind, name and MCP server. Prompts, code and command arguments stay in the original logs.

<details>
<summary>Log locations, prices and scan behavior</summary>

| Agent harness | Source | Notes |
|---|---|---|
| ZCode | `~/.zcode/cli/db/db.sqlite` | `model_usage` + `tool_usage`; cached prompt tokens subtracted from input; cost priced from the price table |
| OpenCode | `~/.local/share/opencode/opencode*.db` | 2.x `session_message` payloads; falls back to the 1.x `message` table |
| OMP, Pi | `~/.omp/agent/sessions`, `~/.pi/agent/sessions` | JSONL; shared parser; copied fork history dedupes by entry id + timestamp |
| Codex | `~/.codex/sessions`, `archived_sessions` | prefers `token_usage_record`, falls back to `token_count` deltas; plain and `.zst` rollouts |
| Claude Code | `~/.claude/projects` | assistant usage entries with cache creation/read tokens |

Tool rows carry the full cost of each turn that used the tool, so those rows overlap.

Costs are stored in millionths of a US dollar. Harnesses that report their own cost keep it (`cost_source = reported`); otherwise the price for the canonical model name is applied (`priced`, or `unpriced` when unknown; free models are zero). Bundled prices cover the common models and `pricing update` caches LiteLLM's full table.

Each scan checks file size and modification time, including SQLite WAL files. For growing Codex, Claude Code, OMP and Pi logs, Widetok verifies the previously scanned bytes and parses the new lines. It reads the full log again after a rewrite or an incomplete turn. Duplicate usage IDs are ignored. Set `WIDETOK_NO_AUTOSCAN=1` to disable scheduled scans.

Data lives in `%APPDATA%\Widetok` (Windows), `~/Library/Application Support/Widetok` (macOS), or `$XDG_DATA_HOME/widetok`; override with `WIDETOK_DATA_DIR`. The profile and theme live in `profile.json` and `theme` inside that directory.

</details>

## Build from source

Use stable Rust 1.99 or newer. Build both binaries from the repository root.

```sh
cargo build --locked --release -p wt-app -p wt-cli
```

The binaries are in `target/release`. Open `widetok-app` on macOS or `widetok-app.exe` on Windows. Run `widetok` from that directory for the CLI.

<details>
<summary>Development commands and snapshots</summary>

```sh
cargo run --locked -p wt-cli -- scan
cargo run --locked -p wt-cli -- overview
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

Use an isolated `WIDETOK_DATA_DIR` and synthetic logs for tests. See [AGENTS.md](AGENTS.md) for project conventions.

### Snapshots

Snapshots use the stored report. On macOS, run `cargo run -p wt-app -- --size 900x680 --snap target/ui-widetok.png`.

```powershell
cargo run -p wt-app -- --snap target/ui-widetok.png
cargo run -p wt-app -- --scene noir --snap target/ui-noir.png
```

Scenes include `yesterday`, `week`, `month`, `noir`, `noir-overview`, `cost`, `agents`, `models`, `projects`, `devices`, `tools`, `skills`, `sessions`, `profile`, `profile-share`, `allowances`, `year`, `sync`, `sync-on`, and `sync-telegram`.

### Layout

- `crates/wt-core` – record model, ids, tool classification, project keys, pricing.
- `crates/wt-parsers` – one module per harness, each with fixtures.
- `crates/wt-store` – SQLite schema (WAL), incremental scan checkpoints, repricing, aggregated reports.
- `crates/wt-cli` – `widetok` binary.
- `crates/wt-app` – `widetok-app` Rune dashboard. `worker.rs` handles background jobs, `sessions.rs` handles search and pagination, `profile.rs` handles local profiles and PNG previews, `allowance_ui.rs` shows subscriptions, `sync_ui.rs` handles pairing, and `theme.rs` holds the palettes.

### Notes

I BUILT THIS FOR MYSELF

Widetok was made for my own taste preference, you are free to fork it and do as u wish.
I made this due to the inability to see my combined token usage on different devices.

also rune is sexy as fuh <a href="https://github.com/anomalyco/rune">Rune</a>
</details>

<p align="center">
  <a href="#run">Get started</a> · <a href="https://github.com/PayDash/widetok/releases">Releases</a> · <a href="LICENSE">MIT License</a> · <a href="NOTICE">Notices</a>
</p>
