//! `widetok` CLI: scan local agent logs, query the local store, manage pricing
//! and encrypted multi-device sync.

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use std::path::{Path, PathBuf};
use wt_core::Pricing;
use wt_store::report::{Query, Report, Row};
use wt_store::sync::{self, SyncConfig, SyncOutcome};
use wt_store::{Store, default_db_path, pricing_cache_path};

const LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

#[derive(Parser)]
#[command(name = "widetok", version, about = "Local AI token usage tracker")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Args, Clone, Default)]
struct Filters {
    /// Only usage from this agent (e.g. codex, opencode, omp)
    #[arg(long)]
    agent: Option<String>,
    /// Only usage from this device (name or id; `widetok sync status` lists them)
    #[arg(long)]
    device: Option<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan agent logs into the local database (incremental), then sync if connected
    Scan {
        #[arg(long)]
        full: bool,
    },
    /// Overview totals and breakdowns for the trailing period
    Overview {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Tokens and cost per day
    Daily {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Spend by agent
    Agents {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Spend by model
    Models {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Spend by project
    Projects {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Spend by device (this computer and synced devices)
    Devices {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Spend attributed to tools, MCP servers, skills and shell commands
    Tools {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Recent sessions
    Sessions {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        filters: Filters,
    },
    /// Export the report as JSON
    Export {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        out: Option<PathBuf>,
        #[command(flatten)]
        filters: Filters,
    },
    /// Encrypted multi-device sync over LAN, Tailscale, Telegram or a shared folder
    Sync {
        #[command(subcommand)]
        cmd: SyncCmd,
    },
    /// Pricing cache management
    Pricing {
        #[command(subcommand)]
        cmd: PricingCmd,
    },
    /// Where data lives
    Paths,
}

#[derive(Subcommand)]
enum SyncCmd {
    /// Create a vault in a shared cloud folder and print its pairing code
    Init {
        #[arg(long)]
        folder: PathBuf,
    },
    /// Host a direct-sync vault on this computer (LAN / Tailscale) and print its pairing code
    Host,
    /// Create a Telegram-sync vault using a bot token and private channel
    Telegram {
        #[arg(long)]
        token: String,
        #[arg(long)]
        chat: String,
    },
    /// Join a vault: direct or Telegram sync with just --code, or cloud folder with --folder and --code
    Join {
        #[arg(long)]
        folder: Option<PathBuf>,
        #[arg(long)]
        code: String,
    },
    /// Exchange encrypted usage shards with the vault now
    Run,
    /// Show the vault and known devices
    Status,
    /// Disconnect and remove imported usage from this device
    Leave,
}

#[derive(Subcommand)]
enum PricingCmd {
    /// Refresh prices from LiteLLM
    Update,
    /// Show the bundled/cached price table
    Show,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let db = default_db_path();
    let pricing = load_pricing();
    match cli.cmd.unwrap_or(Cmd::Overview {
        days: 30,
        json: false,
        filters: Filters::default(),
    }) {
        Cmd::Scan { full } => {
            let mut store = Store::open(&db).msg()?;
            let stats = store.scan(&pricing, full);
            println!(
                "scanned {} files ({} parsed, {} skipped) -> {} records, {} new, {} errors",
                stats.files_seen,
                stats.files_parsed,
                stats.files_skipped,
                stats.records,
                stats.inserted,
                stats.errors.len()
            );
            for e in stats.errors.iter().take(10) {
                eprintln!("  error: {e}");
            }
            println!("db: {}", db.display());
            match sync::load_config() {
                Some(cfg) => match sync::sync_store(&mut store, &cfg) {
                    Ok(out) => print_sync(&cfg, &out, None),
                    Err(e) => eprintln!("sync error: {e}"),
                },
                None => println!("sync: not connected"),
            }
        }
        Cmd::Overview {
            days,
            json,
            filters,
        } => {
            let report = filtered_report(&db, days, &filters)?;
            if json {
                print_json(&report)?;
            } else {
                print_overview(&report);
            }
        }
        Cmd::Daily {
            days,
            json,
            filters,
        } => {
            let report = filtered_report(&db, days, &filters)?;
            if json {
                print_json(&report.daily)?;
            } else {
                let rows: Vec<Vec<String>> = report
                    .daily
                    .iter()
                    .filter(|d| d.calls > 0)
                    .map(|d| {
                        vec![
                            d.day.clone(),
                            fmt_tokens(d.tokens),
                            fmt_usd(d.cost_micros),
                            d.calls.to_string(),
                        ]
                    })
                    .collect();
                print_table(&["day", "tokens", "cost", "calls"], rows, &[1, 2, 3]);
            }
        }
        Cmd::Agents {
            days,
            json,
            filters,
        } => {
            print_rows(filtered_report(&db, days, &filters)?.agents, json, "agent")?;
        }
        Cmd::Models {
            days,
            json,
            filters,
        } => {
            print_rows(filtered_report(&db, days, &filters)?.models, json, "model")?;
        }
        Cmd::Projects {
            days,
            json,
            filters,
        } => {
            print_rows(
                filtered_report(&db, days, &filters)?.projects,
                json,
                "project",
            )?;
        }
        Cmd::Devices {
            days,
            json,
            filters,
        } => {
            let report = filtered_report(&db, days, &filters)?;
            if json {
                print_json(&report.devices)?;
            } else {
                let rows: Vec<Vec<String>> = report
                    .devices
                    .iter()
                    .map(|d| {
                        vec![
                            if d.is_local {
                                format!("{} (this device)", d.name)
                            } else {
                                d.name.clone()
                            },
                            d.platform.clone(),
                            fmt_tokens(d.tokens),
                            format!("{:.1}%", d.share * 100.0),
                            fmt_usd(d.cost_micros),
                            d.calls.to_string(),
                        ]
                    })
                    .collect();
                print_table(
                    &["device", "platform", "tokens", "share", "cost", "calls"],
                    rows,
                    &[2, 3, 4, 5],
                );
            }
        }
        Cmd::Tools {
            days,
            json,
            filters,
        } => {
            let report = filtered_report(&db, days, &filters)?;
            if json {
                print_json(&report.tools)?;
            } else {
                let rows: Vec<Vec<String>> = report
                    .tools
                    .iter()
                    .map(|t| {
                        let name = match &t.server {
                            Some(s) => format!("{s} / {}", t.name),
                            None => t.name.clone(),
                        };
                        vec![
                            t.kind.clone(),
                            name,
                            t.calls.to_string(),
                            t.turns.to_string(),
                            fmt_usd(t.cost_micros),
                        ]
                    })
                    .collect();
                print_table(
                    &["kind", "name", "calls", "turns", "turn cost"],
                    rows,
                    &[2, 3, 4],
                );
                println!("\nturn cost = full cost of every turn that used the tool (rows overlap)");
            }
        }
        Cmd::Sessions {
            days,
            json,
            filters,
        } => {
            let report = filtered_report(&db, days, &filters)?;
            if json {
                print_json(&report.sessions)?;
            } else {
                let rows: Vec<Vec<String>> = report
                    .sessions
                    .iter()
                    .map(|s| {
                        vec![
                            s.agent.clone(),
                            truncate(&s.device, 14),
                            truncate(&s.project, 22),
                            truncate(&s.model, 28),
                            fmt_tokens(s.tokens),
                            fmt_usd(s.cost_micros),
                            s.calls.to_string(),
                        ]
                    })
                    .collect();
                print_table(
                    &[
                        "agent", "device", "project", "model", "tokens", "cost", "calls",
                    ],
                    rows,
                    &[4, 5, 6],
                );
            }
        }
        Cmd::Export { days, out, filters } => {
            let report = filtered_report(&db, days, &filters)?;
            let text = serde_json::to_string_pretty(&report)?;
            match out {
                Some(p) => {
                    std::fs::write(&p, text).with_context(|| format!("write {}", p.display()))?;
                    println!("wrote {}", p.display());
                }
                None => println!("{text}"),
            }
        }
        Cmd::Sync { cmd } => match cmd {
            SyncCmd::Init { folder } => {
                let (cfg, code) = sync::create_vault(&folder).map_err(anyhow::Error::msg)?;
                sync::save_config(&cfg).map_err(anyhow::Error::msg)?;
                let mut store = Store::open(&db).msg()?;
                store.reset_sync().msg()?;
                let out =
                    sync::sync_store(&mut store, &cfg).map_err(|e| anyhow::anyhow!("sync: {e}"))?;
                print_sync(&cfg, &out, Some(&code));
            }
            SyncCmd::Host => {
                let (cfg, code) = sync::create_direct_vault().map_err(anyhow::Error::msg)?;
                sync::save_config(&cfg).map_err(anyhow::Error::msg)?;
                let mut store = Store::open(&db).msg()?;
                store.reset_sync().msg()?;
                let out =
                    sync::sync_store(&mut store, &cfg).map_err(|e| anyhow::anyhow!("sync: {e}"))?;
                print_sync(&cfg, &out, Some(&code));
                println!(
                    "note: keep the Widetok desktop app open on this computer to serve the vault"
                );
            }
            SyncCmd::Telegram { token, chat } => {
                let (cfg, code) =
                    sync::create_telegram_vault(&token, &chat).map_err(anyhow::Error::msg)?;
                sync::save_config(&cfg).map_err(anyhow::Error::msg)?;
                let mut store = Store::open(&db).msg()?;
                store.reset_sync().msg()?;
                let out =
                    sync::sync_store(&mut store, &cfg).map_err(|e| anyhow::anyhow!("sync: {e}"))?;
                print_sync(&cfg, &out, Some(&code));
            }
            SyncCmd::Join { folder, code } => {
                let cfg = match folder {
                    Some(folder) => sync::join_vault(&folder, &code).map_err(anyhow::Error::msg)?,
                    None => sync::join_from_code(&code).map_err(anyhow::Error::msg)?,
                };
                sync::save_config(&cfg).map_err(anyhow::Error::msg)?;
                let mut store = Store::open(&db).msg()?;
                store.reset_sync().msg()?;
                let out =
                    sync::sync_store(&mut store, &cfg).map_err(|e| anyhow::anyhow!("sync: {e}"))?;
                print_sync(&cfg, &out, None);
            }
            SyncCmd::Run => {
                let cfg = require_sync_config()?;
                let mut store = Store::open(&db).msg()?;
                let out =
                    sync::sync_store(&mut store, &cfg).map_err(|e| anyhow::anyhow!("sync: {e}"))?;
                print_sync(&cfg, &out, None);
            }
            SyncCmd::Status => {
                let Some(cfg) = sync::load_config() else {
                    println!("sync: not connected");
                    return Ok(());
                };
                let mode = match cfg.role {
                    sync::SyncRole::Folder => "cloud folder".to_string(),
                    sync::SyncRole::Host => format!("direct host ({})", cfg.hub_urls.join(", ")),
                    sync::SyncRole::Client => {
                        format!("direct client ({})", cfg.hub_urls.join(", "))
                    }
                    sync::SyncRole::Telegram => format!("telegram ({})", cfg.telegram_chat),
                };
                println!("mode:    {mode}");
                println!("vault:  {}", cfg.folder.display());
                println!("vault id: {}", cfg.vault_id);
                if let Ok(store) = Store::open(&db) {
                    let devices = sync::known_devices(&store);
                    let rows: Vec<Vec<String>> = devices
                        .iter()
                        .map(|d| {
                            vec![
                                d.name.clone(),
                                d.platform.clone(),
                                if d.is_local {
                                    "yes".to_string()
                                } else {
                                    String::new()
                                },
                                fmt_when(d.last_seen_ms),
                            ]
                        })
                        .collect();
                    println!("\nDevices");
                    print_table(
                        &["device", "platform", "this device", "last seen"],
                        rows,
                        &[],
                    );
                }
            }
            SyncCmd::Leave => {
                sync::clear_config().map_err(anyhow::Error::msg)?;
                let mut store = Store::open(&db).msg()?;
                store.reset_sync().msg()?;
                println!(
                    "disconnected. Encrypted shards in the shared folder were left untouched."
                );
            }
        },
        Cmd::Pricing { cmd } => match cmd {
            PricingCmd::Update => {
                let raw = ureq::get(LITELLM_URL)
                    .call()
                    .map_err(|e| anyhow::anyhow!("fetch pricing: {e}"))?
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| anyhow::anyhow!("read pricing: {e}"))?;
                let mut p = Pricing::from_litellm_json(&raw)?;
                let bundled = Pricing::bundled();
                for (k, v) in bundled.models {
                    p.models.entry(k).or_insert(v);
                }
                let path = pricing_cache_path();
                p.save_cache(&path)?;
                let mut store = Store::open(&db).msg()?;
                let repriced = store.reprice(&p).msg()?;
                println!(
                    "{} models -> {}; repriced {repriced} rows",
                    p.models.len(),
                    path.display()
                );
            }
            PricingCmd::Show => {
                let mut names: Vec<_> = pricing.models.iter().collect();
                names.sort_by(|a, b| a.0.cmp(b.0));
                let rows: Vec<Vec<String>> = names
                    .into_iter()
                    .map(|(n, p)| {
                        vec![
                            n.clone(),
                            format!("{:.2}", p.input),
                            format!("{:.2}", p.output),
                            format!("{:.2}", p.cache_read),
                            format!("{:.2}", p.cache_write),
                        ]
                    })
                    .collect();
                print_table(
                    &["model", "in $/M", "out $/M", "cache r $/M", "cache w $/M"],
                    rows,
                    &[1, 2, 3, 4],
                );
            }
        },
        Cmd::Paths => {
            println!("db:      {}", db.display());
            println!("pricing: {}", pricing_cache_path().display());
            println!("data:    {}", wt_store::data_dir().display());
        }
    }
    Ok(())
}

fn filtered_report(db: &Path, days: u32, f: &Filters) -> Result<Report> {
    let store = Store::open(db).msg()?;
    let device = match f.device.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(needle) => Some(
            store
                .resolve_device(needle)
                .ok_or_else(|| anyhow::anyhow!("unknown device: {needle}"))?,
        ),
        None => None,
    };
    let agent = f
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let query = Query {
        days,
        device,
        agent,
    };
    store.report_query(&query).msg()
}

fn require_sync_config() -> Result<SyncConfig> {
    sync::load_config().ok_or_else(|| {
        anyhow::anyhow!(
            "this device is not connected to a vault; run `widetok sync init --folder <dir>` or `widetok sync join --folder <dir> --code <code>`"
        )
    })
}

fn print_sync(cfg: &SyncConfig, out: &SyncOutcome, code: Option<&str>) {
    println!("vault:   {}", cfg.folder.display());
    println!("vault id: {}", &cfg.vault_id[..cfg.vault_id.len().min(8)]);
    if let Some(c) = code {
        println!("\npairing code (paste this on your other computer in Widetok Sync):\n  {c}\n");
    }
    println!("sync:    {}", out.one_line());
    for e in &out.errors {
        eprintln!("  error: {e}");
    }
}

fn fmt_when(ts_ms: i64) -> String {
    match chrono::DateTime::from_timestamp_millis(ts_ms) {
        Some(dt) => dt
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => "unknown".to_string(),
    }
}

trait Msg<T> {
    fn msg(self) -> Result<T>;
}
impl<T> Msg<T> for Result<T, String> {
    fn msg(self) -> Result<T> {
        self.map_err(anyhow::Error::msg)
    }
}

fn load_pricing() -> Pricing {
    Pricing::load_cache(&pricing_cache_path()).unwrap_or_else(Pricing::bundled)
}

fn print_json<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn print_rows(rows: Vec<Row>, json: bool, label: &str) -> Result<()> {
    if json {
        print_json(&rows)?;
        return Ok(());
    }
    let table: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                r.name.clone(),
                fmt_tokens(r.tokens),
                format!("{:.1}%", r.share * 100.0),
                fmt_usd(r.cost_micros),
                r.calls.to_string(),
            ]
        })
        .collect();
    print_table(
        &[label, "tokens", "share", "cost", "calls"],
        table,
        &[1, 2, 3, 4],
    );
    Ok(())
}

fn print_overview(r: &Report) {
    let t = &r.totals;
    println!(
        "Widetok  {} .. {}  ({} days{})",
        r.from_day,
        r.to_day,
        r.days,
        match (&r.filter.device, &r.filter.agent) {
            (None, None) => String::new(),
            (d, a) => {
                let mut parts = Vec::new();
                if let Some(d) = d {
                    parts.push(format!("device {d}"));
                }
                if let Some(a) = a {
                    parts.push(format!("agent {a}"));
                }
                format!(", {}", parts.join(", "))
            }
        }
    );
    println!(
        "tokens {}   cost {}   calls {}   active days {}{}",
        fmt_tokens(t.tokens),
        fmt_usd(t.cost_micros),
        t.calls,
        t.active_days,
        if t.unpriced_calls > 0 {
            format!("   ({} unpriced calls)", t.unpriced_calls)
        } else {
            String::new()
        }
    );
    println!(
        "input {}  output {}  cache read {}  cache write {}  reasoning {}",
        fmt_tokens(t.input),
        fmt_tokens(t.output),
        fmt_tokens(t.cache_read),
        fmt_tokens(t.cache_write),
        fmt_tokens(t.reasoning)
    );

    println!("\nBy device");
    let device_rows: Vec<Vec<String>> = r
        .devices
        .iter()
        .map(|d| {
            vec![
                if d.is_local {
                    format!("{} (this device)", d.name)
                } else {
                    d.name.clone()
                },
                d.platform.clone(),
                fmt_tokens(d.tokens),
                format!("{:.1}%", d.share * 100.0),
                fmt_usd(d.cost_micros),
                d.calls.to_string(),
            ]
        })
        .collect();
    print_table(
        &["device", "platform", "tokens", "share", "cost", "calls"],
        device_rows,
        &[2, 3, 4, 5],
    );
    println!("\nBy agent");
    print_table(
        &["agent", "tokens", "share", "cost", "calls"],
        rows_for(&r.agents),
        &[1, 2, 3, 4],
    );
    println!("\nTop models");
    print_table(
        &["model", "tokens", "share", "cost", "calls"],
        rows_for(&r.models),
        &[1, 2, 3, 4],
    );
    println!("\nTop projects");
    print_table(
        &["project", "tokens", "share", "cost", "calls"],
        rows_for(&r.projects),
        &[1, 2, 3, 4],
    );
    if !r.tools.is_empty() {
        println!("\nWhat the tokens were spent on (turn cost, overlapping)");
        let rows: Vec<Vec<String>> = r
            .tools
            .iter()
            .map(|t| {
                vec![
                    t.kind.clone(),
                    match &t.server {
                        Some(s) => format!("{s} / {}", t.name),
                        None => t.name.clone(),
                    },
                    t.calls.to_string(),
                    fmt_usd(t.cost_micros),
                ]
            })
            .collect();
        print_table(&["kind", "name", "calls", "turn cost"], rows, &[2, 3]);
    }
    if !r.sessions.is_empty() {
        println!("\nRecent sessions");
        let rows: Vec<Vec<String>> = r
            .sessions
            .iter()
            .map(|s| {
                vec![
                    s.agent.clone(),
                    truncate(&s.device, 14),
                    truncate(&s.project, 22),
                    truncate(&s.model, 28),
                    fmt_tokens(s.tokens),
                    fmt_usd(s.cost_micros),
                ]
            })
            .collect();
        print_table(
            &["agent", "device", "project", "model", "tokens", "cost"],
            rows,
            &[4, 5],
        );
    }
}

fn rows_for(rows: &[Row]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| {
            vec![
                r.name.clone(),
                fmt_tokens(r.tokens),
                format!("{:.1}%", r.share * 100.0),
                fmt_usd(r.cost_micros),
                r.calls.to_string(),
            ]
        })
        .collect()
}

fn print_table(headers: &[&str], rows: Vec<Vec<String>>, right: &[usize]) {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(cell.chars().count());
            }
        }
    }
    let fmt_row = |cols: &[String]| -> String {
        cols.iter()
            .enumerate()
            .map(|(i, c)| {
                let w = widths.get(i).copied().unwrap_or(0);
                let pad = w.saturating_sub(c.chars().count());
                if right.contains(&i) {
                    format!("{}{}", " ".repeat(pad), c)
                } else {
                    format!("{}{}", c, " ".repeat(pad))
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
    };
    let head: Vec<String> = headers.iter().map(|h| h.to_string()).collect();
    println!("{}", fmt_row(&head));
    for row in rows {
        println!("{}", fmt_row(&row));
    }
}

pub fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

pub fn fmt_usd(micros: i64) -> String {
    let usd = micros as f64 / 1e6;
    if usd >= 100.0 {
        format!("${usd:.0}")
    } else if usd >= 1.0 {
        format!("${usd:.2}")
    } else if usd == 0.0 {
        "$0".to_string()
    } else {
        format!("${usd:.3}")
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('~');
        t
    }
}
