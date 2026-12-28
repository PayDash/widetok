//! `widetok` CLI: scan local agent logs, query the local store, manage pricing.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use wt_core::Pricing;
use wt_store::report::{Report, Row};
use wt_store::{Store, default_db_path, pricing_cache_path};

const LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

#[derive(Parser)]
#[command(name = "widetok", version, about = "Local AI token usage tracker")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan agent logs into the local database (incremental)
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
    },
    /// Tokens and cost per day
    Daily {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// Spend by agent
    Agents {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// Spend by model
    Models {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// Spend by project
    Projects {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// Spend attributed to tools, MCP servers, skills and shell commands
    Tools {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// Recent sessions
    Sessions {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// Export the report as JSON
    Export {
        #[arg(long, default_value_t = 30)]
        days: u32,
        #[arg(long)]
        out: Option<PathBuf>,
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
        }
        Cmd::Overview { days, json } => {
            let report = open(&db)?.report(days).msg()?;
            if json {
                print_json(&report)?;
            } else {
                print_overview(&report);
            }
        }
        Cmd::Daily { days, json } => {
            let report = open(&db)?.report(days).msg()?;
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
        Cmd::Agents { days, json } => {
            print_rows(open(&db)?.report(days).msg()?.agents, json, "agent")?;
        }
        Cmd::Models { days, json } => {
            print_rows(open(&db)?.report(days).msg()?.models, json, "model")?;
        }
        Cmd::Projects { days, json } => {
            print_rows(open(&db)?.report(days).msg()?.projects, json, "project")?;
        }
        Cmd::Tools { days, json } => {
            let report = open(&db)?.report(days).msg()?;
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
        Cmd::Sessions { days, json } => {
            let report = open(&db)?.report(days).msg()?;
            if json {
                print_json(&report.sessions)?;
            } else {
                let rows: Vec<Vec<String>> = report
                    .sessions
                    .iter()
                    .map(|s| {
                        vec![
                            s.agent.clone(),
                            truncate(&s.project, 22),
                            truncate(&s.model, 28),
                            fmt_tokens(s.tokens),
                            fmt_usd(s.cost_micros),
                            s.calls.to_string(),
                        ]
                    })
                    .collect();
                print_table(
                    &["agent", "project", "model", "tokens", "cost", "calls"],
                    rows,
                    &[3, 4, 5],
                );
            }
        }
        Cmd::Export { days, out } => {
            let report = open(&db)?.report(days).msg()?;
            let text = serde_json::to_string_pretty(&report)?;
            match out {
                Some(p) => {
                    std::fs::write(&p, text).with_context(|| format!("write {}", p.display()))?;
                    println!("wrote {}", p.display());
                }
                None => println!("{text}"),
            }
        }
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

fn open(db: &std::path::Path) -> Result<Store> {
    Store::open(db).msg()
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
    println!("Widetok  {} .. {}  ({} days)", r.from_day, r.to_day, r.days);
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
                    truncate(&s.project, 22),
                    truncate(&s.model, 28),
                    fmt_tokens(s.tokens),
                    fmt_usd(s.cost_micros),
                ]
            })
            .collect();
        print_table(
            &["agent", "project", "model", "tokens", "cost"],
            rows,
            &[3, 4],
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
