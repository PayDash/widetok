//! Widetok desktop app: Rune-native dashboard over the local usage store.
//! One worker thread owns SQLite; the UI thread only ever holds a `Report`
//! snapshot, so the frame loop does no I/O.

// Release builds are GUI-subsystem binaries: double-clicking must not spawn a
// Windows Terminal console next to the window. Debug builds keep the console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod theme;

use chrono::{DateTime, Local, NaiveDate};
use rune::{
    Align, AppSpec, Color, Cursor, Cx, El, ScrollSpec, TextStyle, Tx, Waker, col, el, row, text,
};
use rune_kit_core::{BarChart, Kit, PaletteSeed};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use theme::{Pal, ThemeId};
use wt_core::Pricing;
use wt_store::report::{Report, Row, SessionRow, ToolRow};
use wt_store::{Store, default_db_path, pricing_cache_path};

const PERIODS: [u32; 3] = [7, 30, 90];
const SIDEBAR_W: f32 = 216.0;

// ---------------------------------------------------------------------------
// State, worker plumbing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Overview,
    Agents,
    Models,
    Projects,
    Tools,
    Sessions,
}

impl Tab {
    const ALL: [Tab; 6] = [
        Tab::Overview,
        Tab::Agents,
        Tab::Models,
        Tab::Projects,
        Tab::Tools,
        Tab::Sessions,
    ];

    fn key(self) -> &'static str {
        match self {
            Tab::Overview => "overview",
            Tab::Agents => "agents",
            Tab::Models => "models",
            Tab::Projects => "projects",
            Tab::Tools => "tools",
            Tab::Sessions => "sessions",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Agents => "Agents",
            Tab::Models => "Models",
            Tab::Projects => "Projects",
            Tab::Tools => "Tools",
            Tab::Sessions => "Sessions",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Metric {
    Tokens,
    Cost,
}

impl Metric {
    fn key(self) -> &'static str {
        match self {
            Metric::Tokens => "metric-tokens",
            Metric::Cost => "metric-cost",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Metric::Tokens => "Tokens",
            Metric::Cost => "Cost",
        }
    }
}

enum Job {
    Load { days: u32 },
    Scan { days: u32, full: bool },
}

enum Msg {
    Loaded(Box<Report>),
    Scanned(ScanInfo),
    Failed(String),
}

#[derive(Clone, Default, Debug)]
struct ScanInfo {
    files_seen: usize,
    inserted: usize,
    duration_ms: u64,
}

type WakeSlot = Arc<Mutex<Option<Waker>>>;

struct App {
    tab: Tab,
    period: u32,
    metric: Metric,
    theme: ThemeId,
    saved_theme: ThemeId,
    report: Option<Report>,
    scan: Option<ScanInfo>,
    scanning: bool,
    loading: bool,
    error: Option<String>,
    jobs: Sender<Job>,
    inbox: Receiver<Msg>,
    waker_slot: WakeSlot,
}

impl App {
    fn set_period(&mut self, days: u32) {
        if self.period == days {
            return;
        }
        self.period = days;
        self.loading = true;
        if self.jobs.send(Job::Load { days }).is_err() {
            self.loading = false;
            self.error = Some("Background worker is not running.".to_string());
        }
    }

    fn start_scan(&mut self, full: bool) {
        if self.scanning {
            return;
        }
        match self.jobs.send(Job::Scan {
            days: self.period,
            full,
        }) {
            Ok(()) => {
                self.scanning = true;
                self.error = None;
            }
            Err(_) => self.error = Some("Background worker is not running.".to_string()),
        }
    }

    /// Moves worker messages into the UI state. Returns true when anything changed.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.inbox.try_recv() {
                Ok(msg) => {
                    changed = true;
                    match msg {
                        Msg::Loaded(rep) => {
                            if rep.days == self.period {
                                self.report = Some(*rep);
                                self.loading = false;
                                self.error = None;
                            }
                        }
                        Msg::Scanned(info) => {
                            self.scanning = false;
                            self.scan = Some(info);
                        }
                        Msg::Failed(e) => {
                            self.scanning = false;
                            self.loading = false;
                            self.error = Some(e);
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.scanning || self.loading {
                        self.scanning = false;
                        self.loading = false;
                        self.error = Some("Background worker stopped.".to_string());
                        changed = true;
                    }
                    break;
                }
            }
        }
        changed
    }
}

fn theme_file() -> std::path::PathBuf {
    wt_store::data_dir().join("theme")
}

fn read_saved_theme() -> ThemeId {
    std::fs::read_to_string(theme_file())
        .ok()
        .and_then(|s| ThemeId::parse(&s))
        .unwrap_or(ThemeId::Widetok)
}

fn save_theme(theme: ThemeId) {
    let dir = wt_store::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("theme"), theme.as_str());
}

fn initial_report(days: u32) -> Option<Report> {
    let db = default_db_path();
    if !db.is_file() {
        return None;
    }
    Store::open(&db).ok()?.report(days).ok()
}

fn init() -> App {
    let (job_tx, job_rx) = mpsc::channel::<Job>();
    let (msg_tx, msg_rx) = mpsc::channel::<Msg>();
    let waker_slot: WakeSlot = Arc::new(Mutex::new(None));
    {
        let slot = Arc::clone(&waker_slot);
        let _ = std::thread::Builder::new()
            .name("wt-worker".to_string())
            .spawn(move || worker(job_rx, msg_tx, slot));
    }
    let theme = read_saved_theme();
    App {
        tab: Tab::Overview,
        period: 30,
        metric: Metric::Tokens,
        theme,
        saved_theme: theme,
        report: initial_report(30),
        scan: None,
        // setup() flips this on and queues the startup scan; headless scenes stay idle.
        scanning: false,
        loading: false,
        error: None,
        jobs: job_tx,
        inbox: msg_rx,
        waker_slot,
    }
}

fn setup(s: &mut App, waker: Waker) {
    if let Ok(mut guard) = s.waker_slot.lock() {
        *guard = Some(waker);
    }
    // WIDETOK_NO_AUTOSCAN keeps headless snapshots in the resting state.
    if std::env::var_os("WIDETOK_NO_AUTOSCAN").is_none() {
        s.start_scan(false);
    }
}

fn poll(s: &mut App, _t: f64, _tx: &mut Tx) -> bool {
    let mut changed = s.drain();
    if s.theme != s.saved_theme {
        s.saved_theme = s.theme;
        save_theme(s.theme);
        changed = true;
    }
    changed
}

fn deliver(out: &Sender<Msg>, slot: &WakeSlot, msg: Msg) {
    if out.send(msg).is_ok() {
        let waker = slot.lock().ok().and_then(|g| g.clone());
        if let Some(wake) = waker {
            wake();
        }
    }
}

fn ensure_store<'a>(slot: &'a mut Option<Store>, db: &Path) -> Result<&'a mut Store, String> {
    match slot {
        Some(s) => Ok(s),
        None => {
            let s = Store::open(db)?;
            Ok(slot.insert(s))
        }
    }
}

fn worker(jobs: Receiver<Job>, out: Sender<Msg>, slot: WakeSlot) {
    let db = default_db_path();
    let mut store: Option<Store> = None;
    let mut pricing: Option<Pricing> = None;
    while let Ok(job) = jobs.recv() {
        match job {
            Job::Load { days } => {
                let res = ensure_store(&mut store, &db).and_then(|s| s.report(days));
                match res {
                    Ok(report) => deliver(&out, &slot, Msg::Loaded(Box::new(report))),
                    Err(e) => deliver(&out, &slot, Msg::Failed(format!("load report: {e}"))),
                }
            }
            Job::Scan { days, full } => {
                let started = Instant::now();
                let price = pricing.get_or_insert_with(|| {
                    Pricing::load_cache(&pricing_cache_path()).unwrap_or_else(Pricing::bundled)
                });
                let res = ensure_store(&mut store, &db).and_then(|s| {
                    let stats = s.scan(price, full);
                    let report = s.report(days)?;
                    Ok((stats, report))
                });
                match res {
                    Ok((stats, report)) => {
                        let info = ScanInfo {
                            files_seen: stats.files_seen,
                            inserted: stats.inserted,
                            duration_ms: started.elapsed().as_millis() as u64,
                        };
                        deliver(&out, &slot, Msg::Scanned(info));
                        deliver(&out, &slot, Msg::Loaded(Box::new(report)));
                    }
                    Err(e) => deliver(&out, &slot, Msg::Failed(format!("scan: {e}"))),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

fn fmt_tokens(n: u64) -> String {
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

/// Compact token count for chart axes and readouts: 200M instead of 200.00M.
fn fmt_tokens_axis(v: f32) -> String {
    let n = f64::from(v.max(0.0));
    if n < 1.0 {
        "0".to_string()
    } else if n >= 1e9 {
        let x = n / 1e9;
        if (x - x.round()).abs() < 0.05 {
            format!("{x:.0}B")
        } else {
            format!("{x:.1}B")
        }
    } else if n >= 1e6 {
        let x = n / 1e6;
        if (x - x.round()).abs() < 0.05 {
            format!("{x:.0}M")
        } else {
            format!("{x:.1}M")
        }
    } else if n >= 1e3 {
        let x = n / 1e3;
        if (x - x.round()).abs() < 0.05 {
            format!("{x:.0}K")
        } else {
            format!("{x:.1}K")
        }
    } else {
        format!("{n:.0}")
    }
}

fn group_u64(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fmt_int(n: u64) -> String {
    group_u64(n)
}

fn fmt_usd(micros: i64) -> String {
    let neg = micros < 0;
    let usd = micros.abs() as f64 / 1e6;
    let body = if usd >= 1000.0 {
        let cents = (usd * 100.0).round() as u64;
        format!("{}.{:02}", group_u64(cents / 100), cents % 100)
    } else if usd == 0.0 || usd >= 0.01 {
        format!("{usd:.2}")
    } else {
        format!("{usd:.4}")
    };
    format!("{}{body}", if neg { "-$" } else { "$" })
}

fn fmt_clock(ts_ms: i64) -> String {
    match DateTime::from_timestamp_millis(ts_ms) {
        Some(dt) => dt.with_timezone(&Local).format("%H:%M").to_string(),
        None => "--:--".to_string(),
    }
}

fn fmt_when(ts_ms: i64) -> String {
    let Some(utc) = DateTime::from_timestamp_millis(ts_ms) else {
        return "unknown".to_string();
    };
    let dt = utc.with_timezone(&Local);
    let today = Local::now().date_naive();
    let day = dt.date_naive();
    if day == today {
        format!("Today {}", dt.format("%H:%M"))
    } else if Some(day) == today.pred_opt() {
        format!("Yesterday {}", dt.format("%H:%M"))
    } else {
        dt.format("%b %d, %H:%M").to_string()
    }
}

fn day_label(day: &str, period: u32) -> String {
    let Ok(date) = NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return day.to_string();
    };
    if period <= 7 {
        date.format("%a").to_string()
    } else {
        date.format("%b %d").to_string()
    }
}

#[derive(Clone, Copy, Debug)]
enum Delta {
    Pct { pct: f64, ratio: f64 },
    New,
}

fn delta(cur: f64, prev: f64) -> Option<Delta> {
    if prev <= 0.0 {
        return (cur > 0.0).then_some(Delta::New);
    }
    Some(Delta::Pct {
        pct: (cur - prev) / prev * 100.0,
        ratio: cur / prev,
    })
}

/// Chip text and colour for a period-over-period change. `invert` marks metrics
/// where going up is bad (spend).
fn delta_chip(d: Option<Delta>, invert: bool, p: &Pal) -> (String, Color) {
    match d {
        None => ("—".to_string(), p.text_muted),
        Some(Delta::New) => ("new".to_string(), p.info),
        Some(Delta::Pct { pct: v, ratio }) => {
            let label = if v.abs() < 0.05 {
                "0.0%".to_string()
            } else if v.abs() >= 999.5 {
                // Percentages past 10x read better as a multiple of the previous window.
                if ratio < 0.01 {
                    "<0.01x".to_string()
                } else {
                    format!("{ratio:.1}x")
                }
            } else {
                format!("{v:+.1}%")
            };
            let color = if v > 0.05 {
                if invert { p.negative } else { p.info }
            } else if v < -0.05 {
                if invert { p.positive } else { p.text_secondary }
            } else {
                p.text_secondary
            };
            (label, color)
        }
    }
}

fn agent_name(raw: &str) -> String {
    match raw {
        "opencode" => "OpenCode".to_string(),
        "codex" => "Codex".to_string(),
        "omp" => "OMP".to_string(),
        "pi" => "Pi".to_string(),
        "zcode" => "ZCode".to_string(),
        "claude-code" => "Claude Code".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Unknown".to_string(),
            }
        }
    }
}

fn agent_color(agent: &str, p: &Pal) -> Color {
    match agent {
        "opencode" => p.info,
        "codex" => p.positive,
        "omp" => p.violet,
        "claude-code" => p.warning,
        "zcode" => p.accent,
        _ => p.text_secondary,
    }
}

fn kind_color(kind: &str, p: &Pal) -> Color {
    match kind {
        "mcp" => p.info,
        "skill" => p.positive,
        "shell" => p.warning,
        "subagent" => p.violet,
        _ => p.text_secondary,
    }
}

fn tool_display(t: &ToolRow) -> String {
    match &t.server {
        Some(s) => format!("{s} / {}", t.name),
        None => t.name.clone(),
    }
}

// ---------------------------------------------------------------------------
// Type styles and small shapes
// ---------------------------------------------------------------------------

fn st_section() -> TextStyle {
    TextStyle::new(10.5, 600.0).tracking(1.1)
}

fn st_th() -> TextStyle {
    TextStyle::new(10.5, 600.0).tracking(0.9)
}

fn st_card_title() -> TextStyle {
    TextStyle::new(14.5, 600.0).tracking(-0.2)
}

fn st_caption() -> TextStyle {
    TextStyle::new(11.5, 400.0)
}

fn st_big() -> TextStyle {
    TextStyle::new(30.0, 700.0)
        .tracking(-0.9)
        .features("'tnum' 1")
}

fn st_name() -> TextStyle {
    TextStyle::new(13.0, 500.0)
}

fn st_num() -> TextStyle {
    TextStyle::new(12.5, 500.0).features("'tnum' 1")
}

fn st_small_num() -> TextStyle {
    TextStyle::new(11.0, 600.0).features("'tnum' 1")
}

fn card(p: &Pal) -> El {
    col()
        .padding(18.0)
        .gap(12.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.border)
}

fn hline(p: &Pal) -> El {
    el().w_full().h(1.0).fill(p.border_soft)
}

fn kit_for(p: &Pal) -> Kit {
    Kit::from_palette(PaletteSeed {
        bg: p.card,
        fg: p.text,
        accent: p.primary,
    })
}

fn section_label(label: &str, p: &Pal) -> El {
    text(label)
        .font(st_section())
        .color(p.text_muted)
        .single_line()
}

fn card_header(title: &str, subtitle: &str, p: &Pal) -> El {
    col()
        .min_w(0.0)
        .gap(3.0)
        .child(
            text(title)
                .font(st_card_title())
                .color(p.text)
                .single_line(),
        )
        .child(
            text(subtitle)
                .font(st_caption())
                .color(p.text_secondary)
                .single_line(),
        )
}

fn th(label: &str, w: Option<f32>, grow: bool, p: &Pal) -> El {
    let mut t = text(label).font(st_th()).color(p.text_muted).single_line();
    if let Some(w) = w {
        t = t.w(w).align(Align::End);
    }
    if grow {
        t = t.grow(1.0).min_w(0.0);
    }
    t
}

fn share_bar(share: f64, w: f32, h: f32, p: &Pal) -> El {
    let frac = share.clamp(0.0, 1.0) as f32;
    let fill_w = if frac > 0.0 {
        (w * frac).max(2.0).min(w)
    } else {
        0.0
    };
    row()
        .w(w)
        .h(h)
        .radius(h / 2.0)
        .fill(p.track)
        .child(el().w(fill_w).h(h).radius(h / 2.0).fill(p.bar))
}

fn chip(label: &str, color: Color, w: Option<f32>, p: &Pal) -> El {
    let mut c = row()
        .h(20.0)
        .px(7.0)
        .items_center()
        .justify_center()
        .radius(5.0)
        .fill(color.alpha(0.14))
        .child(
            text(label)
                .font(TextStyle::new(10.0, 600.0).tracking(0.6))
                .color(color)
                .single_line(),
        );
    if let Some(w) = w {
        c = c.w(w);
    }
    let _ = p;
    c
}

fn placeholder(key: &'static str, title: &str, body: impl Into<String>, p: &Pal) -> El {
    col()
        .key(key)
        .w_full()
        .min_h(320.0)
        .items_center()
        .justify_center()
        .gap(10.0)
        .padding(24.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(text(title).font(TextStyle::new(15.0, 600.0)).color(p.text))
        .child(
            text(body.into())
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text_secondary)
                .max_w(460.0)
                .align(Align::Center)
                .wrap(),
        )
}

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

fn brand(p: &Pal) -> El {
    row()
        .items_center()
        .gap(10.0)
        .child(
            row()
                .size(28.0, 28.0)
                .radius(8.0)
                .fill(p.primary)
                .items_center()
                .justify_center()
                .child(
                    text("W")
                        .font(TextStyle::new(15.0, 700.0))
                        .color(p.on_primary),
                ),
        )
        .child(
            text("Widetok")
                .font(TextStyle::new(15.5, 600.0).tracking(-0.2))
                .color(p.text),
        )
}

fn nav_item(tab: Tab, active: bool, p: &Pal) -> El {
    let dot = el().size(6.0, 6.0).radius(3.0).fill(if active {
        p.accent
    } else {
        p.text_muted.alpha(0.55)
    });
    row()
        .key(format!("nav-{}", tab.key()))
        .role("button")
        .label(tab.title())
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(9.0)
        .fill(if active {
            p.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App, _: &mut Tx| s.tab = tab)
        .child(dot)
        .child(
            text(tab.title())
                .font(TextStyle::new(13.0, if active { 600.0 } else { 400.0 }))
                .color(if active { p.text } else { p.text_secondary }),
        )
}

fn period_picker(current: u32, p: &Pal) -> El {
    let mut seg = row()
        .w_full()
        .padding(3.0)
        .gap(2.0)
        .radius(10.0)
        .fill(p.bg)
        .border(1.0, p.border_soft);
    for days in PERIODS {
        let active = days == current;
        seg = seg.child(
            row()
                .key(format!("period-{days}"))
                .role("button")
                .label(format!("{days} days"))
                .grow(1.0)
                .h(28.0)
                .items_center()
                .justify_center()
                .radius(7.0)
                .fill(if active {
                    p.primary
                } else {
                    Color::TRANSPARENT
                })
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App, _: &mut Tx| s.set_period(days))
                .child(
                    text(format!("{days}d"))
                        .font(TextStyle::new(12.0, if active { 600.0 } else { 500.0 }))
                        .color(if active {
                            p.on_primary
                        } else {
                            p.text_secondary
                        }),
                ),
        );
    }
    seg
}

fn theme_card(id: ThemeId, current: ThemeId, p: &Pal) -> El {
    let active = id == current;
    let sw = id.pal();
    row()
        .key(format!("theme-{}", id.as_str()))
        .role("button")
        .label(format!("{} theme", id.name()))
        .w_full()
        .h(36.0)
        .px(9.0)
        .gap(9.0)
        .items_center()
        .radius(9.0)
        .fill(if active { p.accent_soft } else { p.card })
        .border(1.0, if active { p.border } else { p.border_soft })
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App, _: &mut Tx| s.theme = id)
        .child(
            row()
                .gap(3.0)
                .child(el().size(11.0, 11.0).radius(3.0).fill(sw.bg).border(
                    1.0,
                    if id == ThemeId::Noir {
                        Color::srgb(0x3a3a3a)
                    } else {
                        Color::srgb(0x3a4a63)
                    },
                ))
                .child(el().size(11.0, 11.0).radius(3.0).fill(sw.card))
                .child(el().size(11.0, 11.0).radius(3.0).fill(sw.primary)),
        )
        .child(
            text(id.name())
                .font(TextStyle::new(12.5, if active { 600.0 } else { 500.0 }))
                .color(if active { p.text } else { p.text_secondary })
                .grow(1.0)
                .min_w(0.0)
                .single_line(),
        )
        .child(el().size(6.0, 6.0).radius(3.0).fill(if active {
            p.primary
        } else {
            p.text_muted.alpha(0.45)
        }))
}

fn sidebar_footer(s: &App, p: &Pal) -> El {
    let (dot, title, detail) = if let Some(err) = &s.error {
        (p.negative, "Store error".to_string(), tail(err, 28))
    } else if s.scanning {
        (
            p.warning,
            "Scanning agent logs…".to_string(),
            match &s.scan {
                Some(i) => format!("last scan {} files", i.files_seen),
                None => "reading local sources".to_string(),
            },
        )
    } else if s.loading {
        (
            p.warning,
            "Refreshing report…".to_string(),
            format!("{} day window", s.period),
        )
    } else {
        (
            p.positive,
            "Local store up to date".to_string(),
            match &s.scan {
                Some(i) => format!(
                    "{} files · {} new · {} ms",
                    i.files_seen, i.inserted, i.duration_ms
                ),
                None => "local store ready".to_string(),
            },
        )
    };
    col().w_full().gap(10.0).child(hline(p)).child(
        row()
            .w_full()
            .gap(9.0)
            .items_start()
            .child(el().size(6.0, 6.0).radius(3.0).fill(dot).mt(4.0))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(
                        text(title)
                            .font(TextStyle::new(11.5, 500.0))
                            .color(p.text_secondary)
                            .truncate(),
                    )
                    .child(
                        text(detail)
                            .font(TextStyle::new(11.0, 400.0))
                            .color(p.text_muted)
                            .truncate(),
                    ),
            ),
    )
}

fn tail(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        s.chars().skip(count - max).collect()
    }
}

fn sidebar_el(s: &App, p: &Pal) -> El {
    let mut nav = col().w_full().gap(3.0);
    for tab in Tab::ALL {
        nav = nav.child(nav_item(tab, s.tab == tab, p));
    }
    col()
        .w(SIDEBAR_W)
        .h_full()
        .padding(18.0)
        .gap(0.0)
        .fill(p.surface)
        .child(brand(p))
        .child(el().h(24.0))
        .child(section_label("WORKSPACE", p))
        .child(el().h(8.0))
        .child(nav)
        .child(el().grow(1.0))
        .child(section_label("PERIOD", p))
        .child(el().h(8.0))
        .child(period_picker(s.period, p))
        .child(el().h(20.0))
        .child(section_label("THEME", p))
        .child(el().h(8.0))
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(theme_card(ThemeId::Widetok, s.theme, p))
                .child(theme_card(ThemeId::Noir, s.theme, p)),
        )
        .child(el().h(18.0))
        .child(sidebar_footer(s, p))
}

// ---------------------------------------------------------------------------
// Top bar
// ---------------------------------------------------------------------------

fn scan_button(s: &App, p: &Pal) -> El {
    let busy = s.scanning;
    row()
        .key("scan-now")
        .role("button")
        .label("Scan now")
        .h(34.0)
        .px(13.0)
        .gap(7.0)
        .items_center()
        .radius(9.0)
        .fill(if busy { p.raised } else { p.primary })
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut App, _: &mut Tx| s.start_scan(false))
        .child(
            el().size(6.0, 6.0)
                .radius(3.0)
                .fill(if busy { p.warning } else { p.on_primary }),
        )
        .child(
            text(if busy { "Scanning" } else { "Scan now" })
                .font(TextStyle::new(12.5, 600.0))
                .color(if busy { p.text_secondary } else { p.on_primary }),
        )
}

fn topbar_el(s: &App, p: &Pal) -> El {
    let current = s
        .report
        .as_ref()
        .filter(|r| r.days == s.period)
        .map(|r| {
            format!(
                "{} – {} · {} days · {} calls",
                r.from_day,
                r.to_day,
                r.days,
                fmt_int(r.totals.calls)
            )
        })
        .unwrap_or_else(|| format!("Last {} days · waiting for local report", s.period));
    row()
        .w_full()
        .h(68.0)
        .px(26.0)
        .gap(16.0)
        .items_center()
        .justify_between()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(s.tab.title())
                        .font(TextStyle::new(19.0, 600.0).tracking(-0.3))
                        .color(p.text),
                )
                .child(
                    text(current)
                        .font(TextStyle::new(12.0, 400.0))
                        .color(p.text_secondary)
                        .truncate(),
                ),
        )
        .child(
            row()
                .gap(12.0)
                .items_center()
                .child(
                    text(match &s.report {
                        Some(r) if r.days == s.period => {
                            format!("Updated {}", fmt_clock(r.generated_at_ms))
                        }
                        _ => String::new(),
                    })
                    .font(TextStyle::new(11.5, 400.0))
                    .color(p.text_muted),
                )
                .child(scan_button(s, p)),
        )
}

// ---------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------

fn stat_card(
    key: &'static str,
    label: &str,
    value: &str,
    chip_text: &str,
    chip_color: Color,
    hint: &str,
    p: &Pal,
) -> El {
    col()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .padding(18.0)
        .gap(10.0)
        .radius(14.0)
        .fill(p.card)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(text(label).font(st_section()).color(p.text_secondary))
                .child(el().size(6.0, 6.0).radius(3.0).fill(p.accent)),
        )
        .child(text(value).font(st_big()).color(p.text).single_line())
        .child(
            row()
                .items_center()
                .gap(8.0)
                .child(
                    row()
                        .px(7.0)
                        .py(2.0)
                        .radius(6.0)
                        .fill(chip_color.alpha(0.14))
                        .child(
                            text(chip_text)
                                .font(st_small_num())
                                .color(chip_color)
                                .single_line(),
                        ),
                )
                .child(
                    text(hint)
                        .font(st_caption())
                        .color(p.text_muted)
                        .single_line(),
                ),
        )
}

fn stat_row(r: &Report, p: &Pal) -> El {
    let t = &r.totals;
    let prev = &r.prev;
    let days = r.days;
    let hint = format!("vs prev {days}d");
    let (tok_t, tok_c) = delta_chip(delta(t.tokens as f64, prev.tokens as f64), false, p);
    let (cost_t, cost_c) = delta_chip(
        delta(t.cost_micros as f64, prev.cost_micros as f64),
        true,
        p,
    );
    let (call_t, call_c) = delta_chip(delta(t.calls as f64, prev.calls as f64), false, p);
    let active_pct = if days > 0 {
        (t.active_days * 100 / u64::from(days)).min(100)
    } else {
        0
    };
    row()
        .w_full()
        .gap(14.0)
        .items_stretch()
        .child(stat_card(
            "stat-tokens",
            "TOKENS",
            &fmt_tokens(t.tokens),
            &tok_t,
            tok_c,
            &hint,
            p,
        ))
        .child(stat_card(
            "stat-cost",
            "COST",
            &fmt_usd(t.cost_micros),
            &cost_t,
            cost_c,
            &hint,
            p,
        ))
        .child(stat_card(
            "stat-calls",
            "API CALLS",
            &fmt_int(t.calls),
            &call_t,
            call_c,
            &hint,
            p,
        ))
        .child(stat_card(
            "stat-days",
            "ACTIVE DAYS",
            &format!("{}", t.active_days),
            &format!("{active_pct}%"),
            p.info,
            &format!("of {days} days"),
            p,
        ))
}

fn metric_toggle(cur: Metric, p: &Pal) -> El {
    let mut seg = row()
        .padding(3.0)
        .gap(2.0)
        .radius(9.0)
        .fill(p.bg)
        .border(1.0, p.border_soft);
    for m in [Metric::Tokens, Metric::Cost] {
        let active = m == cur;
        seg = seg.child(
            row()
                .key(m.key())
                .role("button")
                .label(m.label())
                .px(11.0)
                .h(24.0)
                .items_center()
                .justify_center()
                .radius(6.0)
                .fill(if active {
                    p.accent_soft
                } else {
                    Color::TRANSPARENT
                })
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App, _: &mut Tx| s.metric = m)
                .child(
                    text(m.label())
                        .font(TextStyle::new(11.5, if active { 600.0 } else { 500.0 }))
                        .color(if active { p.text } else { p.text_secondary }),
                ),
        );
    }
    seg
}

fn daily_card(r: &Report, s: &App, p: &Pal) -> El {
    let metric = s.metric;
    let bars: Vec<(String, f32)> = r
        .daily
        .iter()
        .map(|d| {
            let label = day_label(&d.day, r.days);
            let v = match metric {
                Metric::Tokens => d.tokens as f32,
                Metric::Cost => d.cost_micros as f32 / 1e6,
            };
            (label, v)
        })
        .collect();
    let fmt: fn(f32) -> String = match metric {
        Metric::Tokens => fmt_tokens_axis,
        Metric::Cost => |v| fmt_usd((v.max(0.0) as f64 * 1e6).round() as i64),
    };
    let kit = kit_for(p);
    let chart = BarChart::new("chart-daily")
        .label(match metric {
            Metric::Tokens => "Tokens per day",
            Metric::Cost => "Cost per day in USD",
        })
        .bars(bars)
        .height(222.0)
        .color(p.bar)
        .format(fmt)
        .build(&kit);
    card(p)
        .key("daily-card")
        .gap(8.0)
        .grow(2.0)
        .min_w(0.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .justify_between()
                .child(card_header(
                    "Daily usage",
                    match metric {
                        Metric::Tokens => "Tokens processed per day",
                        Metric::Cost => "Spend per day in USD",
                    },
                    p,
                ))
                .child(metric_toggle(metric, p)),
        )
        .child(chart)
}

fn agent_split_card(r: &Report, p: &Pal) -> El {
    let kit = kit_for(p);
    let mut c = card(p)
        .key("agents-card")
        .gap(12.0)
        .grow(1.0)
        .min_w(280.0)
        .child(card_header("By agent", "Share of processed tokens", p));
    if r.agents.is_empty() {
        c = c.child(
            text("No agent activity in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
        return c;
    }
    let bars: Vec<(String, f32)> = r
        .agents
        .iter()
        .map(|a| (agent_name(&a.name), a.tokens as f32))
        .collect();
    c = c.child(
        BarChart::new("chart-agents")
            .label("Tokens by agent")
            .bars(bars)
            .horizontal()
            .color(p.bar)
            .format(|v| fmt_tokens(v.max(0.0).round() as u64))
            .build(&kit),
    );
    let paid: Vec<String> = r
        .agents
        .iter()
        .filter(|a| a.cost_micros > 0)
        .map(|a| format!("{} {}", agent_name(&a.name), fmt_usd(a.cost_micros)))
        .collect();
    if !paid.is_empty() {
        c = c.child(hline(p)).child(
            text(format!("Billable: {}", paid.join(" · ")))
                .font(st_caption())
                .color(p.text_secondary)
                .wrap(),
        );
    }
    c
}

fn breakdown_header(full: bool, p: &Pal) -> El {
    let mut r = row()
        .w_full()
        .h(26.0)
        .gap(10.0)
        .items_center()
        .child(th("NAME", None, true, p))
        .child(th("TOKENS", Some(if full { 92.0 } else { 64.0 }), false, p))
        .child(th("SHARE", Some(if full { 96.0 } else { 44.0 }), false, p));
    if full {
        r = r.child(text("").w(48.0));
    }
    r = r.child(th("COST", Some(if full { 88.0 } else { 68.0 }), false, p));
    if full {
        r = r.child(th("CALLS", Some(56.0), false, p));
    }
    r
}

fn breakdown_row(item: &Row, full: bool, p: &Pal) -> El {
    let cost_color = if item.cost_micros > 0 {
        p.text
    } else {
        p.text_muted
    };
    let mut r = row()
        .w_full()
        .h(38.0)
        .gap(10.0)
        .items_center()
        .child(
            text(item.name.clone())
                .font(st_name())
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            text(fmt_tokens(item.tokens))
                .font(st_num())
                .color(p.text_secondary)
                .w(if full { 92.0 } else { 64.0 })
                .align(Align::End),
        )
        .child(share_bar(
            item.share,
            if full { 96.0 } else { 44.0 },
            4.0,
            p,
        ));
    if full {
        r = r.child(
            text(format!("{:.1}%", item.share * 100.0))
                .font(st_num())
                .color(p.text_muted)
                .w(48.0)
                .align(Align::End),
        );
    }
    r = r.child(
        text(fmt_usd(item.cost_micros))
            .font(st_num())
            .color(cost_color)
            .w(if full { 88.0 } else { 68.0 })
            .align(Align::End),
    );
    if full {
        r = r.child(
            text(fmt_int(item.calls))
                .font(st_num())
                .color(p.text_muted)
                .w(56.0)
                .align(Align::End),
        );
    }
    r
}

fn breakdown_card(
    key: &'static str,
    title: &'static str,
    subtitle: &'static str,
    rows: &[Row],
    p: &Pal,
) -> El {
    let mut c = card(p)
        .key(key)
        .gap(0.0)
        .child(card_header(title, subtitle, p));
    c = c
        .child(el().h(10.0))
        .child(breakdown_header(false, p))
        .child(hline(p));
    for (i, item) in rows.iter().enumerate() {
        if i > 0 {
            c = c.child(hline(p));
        }
        c = c.child(breakdown_row(item, false, p));
    }
    if rows.is_empty() {
        c = c.child(el().h(8.0)).child(
            text("No data in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
    }
    c
}

fn tools_header(full: bool, p: &Pal) -> El {
    let mut r = row()
        .w_full()
        .h(26.0)
        .gap(10.0)
        .items_center()
        .child(
            text("KIND")
                .font(st_th())
                .color(p.text_muted)
                .single_line()
                .w(if full { 84.0 } else { 64.0 })
                .align(Align::Center),
        )
        .child(th("TOOL", None, true, p))
        .child(th("CALLS", Some(if full { 60.0 } else { 44.0 }), false, p));
    if full {
        r = r.child(th("TURNS", Some(56.0), false, p));
    }
    r.child(th(
        "TURN COST",
        Some(if full { 88.0 } else { 72.0 }),
        false,
        p,
    ))
}

fn tool_row(t: &ToolRow, full: bool, p: &Pal) -> El {
    let c = kind_color(&t.kind, p);
    let mut r = row()
        .w_full()
        .h(36.0)
        .gap(10.0)
        .items_center()
        .child(chip(
            &t.kind.to_uppercase(),
            c,
            Some(if full { 84.0 } else { 64.0 }),
            p,
        ))
        .child(
            text(tool_display(t))
                .font(st_name())
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            text(fmt_int(t.calls))
                .font(st_num())
                .color(p.text_secondary)
                .w(if full { 60.0 } else { 44.0 })
                .align(Align::End),
        );
    if full {
        r = r.child(
            text(fmt_int(t.turns))
                .font(st_num())
                .color(p.text_muted)
                .w(56.0)
                .align(Align::End),
        );
    }
    r.child(
        text(fmt_usd(t.cost_micros))
            .font(st_num())
            .color(if t.cost_micros > 0 {
                p.text
            } else {
                p.text_muted
            })
            .w(if full { 88.0 } else { 72.0 })
            .align(Align::End),
    )
}

fn tools_card(tools: &[ToolRow], full: bool, key: &'static str, p: &Pal) -> El {
    let mut c = if full {
        card(p).key(key).gap(0.0)
    } else {
        card(p).key(key).gap(0.0).child(card_header(
            "Tool attribution",
            "What the tokens were spent on",
            p,
        ))
    };
    c = c.child(el().h(if full { 0.0 } else { 10.0 }));
    c = c.child(tools_header(full, p)).child(hline(p));
    for (i, t) in tools.iter().enumerate() {
        if i > 0 {
            c = c.child(hline(p));
        }
        c = c.child(tool_row(t, full, p));
    }
    if tools.is_empty() {
        c = c.child(el().h(8.0)).child(
            text("No tool calls recorded in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
    }
    c = c.child(el().h(8.0)).child(
        text("Turn cost counts the full cost of every turn that used the tool; rows overlap.")
            .font(st_caption())
            .color(p.text_muted)
            .wrap(),
    );
    c
}

fn session_row(s: &SessionRow, p: &Pal) -> El {
    let project = if s.project.is_empty() {
        "No project".to_string()
    } else {
        s.project.clone()
    };
    let meta = format!(
        "{} · {} · {} · {}",
        agent_name(&s.agent),
        if s.model.is_empty() {
            "unknown"
        } else {
            &s.model
        },
        fmt_tokens(s.tokens),
        fmt_when(s.ts_ms)
    );
    col()
        .w_full()
        .py(9.0)
        .gap(3.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(
                    text(project)
                        .font(st_name())
                        .color(p.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    text(fmt_usd(s.cost_micros))
                        .font(st_num())
                        .color(if s.cost_micros > 0 {
                            p.text
                        } else {
                            p.text_muted
                        }),
                ),
        )
        .child(
            text(meta)
                .font(st_caption())
                .color(p.text_secondary)
                .truncate(),
        )
}

fn sessions_card(sessions: &[SessionRow], p: &Pal) -> El {
    let mut c = card(p).key("sessions-card").gap(0.0).child(card_header(
        "Recent sessions",
        "Latest activity first",
        p,
    ));
    c = c.child(el().h(10.0));
    if sessions.is_empty() {
        c = c.child(
            text("No sessions in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
        return c;
    }
    for (i, s) in sessions.iter().enumerate() {
        if i > 0 {
            c = c.child(hline(p));
        }
        c = c.child(session_row(s, p));
    }
    c
}

fn overview(r: &Report, s: &App, p: &Pal) -> El {
    col()
        .key("tab-overview")
        .w_full()
        .gap(16.0)
        .child(stat_row(r, p))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_stretch()
                .child(daily_card(r, s, p))
                .child(agent_split_card(r, p)),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_stretch()
                .child(
                    breakdown_card("models-card", "Top models", "By token volume", &r.models, p)
                        .grow(1.35)
                        .min_w(0.0),
                )
                .child(
                    breakdown_card(
                        "projects-card",
                        "Top projects",
                        "Where the work happened",
                        &r.projects,
                        p,
                    )
                    .grow(1.0)
                    .min_w(0.0),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_stretch()
                .child(
                    tools_card(&r.tools, false, "tools-card", p)
                        .grow(1.35)
                        .min_w(0.0),
                )
                .child(sessions_card(&r.sessions, p).grow(1.0).min_w(0.0)),
        )
}

// ---------------------------------------------------------------------------
// Detail tabs
// ---------------------------------------------------------------------------

fn breakdown_tab(
    key: &'static str,
    title: &'static str,
    subtitle: &'static str,
    chart_label: &'static str,
    chart_key: &'static str,
    rows: &[Row],
    p: &Pal,
) -> El {
    let kit = kit_for(p);
    let mut top = card(p).gap(10.0).child(card_header(title, subtitle, p));
    let bars: Vec<(String, f32)> = rows
        .iter()
        .take(10)
        .map(|r| (r.name.clone(), r.tokens as f32))
        .collect();
    if bars.is_empty() {
        top = top.child(
            text("No data in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
    } else {
        top = top.child(
            BarChart::new(chart_key)
                .label(chart_label)
                .bars(bars)
                .horizontal()
                .color(p.bar)
                .format(|v| fmt_tokens(v.max(0.0).round() as u64))
                .build(&kit),
        );
    }
    let mut table = card(p)
        .gap(0.0)
        .child(breakdown_header(true, p))
        .child(hline(p));
    for (i, item) in rows.iter().enumerate() {
        if i > 0 {
            table = table.child(hline(p));
        }
        table = table.child(breakdown_row(item, true, p));
    }
    if rows.is_empty() {
        table = table.child(el().h(8.0)).child(
            text("No data in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
    }
    col().key(key).w_full().gap(16.0).child(top).child(table)
}

fn tools_tab(r: &Report, p: &Pal) -> El {
    let kit = kit_for(p);
    let mut top = card(p).gap(10.0).child(card_header(
        "What the tokens were spent on",
        "Tool calls in this period",
        p,
    ));
    let bars: Vec<(String, f32)> = r
        .tools
        .iter()
        .take(10)
        .map(|t| (tool_display(t), t.calls as f32))
        .collect();
    if bars.is_empty() {
        top = top.child(
            text("No tool calls recorded in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
    } else {
        top = top.child(
            BarChart::new("chart-tools")
                .label("Calls by tool")
                .bars(bars)
                .horizontal()
                .color(p.bar)
                .format(|v| fmt_int(v.max(0.0).round() as u64))
                .build(&kit),
        );
    }
    col()
        .key("tab-tools")
        .w_full()
        .gap(16.0)
        .child(top)
        .child(tools_card(&r.tools, true, "tools-full", p))
}

fn sessions_tab(r: &Report, p: &Pal) -> El {
    let mut table = card(p)
        .gap(0.0)
        .child(
            row()
                .w_full()
                .h(26.0)
                .gap(10.0)
                .items_center()
                .child(th("AGENT", Some(118.0), false, p))
                .child(th("PROJECT", None, true, p))
                .child(th("MODEL", Some(210.0), false, p))
                .child(th("WHEN", Some(126.0), false, p))
                .child(th("TOKENS", Some(84.0), false, p))
                .child(th("COST", Some(84.0), false, p))
                .child(th("CALLS", Some(56.0), false, p)),
        )
        .child(hline(p));
    for (i, s) in r.sessions.iter().enumerate() {
        if i > 0 {
            table = table.child(hline(p));
        }
        let c = agent_color(&s.agent, p);
        let when = fmt_when(s.ts_ms);
        table = table.child(
            row()
                .w_full()
                .h(40.0)
                .gap(10.0)
                .items_center()
                .child(
                    row().w(118.0).child(
                        row()
                            .key("session-agent")
                            .h(22.0)
                            .px(8.0)
                            .gap(6.0)
                            .items_center()
                            .radius(6.0)
                            .fill(c.alpha(0.14))
                            .child(el().size(5.0, 5.0).radius(2.5).fill(c))
                            .child(
                                text(agent_name(&s.agent))
                                    .font(TextStyle::new(11.5, 600.0))
                                    .color(c)
                                    .single_line(),
                            ),
                    ),
                )
                .child(
                    text(if s.project.is_empty() {
                        "No project".to_string()
                    } else {
                        s.project.clone()
                    })
                    .font(st_name())
                    .color(p.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
                )
                .child(
                    text(if s.model.is_empty() {
                        "unknown".to_string()
                    } else {
                        s.model.clone()
                    })
                    .font(st_caption())
                    .color(p.text_secondary)
                    .w(210.0)
                    .truncate(),
                )
                .child(
                    text(when)
                        .font(st_caption())
                        .color(p.text_secondary)
                        .w(126.0)
                        .single_line(),
                )
                .child(
                    text(fmt_tokens(s.tokens))
                        .font(st_num())
                        .color(p.text_secondary)
                        .w(84.0)
                        .align(Align::End),
                )
                .child(
                    text(fmt_usd(s.cost_micros))
                        .font(st_num())
                        .color(if s.cost_micros > 0 {
                            p.text
                        } else {
                            p.text_muted
                        })
                        .w(84.0)
                        .align(Align::End),
                )
                .child(
                    text(fmt_int(s.calls))
                        .font(st_num())
                        .color(p.text_muted)
                        .w(56.0)
                        .align(Align::End),
                ),
        );
    }
    if r.sessions.is_empty() {
        table = table.child(el().h(8.0)).child(
            text("No sessions in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
    }
    col().key("tab-sessions").w_full().gap(16.0).child(table)
}

// ---------------------------------------------------------------------------
// Frame assembly
// ---------------------------------------------------------------------------

fn content_el(s: &App, p: &Pal) -> El {
    let report = s.report.as_ref().filter(|r| r.days == s.period);
    let body = match report {
        None => match &s.error {
            Some(err) => placeholder("state-error", "Could not load usage", tail(err, 180), p),
            None => placeholder(
                "state-loading",
                "Reading local usage…",
                format!(
                    "Scanning agent logs for the last {} days. First launches can take a few seconds.",
                    s.period
                ),
                p,
            ),
        },
        Some(r) if r.totals.calls == 0 => placeholder(
            "state-empty",
            "Nothing recorded yet",
            format!(
                "No usage found between {} and {}. Run an agent, then press Scan now.",
                r.from_day, r.to_day
            ),
            p,
        ),
        Some(r) => match s.tab {
            Tab::Overview => overview(r, s, p),
            Tab::Agents => {
                let rows: Vec<Row> = r
                    .agents
                    .iter()
                    .map(|a| Row {
                        name: agent_name(&a.name),
                        ..a.clone()
                    })
                    .collect();
                breakdown_tab(
                    "tab-agents",
                    "Tokens by agent",
                    "Which coding agent consumes the most",
                    "Tokens by agent",
                    "tab-chart-agents",
                    &rows,
                    p,
                )
            }
            Tab::Models => breakdown_tab(
                "tab-models",
                "Tokens by model",
                "Top 10 models by processed tokens",
                "Tokens by model",
                "tab-chart-models",
                &r.models,
                p,
            ),
            Tab::Projects => breakdown_tab(
                "tab-projects",
                "Tokens by project",
                "Top 10 working directories",
                "Tokens by project",
                "tab-chart-projects",
                &r.projects,
                p,
            ),
            Tab::Tools => tools_tab(r, p),
            Tab::Sessions => sessions_tab(r, p),
        },
    };
    col()
        .key("content")
        .w_full()
        .padding(26.0)
        .gap(16.0)
        .child(body)
}

fn view(s: &App, _cx: &mut Cx<App>) -> El {
    let p = s.theme.pal();
    let main = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(topbar_el(s, &p))
        .child(el().w_full().h(1.0).fill(p.border_soft))
        .child(
            col()
                .key("content-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(content_el(s, &p)),
        );
    row()
        .key("app")
        .w_full()
        .h_full()
        .fill(p.bg)
        .items_stretch()
        .child(sidebar_el(s, &p))
        .child(el().w(1.0).h_full().fill(p.border_soft))
        .child(main)
}

// ---------------------------------------------------------------------------
// Scenes for headless snapshots
// ---------------------------------------------------------------------------

fn scene_noir(s: &mut App) {
    s.theme = ThemeId::Noir;
    s.saved_theme = ThemeId::Noir;
}

fn scene_agents(s: &mut App) {
    s.tab = Tab::Agents;
}

fn scene_models(s: &mut App) {
    s.tab = Tab::Models;
}

fn scene_projects(s: &mut App) {
    s.tab = Tab::Projects;
}

fn scene_tools(s: &mut App) {
    s.tab = Tab::Tools;
}

fn scene_sessions(s: &mut App) {
    s.tab = Tab::Sessions;
}

fn scene_noir_overview(s: &mut App) {
    s.theme = ThemeId::Noir;
    s.saved_theme = ThemeId::Noir;
    s.tab = Tab::Overview;
}

fn scene_cost(s: &mut App) {
    s.metric = Metric::Cost;
}

fn main() {
    rune::run(AppSpec::<App> {
        scenes: &[
            ("noir", scene_noir),
            ("agents", scene_agents),
            ("models", scene_models),
            ("projects", scene_projects),
            ("tools", scene_tools),
            ("sessions", scene_sessions),
            ("noir-overview", scene_noir_overview),
            ("cost", scene_cost),
        ],
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("Widetok", (1280.0, 860.0), init, view)
    });
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use wt_store::report::{DayPoint, Totals};

    fn row(name: &str, tokens: u64, cost: i64, calls: u64) -> Row {
        Row {
            name: name.to_string(),
            tokens,
            cost_micros: cost,
            calls,
            share: 0.5,
        }
    }

    fn fixture(days: u32, calls: u64) -> Report {
        let today = Local::now();
        let daily: Vec<DayPoint> = (0..days.min(14))
            .map(|i| DayPoint {
                day: (today - chrono::Duration::days(i64::from(i)))
                    .format("%Y-%m-%d")
                    .to_string(),
                tokens: 12_000_000 + u64::from(i) * 1_500_000,
                cost_micros: 1_200_000 + i64::from(i) * 300_000,
                calls: 120,
            })
            .collect();
        Report {
            generated_at_ms: today.timestamp_millis(),
            days,
            from_day: "2026-11-29".to_string(),
            to_day: today.format("%Y-%m-%d").to_string(),
            totals: Totals {
                tokens: 1_262_000_000,
                cost_micros: 168_420_000,
                calls,
                input: 40_280_000,
                output: 6_280_000,
                cache_read: 1_210_000_000,
                cache_write: 0,
                reasoning: 1_770_000,
                active_days: 23,
                unpriced_calls: 0,
            },
            prev: Totals {
                tokens: 1_000_000_000,
                cost_micros: 150_000_000,
                calls: calls.saturating_sub(20),
                ..Totals::default()
            },
            agents: vec![
                row("omp", 607_460_000, 138_000_000, 2795),
                row("opencode", 453_110_000, 0, 3495),
                row("codex", 197_820_000, 30_420_000, 862),
            ],
            models: vec![
                row("gpt-6.1-sol", 787_930_000, 165_000_000, 3514),
                row("deepseek-v4.1-flash-free", 453_130_000, 0, 3495),
                row("gpt-6.2-sol", 17_210_000, 3_350_000, 134),
            ],
            projects: vec![
                row("vone-windows-main", 848_720_000, 135_000_000, 4614),
                row("apoll", 162_730_000, 23_870_000, 673),
                row("openproxy", 128_740_000, 0, 942),
            ],
            tools: vec![
                ToolRow {
                    kind: "shell".to_string(),
                    name: "cargo".to_string(),
                    server: None,
                    calls: 412,
                    turns: 190,
                    cost_micros: 42_000_000,
                },
                ToolRow {
                    kind: "mcp".to_string(),
                    name: "create_issue".to_string(),
                    server: Some("github".to_string()),
                    calls: 31,
                    turns: 22,
                    cost_micros: 6_100_000,
                },
                ToolRow {
                    kind: "skill".to_string(),
                    name: "pdfs".to_string(),
                    server: None,
                    calls: 4,
                    turns: 4,
                    cost_micros: 900_000,
                },
            ],
            daily,
            sessions: vec![SessionRow {
                agent: "opencode".to_string(),
                session_id: "ses_1".to_string(),
                project: "vone-windows-main".to_string(),
                model: "deepseek-v4.1-flash-free".to_string(),
                ts_ms: today.timestamp_millis() - 3_600_000,
                tokens: 4_200_000,
                cost_micros: 0,
                calls: 42,
            }],
        }
    }

    fn test_app(report: Report) -> (App, Receiver<Job>, Sender<Msg>) {
        let (job_tx, job_rx) = mpsc::channel();
        let (msg_tx, msg_rx) = mpsc::channel();
        let app = App {
            tab: Tab::Overview,
            period: report.days,
            metric: Metric::Tokens,
            theme: ThemeId::Widetok,
            saved_theme: ThemeId::Widetok,
            report: Some(report),
            scan: None,
            scanning: false,
            loading: false,
            error: None,
            jobs: job_tx,
            inbox: msg_rx,
            waker_slot: Arc::new(Mutex::new(None)),
        };
        (app, job_rx, msg_tx)
    }

    fn env() -> Env {
        Env {
            system_dark: true,
            scale: 2.0,
        }
    }

    #[test]
    fn overview_renders_all_panels() {
        let (app, _jobs, _msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 1100.0), env());
        rt.frame(0.0);
        for key in [
            "nav-overview",
            "stat-tokens",
            "stat-cost",
            "chart-daily",
            "chart-agents",
            "models-card",
            "projects-card",
            "tools-card",
            "sessions-card",
            "scan-now",
        ] {
            assert!(rt.presented(key).is_some(), "missing element {key}");
        }
    }

    #[test]
    fn theme_buttons_switch_between_widetok_and_noir() {
        let (app, _jobs, _msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 860.0), env());
        rt.frame(0.0);
        rt.click("theme-noir");
        assert_eq!(rt.state.theme, ThemeId::Noir);
        rt.frame(0.016);
        assert!(rt.presented("chart-daily").is_some());
        rt.click("theme-widetok");
        assert_eq!(rt.state.theme, ThemeId::Widetok);
        rt.frame(0.032);
        assert!(rt.presented("theme-noir").is_some());
    }

    #[test]
    fn nav_clicks_swap_the_active_tab() {
        let (app, _jobs, _msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 860.0), env());
        rt.frame(0.0);
        for (key, tab, marker) in [
            ("nav-agents", Tab::Agents, "tab-agents"),
            ("nav-models", Tab::Models, "tab-models"),
            ("nav-projects", Tab::Projects, "tab-projects"),
            ("nav-tools", Tab::Tools, "chart-tools"),
            ("nav-sessions", Tab::Sessions, "tab-sessions"),
            ("nav-overview", Tab::Overview, "stat-tokens"),
        ] {
            rt.click(key);
            assert_eq!(rt.state.tab, tab, "clicking {key}");
            rt.frame(0.016);
            assert!(rt.presented(marker).is_some(), "{marker} missing on {key}");
        }
    }

    #[test]
    fn period_pick_requests_a_load_and_applies_the_matching_report() {
        let (app, jobs, msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 860.0), env());
        rt.frame(0.0);
        rt.click("period-7");
        assert_eq!(rt.state.period, 7);
        assert!(rt.state.loading);
        match jobs.try_recv() {
            Ok(Job::Load { days: 7 }) => {}
            _ => panic!("expected a Load job for 7 days"),
        }
        rt.frame(0.016);
        // Stale 30-day report must not satisfy the 7-day picker.
        assert!(rt.presented("state-loading").is_some());
        msgs.send(Msg::Loaded(Box::new(fixture(7, 600)))).unwrap();
        assert!(rt.state.drain());
        assert!(!rt.state.loading);
        assert_eq!(rt.state.report.as_ref().unwrap().days, 7);
        rt.frame(0.032);
        assert!(rt.presented("stat-tokens").is_some());
    }

    #[test]
    fn scan_button_queues_a_scan_and_scan_messages_update_status() {
        let (app, jobs, msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 860.0), env());
        rt.frame(0.0);
        rt.click("scan-now");
        assert!(rt.state.scanning);
        match jobs.try_recv() {
            Ok(Job::Scan {
                days: 30,
                full: false,
            }) => {}
            _ => panic!("expected an incremental 30-day scan"),
        }
        msgs.send(Msg::Scanned(ScanInfo {
            files_seen: 52,
            inserted: 3,
            duration_ms: 42,
        }))
        .unwrap();
        assert!(rt.state.drain());
        assert!(!rt.state.scanning);
        assert_eq!(rt.state.scan.as_ref().unwrap().inserted, 3);
        assert!(rt.presented("nav-overview").is_some());
    }

    #[test]
    fn empty_and_cost_views_render() {
        let (mut app, _jobs, _msgs) = test_app(fixture(30, 0));
        app.tab = Tab::Overview;
        let mut rt = Runtime::new(app, view, (1280.0, 860.0), env());
        rt.frame(0.0);
        assert!(rt.presented("state-empty").is_some());

        let (mut app, _jobs, _msgs) = test_app(fixture(30, 7152));
        app.metric = Metric::Cost;
        let mut rt = Runtime::new(app, view, (1280.0, 1000.0), env());
        rt.frame(0.0);
        assert!(rt.presented("chart-daily").is_some());
        rt.click("metric-tokens");
        assert_eq!(rt.state.metric, Metric::Tokens);
    }

    #[test]
    fn formatting_helpers() {
        assert_eq!(fmt_tokens(1_262_000_000), "1.26B");
        assert_eq!(fmt_tokens(453_130_000), "453.13M");
        assert_eq!(fmt_tokens(123_500), "123.5K");
        assert_eq!(fmt_tokens(940), "940");
        assert_eq!(fmt_usd(0), "$0.00");
        assert_eq!(fmt_usd(168_420_000), "$168.42");
        assert_eq!(fmt_usd(4_500), "$0.0045");
        assert_eq!(fmt_usd(1_234_567_890), "$1,234.57");
        assert_eq!(fmt_int(1_234_567), "1,234,567");
        assert_eq!(fmt_int(999), "999");
    }

    #[test]
    fn delta_chips_invert_semantics_for_cost() {
        let w = ThemeId::Widetok.pal();
        let up = delta(150.0, 100.0);
        let (t, c) = delta_chip(up, true, &w);
        assert_eq!(t, "+50.0%");
        assert_eq!(c, w.negative);
        let down = delta(80.0, 100.0);
        let (t, c) = delta_chip(down, true, &w);
        assert_eq!(t, "-20.0%");
        assert_eq!(c, w.positive);
        let (t, _) = delta_chip(delta(5.0, 0.0), false, &w);
        assert_eq!(t, "new");
        let (t, _) = delta_chip(delta(0.0, 0.0), false, &w);
        assert_eq!(t, "—");
        // Explosive growth reads as a multiple instead of +4069.7%.
        let (t, c) = delta_chip(delta(4169.7, 100.0), false, &w);
        assert_eq!(t, "41.7x");
        assert_eq!(c, w.info);
        assert_eq!(fmt_tokens_axis(200_000_000.0), "200M");
        assert_eq!(fmt_tokens_axis(12_500_000.0), "12.5M");
        assert_eq!(fmt_tokens_axis(0.0), "0");
    }
}
