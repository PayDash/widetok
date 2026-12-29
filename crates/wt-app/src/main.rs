//! Widetok desktop app: Rune-native dashboard over the local usage store.
//! One worker thread owns SQLite; the UI thread only ever holds a `Report`
//! snapshot, so the frame loop does no I/O.

// Release builds are GUI-subsystem binaries: double-clicking must not spawn a
// Windows Terminal console next to the window. Debug builds keep the console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod allowance_ui;
mod icons;
mod loading;
mod marks;
mod profile;
mod sessions;
mod skills;
mod sync_ui;
mod theme;
mod worker;
use sync_ui::sync_tab;
use worker::worker;
use wt_store::allowance::{Allowances, Plan};
use wt_store::report::{SESSION_PAGE_SIZE, SessionPage};

use chrono::{DateTime, Datelike, Local, NaiveDate};
use icons as ic;
use marks::Marks;
use rune::{
    Align, AppSpec, Color, Cursor, Cx, El, Gradient, Icon, Image, LoopSpec, ScrollSpec, Shadow,
    SurfaceFit, TextEdit, TextStyle, Tx, Waker, col, el, icon as svg_icon, row, text, text_input,
};
use std::collections::HashSet;
use std::f32::consts::{FRAC_PI_2, PI};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use theme::{Pal, ThemeId};
use wt_core::Pricing;
use wt_store::report::{DayPoint, DeviceInfo, Query, Report, Row, ToolRow};
use wt_store::sync::{self, SyncConfig, SyncOutcome, SyncRole, TelegramProgress};
use wt_store::{Store, default_db_path, pricing_cache_path};

const PERIODS: [u32; 4] = [7, 30, 90, 365];
const SIDEBAR_W: f32 = 232.0;
const RAIL_W: f32 = 68.0;
/// Height of the app-drawn titlebar; matches the `Titlebar` handed to Rune.
const BAR_H: f32 = 56.0;
/// macOS traffic-light close button origin inside the titlebar.
const TRAFFIC: (f32, f32) = (18.0, (BAR_H - 14.0) / 2.0);

static FONT_FILES: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../assets/fonts/GeistMono-SemiBold.ttf"),
];
const FONT_FAMILIES: (&str, &str) = ("Geist", "Geist Mono");

// ---------------------------------------------------------------------------
// State, worker plumbing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Overview,
    Profile,
    Agents,
    Models,
    Projects,
    Devices,
    Tools,
    Skills,
    Sessions,
    Allowances,
    Sync,
}

impl Tab {
    const ALL: [Tab; 11] = [
        Tab::Overview,
        Tab::Profile,
        Tab::Agents,
        Tab::Models,
        Tab::Projects,
        Tab::Devices,
        Tab::Tools,
        Tab::Skills,
        Tab::Sessions,
        Tab::Allowances,
        Tab::Sync,
    ];

    fn key(self) -> &'static str {
        match self {
            Tab::Overview => "overview",
            Tab::Profile => "profile",
            Tab::Agents => "agents",
            Tab::Models => "models",
            Tab::Projects => "projects",
            Tab::Devices => "devices",
            Tab::Tools => "tools",
            Tab::Skills => "skills",
            Tab::Sessions => "sessions",
            Tab::Allowances => "allowances",
            Tab::Sync => "sync",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Profile => "Profile",
            Tab::Agents => "Agents",
            Tab::Models => "Models",
            Tab::Projects => "Projects",
            Tab::Devices => "Devices",
            Tab::Tools => "Tools",
            Tab::Skills => "Skills",
            Tab::Sessions => "Sessions",
            Tab::Allowances => "Allowances",
            Tab::Sync => "Sync",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Tab::Overview => &ic::GRID,
            Tab::Profile => &ic::PROFILE,
            Tab::Agents => &ic::AGENTS,
            Tab::Models => &ic::MODELS,
            Tab::Projects => &ic::PROJECTS,
            Tab::Devices => &ic::DEVICES,
            Tab::Tools => &ic::TOOLS,
            Tab::Skills => &ic::SKILL,
            Tab::Sessions => &ic::SESSIONS,
            Tab::Allowances => &ic::TOKENS,
            Tab::Sync => &ic::SYNC,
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
    Profile(Option<String>),
    Load {
        query: Query,
    },
    Sessions {
        query: Query,
        search: String,
        page: usize,
    },
    SavePlan {
        agent: String,
        plan: Option<Plan>,
    },
    Scan {
        query: Query,
        full: bool,
    },
    Sync {
        action: SyncAction,
        query: Query,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SyncMode {
    Direct,
    Telegram,
    Folder,
}

enum SyncAction {
    Host,
    JoinDirect { code: String },
    TelegramCreate { token: String, chat: String },
    TelegramJoin { code: String },
    Create { folder: String },
    Join { folder: String, code: String },
    Run,
    Leave,
}

struct SyncUpdate {
    config: Option<SyncConfig>,
    outcome: Option<SyncOutcome>,
    error: Option<String>,
}

enum Msg {
    Profile(
        Option<String>,
        Result<Box<wt_store::report::ProfileStats>, String>,
    ),
    Loaded(Box<Report>),
    Sessions {
        query: Query,
        search: String,
        page: usize,
        result: Result<SessionPage, String>,
    },
    Allowances(Result<Allowances, String>),
    Scanned(ScanInfo),
    Synced(Box<SyncUpdate>),
    TelegramProgress(TelegramProgress),
    Failed(String),
}

#[derive(Clone, Default, Debug)]
struct ScanInfo {
    inserted: usize,
    completed_ms: Option<i64>,
    error: Option<String>,
}

type WakeSlot = Arc<Mutex<Option<Waker>>>;

struct App {
    tab: Tab,
    period: u32,
    metric: Metric,
    headline: Headline,
    skill_sort: skills::Sort,
    filter_device: Option<String>,
    filter_agent: Option<String>,
    theme: ThemeId,
    saved_theme: ThemeId,
    sidebar_open: bool,
    report: Option<Report>,
    scan: Option<ScanInfo>,
    session_search: TextEdit,
    session_page: usize,
    session_results: Option<SessionPage>,
    session_detail: Option<String>,
    profile: profile::Profile,
    allowances: Allowances,
    allowance_agent: String,
    allowance_day: TextEdit,
    allowance_cap: TextEdit,
    allowance_error: Option<String>,
    scanning: bool,
    loading: bool,
    loading_since: Option<Instant>,
    recent_reports: Vec<Report>,
    error: Option<String>,
    jobs: Sender<Job>,
    inbox: Receiver<Msg>,
    waker_slot: WakeSlot,
    marks: Marks,
    sync: Option<SyncConfig>,
    sync_busy: bool,
    sync_last: Option<SyncOutcome>,
    telegram_progress: Option<TelegramProgress>,
    sync_error: Option<String>,
    sync_folder: TextEdit,
    sync_code_input: TextEdit,
    sync_token: TextEdit,
    sync_chat: TextEdit,
    show_code: bool,
    sync_mode: SyncMode,
}

impl App {
    fn query(&self) -> Query {
        Query {
            days: self.period,
            device: if self.tab == Tab::Devices {
                None
            } else {
                self.filter_device.clone()
            },
            agent: if self.tab == Tab::Devices {
                None
            } else {
                self.filter_agent.clone()
            },
        }
    }

    fn report_current(&self) -> Option<&Report> {
        if self.loading {
            return None;
        }
        let query = self.query();
        self.report.as_ref().filter(|r| r.matches(&query))
    }

    fn select_tab(&mut self, tab: Tab) {
        let previous = self.query();
        self.tab = tab;
        if self.query() != previous {
            self.reload();
        }
        if tab == Tab::Profile {
            self.load_profile();
        }
        if tab == Tab::Sessions && !self.loading {
            self.load_sessions(0);
        }
    }

    fn load_profile(&mut self) {
        if self
            .jobs
            .send(Job::Profile(self.profile.device.clone()))
            .is_err()
        {
            self.profile.loading_since = None;
            self.profile.stats = Some(Err("Background worker is not running.".into()));
        }
    }

    fn load_sessions(&mut self, page: usize) {
        self.session_page = page;
        self.session_detail = None;
        self.session_results = None;
        self.request_sessions();
    }

    fn request_sessions(&self) {
        let _ = self.jobs.send(Job::Sessions {
            query: self.query(),
            search: self.session_search.text.trim().to_string(),
            page: self.session_page,
        });
    }

    fn reload(&mut self) {
        self.session_page = 0;
        self.session_results = None;
        self.error = None;
        let query = self.query();
        let day = today_key();
        let matches = |r: &Report| r.matches(&query) && r.to_day == day;
        if !self.report.as_ref().is_some_and(matches)
            && let Some(index) = self.recent_reports.iter().position(matches)
        {
            let cached = self.recent_reports.remove(index);
            self.replace_report(cached);
        }
        self.loading = !self.report.as_ref().is_some_and(matches);
        self.loading_since = (self.loading && self.report.is_some()).then(Instant::now);
        if self.jobs.send(Job::Load { query }).is_err() {
            self.loading = false;
            self.loading_since = None;
            self.error = Some("Background worker is not running.".to_string());
        }
    }

    fn replace_report(&mut self, report: Report) {
        if let Some(old) = self.report.replace(report)
            && !old.matches(&self.query())
        {
            if self.recent_reports.len() >= 12 {
                self.recent_reports.remove(0);
            }
            self.recent_reports.push(old);
        }
        self.loading_since = None;
        self.loading = false;
    }

    fn set_period(&mut self, days: u32) {
        if self.period == days {
            return;
        }
        self.period = days;
        self.reload();
    }

    fn set_filter_device(&mut self, device: Option<String>) {
        if self.filter_device != device {
            self.filter_device = device;
            self.reload();
        }
    }

    fn set_filter_agent(&mut self, agent: Option<String>) {
        if self.filter_agent != agent {
            self.filter_agent = agent;
            self.reload();
        }
    }

    fn start_scan(&mut self, full: bool) {
        if self.scanning {
            return;
        }
        match self.jobs.send(Job::Scan {
            query: self.query(),
            full,
        }) {
            Ok(()) => {
                self.scanning = true;
                self.error = None;
            }
            Err(_) => self.error = Some("Background worker is not running.".to_string()),
        }
    }

    fn send_sync(&mut self, action: SyncAction) {
        self.sync_busy = true;
        self.sync_error = None;
        if self
            .jobs
            .send(Job::Sync {
                action,
                query: self.query(),
            })
            .is_err()
        {
            self.sync_busy = false;
            self.sync_error = Some("Background worker is not running.".to_string());
        }
    }

    fn sync_create(&mut self) {
        if self.sync_busy {
            return;
        }
        let folder = self.sync_folder.text.trim().to_string();
        if folder.is_empty() {
            self.sync_error = Some("Enter the vault folder path first.".to_string());
            return;
        }
        self.send_sync(SyncAction::Create { folder });
    }

    fn sync_join(&mut self) {
        if self.sync_busy {
            return;
        }
        let folder = self.sync_folder.text.trim().to_string();
        let code = self.sync_code_input.text.trim().to_string();
        if folder.is_empty() {
            self.sync_error = Some("Enter the vault folder path first.".to_string());
            return;
        }
        if code.is_empty() {
            self.sync_error = Some("Paste the pairing code from your other computer.".to_string());
            return;
        }
        self.send_sync(SyncAction::Join { folder, code });
    }

    fn sync_host(&mut self) {
        if self.sync_busy {
            return;
        }
        self.send_sync(SyncAction::Host);
    }

    fn sync_join_direct(&mut self) {
        if self.sync_busy {
            return;
        }
        let code = self.sync_code_input.text.trim().to_string();
        if code.is_empty() {
            self.sync_error = Some("Paste the pairing code from the host computer.".to_string());
            return;
        }
        self.send_sync(SyncAction::JoinDirect { code });
    }

    fn sync_telegram_create(&mut self) {
        if self.sync_busy {
            return;
        }
        let token = self.sync_token.text.trim().to_string();
        let chat = self.sync_chat.text.trim().to_string();
        if token.is_empty() {
            self.sync_error = Some("Paste the bot token from @BotFather first.".to_string());
            return;
        }
        if chat.is_empty() {
            self.sync_error =
                Some("Right-click a channel post and paste its message link here.".to_string());
            return;
        }
        self.send_sync(SyncAction::TelegramCreate { token, chat });
    }

    fn sync_telegram_join(&mut self) {
        if self.sync_busy {
            return;
        }
        let code = self.sync_code_input.text.trim().to_string();
        if code.is_empty() {
            self.sync_error = Some("Paste the pairing code from the other computer.".to_string());
            return;
        }
        self.send_sync(SyncAction::TelegramJoin { code });
    }

    fn sync_run(&mut self) {
        if self.sync.is_none() || self.sync_busy {
            return;
        }
        self.send_sync(SyncAction::Run);
    }

    fn sync_leave(&mut self) {
        if self.sync_busy {
            return;
        }
        self.send_sync(SyncAction::Leave);
    }

    fn toggle_theme(&mut self) {
        self.theme = match self.theme {
            ThemeId::Widetok => ThemeId::Noir,
            ThemeId::Noir => ThemeId::Widetok,
        };
    }

    /// Moves worker messages into the UI state. Returns true when anything changed.
    fn drain(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.inbox.try_recv() {
                Ok(msg) => {
                    changed = true;
                    match msg {
                        Msg::Profile(device, result) => {
                            if device == self.profile.device {
                                self.profile.stats = Some(result);
                                self.profile.loading_since = None;
                            }
                        }
                        Msg::Loaded(rep) => {
                            if rep.matches(&self.query()) {
                                self.replace_report(*rep);
                                if self.tab == Tab::Profile {
                                    self.load_profile();
                                }
                                if self.tab == Tab::Sessions {
                                    self.request_sessions();
                                }
                                self.error = None;
                            }
                        }
                        Msg::Sessions {
                            query,
                            search,
                            page,
                            result,
                        } => {
                            if query == self.query()
                                && search == self.session_search.text.trim()
                                && page == self.session_page
                            {
                                match result {
                                    Ok(result) if page > 0 && result.rows.is_empty() => {
                                        self.load_sessions(0)
                                    }
                                    Ok(result) => self.session_results = Some(result),
                                    Err(err) => self.error = Some(err),
                                }
                            }
                        }
                        Msg::Allowances(result) => match result {
                            Ok(data) => {
                                let first = self.allowances.counters.is_empty()
                                    && !data.counters.is_empty();
                                self.allowances = data;
                                if first
                                    && self.allowance_cap.text.is_empty()
                                    && self.allowance_day.text == "1"
                                {
                                    self.select_plan(&self.allowance_agent.clone());
                                }
                            }
                            Err(e) => self.allowance_error = Some(e),
                        },
                        Msg::Scanned(info) => {
                            self.scanning = false;
                            if info.inserted > 0 {
                                self.recent_reports.clear();
                                self.profile.recent.clear();
                            }
                            self.scan = Some(info);
                        }
                        Msg::TelegramProgress(progress) => {
                            self.telegram_progress = Some(progress);
                            self.sync_error = None;
                        }
                        Msg::Synced(update) => {
                            self.telegram_progress = None;
                            let had = self.sync.is_some();
                            self.sync_busy = false;
                            self.sync = update.config;
                            if update
                                .outcome
                                .as_ref()
                                .is_some_and(|o| o.imported_records > 0)
                            {
                                self.recent_reports.clear();
                                self.profile.recent.clear();
                            }
                            if update.outcome.as_ref().is_some_and(|o| o.profile_changed) {
                                self.profile.pending_identity = true;
                            }
                            self.sync_last = update.outcome;
                            self.sync_error = update.error;
                            if !had && self.sync.is_some() {
                                self.show_code = true;
                                self.sync_code_input = TextEdit::default();
                                self.sync_folder = TextEdit::default();
                                self.sync_token = TextEdit::default();
                                self.sync_chat = TextEdit::default();
                            }
                            if had && self.sync.is_none() {
                                self.show_code = false;
                                self.sync_mode = SyncMode::Direct;
                                self.sync_last = None;
                                if self.filter_device.take().is_some() {
                                    self.reload();
                                }
                            }
                        }
                        Msg::Failed(e) => {
                            self.scanning = false;
                            self.loading = false;
                            self.loading_since = None;
                            self.error = Some(e);
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.scanning || self.loading || self.sync_busy {
                        self.sync_busy = false;
                        self.scanning = false;
                        self.loading = false;
                        self.loading_since = None;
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

fn noop_waker() -> Waker {
    Arc::new(|| {})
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
        return Some(Report {
            days,
            ..Report::default()
        });
    }
    Store::open(&db).ok()?.report(days).ok()
}

fn init() -> App {
    let (job_tx, job_rx) = mpsc::channel::<Job>();
    let (msg_tx, msg_rx) = mpsc::channel::<Msg>();
    let waker_slot: WakeSlot = Arc::new(Mutex::new(None));
    let headless = rune::is_headless();
    if !headless {
        let slot = Arc::clone(&waker_slot);
        let _ = std::thread::Builder::new()
            .name("wt-worker".to_string())
            .spawn(move || worker(job_rx, msg_tx, slot));
    }
    let theme = read_saved_theme();
    let marks = Marks::load(noop_waker());
    App {
        tab: Tab::Overview,
        period: 30,
        metric: Metric::Tokens,
        headline: Headline::Today,
        skill_sort: skills::Sort::Calls,
        filter_device: None,
        filter_agent: None,
        theme,
        saved_theme: theme,
        sidebar_open: true,
        report: headless.then(|| initial_report(30)).flatten(),
        scan: None,
        session_search: TextEdit::default(),
        session_page: 0,
        session_results: None,
        session_detail: None,
        profile: profile::Profile::load(&marks),
        allowances: Allowances::default(),
        allowance_agent: "codex".into(),
        allowance_day: TextEdit::new("1"),
        allowance_cap: TextEdit::default(),
        allowance_error: None,
        // Only the live window queues the startup scan.
        scanning: false,
        loading: false,
        loading_since: None,
        recent_reports: Vec::new(),
        error: None,
        jobs: job_tx,
        inbox: msg_rx,
        waker_slot,
        marks,
        sync: sync::load_config(),
        sync_busy: false,
        sync_last: None,
        telegram_progress: None,
        sync_error: None,
        sync_folder: TextEdit::default(),
        sync_code_input: TextEdit::default(),
        sync_token: TextEdit::default(),
        sync_chat: TextEdit::default(),
        show_code: false,
        sync_mode: SyncMode::Direct,
    }
}

/// Rasterized hourglass logo for the window, taskbar and Dock icon.
fn app_icon_png() -> Option<Vec<u8>> {
    const CANVAS: u32 = 512;
    // The macOS Dock expects a transparent border around the visible tile.
    let side = if cfg!(target_os = "macos") {
        416
    } else {
        CANVAS
    };
    let opts = rune::SvgRasterOptions::new(side);
    let (w, h, rgba) = rune::svg_rgba_with_options(marks::LOGO_SVG, &opts).ok()?;
    if w == CANVAS && h == CANVAS {
        return rune::encode_png_rgba8(w, h, &rgba).ok();
    }
    let mut padded = vec![0; (CANVAS * CANVAS * 4) as usize];
    let x = (CANVAS - w) / 2;
    let y = (CANVAS - h) / 2;
    for (row, pixels) in rgba.chunks_exact((w * 4) as usize).enumerate() {
        let offset = ((y as usize + row) * CANVAS as usize + x as usize) * 4;
        padded[offset..offset + pixels.len()].copy_from_slice(pixels);
    }
    rune::encode_png_rgba8(CANVAS, CANVAS, &padded).ok()
}

fn setup(s: &mut App, waker: Waker) {
    if let Ok(mut guard) = s.waker_slot.lock() {
        *guard = Some(waker);
    }
    if rune::is_headless() {
        return;
    }
    let autoscan = std::env::var_os("WIDETOK_NO_AUTOSCAN").is_none();
    if s.report.is_none() && (!autoscan || default_db_path().is_file()) {
        s.reload();
    }
    if autoscan {
        s.start_scan(false);
    }
}

fn poll(s: &mut App, _t: f64, tx: &mut Tx) -> bool {
    let mut changed = s.drain();
    changed |= s.profile.refresh_identity(&s.marks);
    changed |= loading::expire(&mut s.loading_since, tx);
    if loading::expire(&mut s.profile.loading_since, tx) {
        s.profile.stats = None;
        changed = true;
    }
    if s.theme != s.saved_theme {
        s.saved_theme = s.theme;
        save_theme(s.theme);
        changed = true;
    }
    changed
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
        date.format("%b %-d").to_string()
    }
}

fn weekday_short(day: &str) -> String {
    NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map(|d| d.format("%a").to_string())
        .unwrap_or_default()
}

fn today_key() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

/// "Nov 29 – Dec 28, 2026", collapsing shared month or year parts.
fn friendly_range(from: &str, to: &str) -> String {
    let (Ok(a), Ok(b)) = (
        NaiveDate::parse_from_str(from, "%Y-%m-%d"),
        NaiveDate::parse_from_str(to, "%Y-%m-%d"),
    ) else {
        return format!("{from} – {to}");
    };
    if a == b {
        return a.format("%b %-d, %Y").to_string();
    }
    if a.year() == b.year() {
        if a.month() == b.month() {
            format!(
                "{} – {}, {}",
                a.format("%b %-d"),
                b.format("%-d"),
                b.format("%Y")
            )
        } else {
            format!("{} – {}", a.format("%b %-d"), b.format("%b %-d, %Y"))
        }
    } else {
        format!("{} – {}", a.format("%b %-d, %Y"), b.format("%b %-d, %Y"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Headline {
    Today,
    Week,
    Month,
}

impl Headline {
    fn range(self, end: NaiveDate) -> (NaiveDate, NaiveDate) {
        let start = match self {
            Self::Today => end,
            Self::Week => end - chrono::Days::new(end.weekday().num_days_from_monday().into()),
            Self::Month => end.with_day(1).unwrap(),
        };
        let previous = match self {
            Self::Today => start - chrono::Days::new(1),
            Self::Week => start - chrono::Days::new(7),
            Self::Month => start - chrono::Months::new(1),
        };
        (start, previous)
    }

    fn totals(self, r: &Report, end: NaiveDate) -> (DayPoint, u64) {
        let (start, previous) = self.range(end);
        let mut current = DayPoint::default();
        let mut prev_tokens = 0;
        for day in &r.calendar {
            let Ok(date) = day.day.parse::<NaiveDate>() else {
                continue;
            };
            if date >= start && date <= end {
                current.tokens += day.tokens;
                current.cost_micros += day.cost_micros;
                current.calls += day.calls;
            } else if date >= previous && date < start {
                prev_tokens += day.tokens;
            }
        }
        (current, prev_tokens)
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
        "gemini-cli" => "Gemini CLI".to_string(),
        "qwen-cli" => "Qwen CLI".to_string(),
        "kimi-cli" => "Kimi CLI".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Unknown".to_string(),
            }
        }
    }
}

fn agent_tint(agent: &str, p: &Pal) -> Color {
    match agent {
        "opencode" => p.info,
        "codex" => p.positive,
        "omp" => p.violet,
        "pi" => p.warning,
        "zcode" => p.cyan,
        "claude-code" => p.negative,
        _ => p.text_secondary,
    }
}

fn kind_icon(kind: &str, p: &Pal) -> (&'static Icon, Color) {
    match kind {
        "mcp" => (&ic::PLUG, p.info),
        "skill" => (&ic::SKILL, p.positive),
        "shell" => (&ic::SHELL, p.warning),
        "subagent" => (&ic::SUBAGENT, p.violet),
        _ => (&ic::TOOL, p.text_secondary),
    }
}

fn tool_display(t: &ToolRow) -> String {
    match &t.server {
        Some(s) => format!("{s} / {}", t.name),
        None => t.name.clone(),
    }
}

fn tail(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        s.chars().skip(count - max).collect()
    }
}

// ---------------------------------------------------------------------------
// Type styles and shared surfaces
// ---------------------------------------------------------------------------

fn st_eyebrow() -> TextStyle {
    TextStyle::new(10.5, 600.0).tracking(1.3)
}

fn st_th() -> TextStyle {
    TextStyle::new(10.0, 600.0).tracking(1.0)
}

fn st_card_title() -> TextStyle {
    TextStyle::new(15.0, 600.0).tracking(-0.25)
}

fn st_caption() -> TextStyle {
    TextStyle::new(11.5, 400.0)
}

fn st_big() -> TextStyle {
    TextStyle::new(30.0, 700.0)
        .tracking(-1.0)
        .features("'tnum' 1")
}

fn st_hero() -> TextStyle {
    TextStyle::new(46.0, 700.0)
        .tracking(-1.8)
        .features("'tnum' 1")
}

fn st_name() -> TextStyle {
    TextStyle::new(13.0, 500.0).tracking(-0.1)
}

fn st_num() -> TextStyle {
    TextStyle::new(12.5, 500.0).features("'tnum' 1")
}

fn st_mono(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).mono().features("'tnum' 1")
}

fn dark_shadow(p: &Pal) -> Shadow {
    // Kept modest: every card's shadow is a blur pass while content scrolls.
    Shadow {
        x: 0.0,
        y: 10.0,
        blur: 20.0,
        spread: -10.0,
        color: p.shadow,
        inset: false,
    }
}

fn top_sheen(p: &Pal) -> Shadow {
    Shadow {
        x: 0.0,
        y: 1.0,
        blur: 0.0,
        spread: 0.0,
        color: p.text.alpha(0.06),
        inset: true,
    }
}

fn glow_shadow(color: Color, y: f32, blur: f32, spread: f32) -> Shadow {
    Shadow {
        x: 0.0,
        y,
        blur,
        spread,
        color,
        inset: false,
    }
}

/// Glass card base: deep fill, a soft corner spotlight in `tint`, top-lit rim and
/// resting elevation. Deliberately no motion or hover animation here: cards are
/// static surfaces, and animating them on pointer move repaints every blur pass.
fn glass(radius: f32, tint: Color, p: &Pal) -> El {
    col()
        .radius(radius)
        .fill(p.card_lo)
        .radial_gradient(
            [0.0, 0.0],
            560.0,
            [
                (0.0, tint.alpha(0.17)),
                (0.4, tint.alpha(0.05)),
                (1.0, tint.alpha(0.0)),
            ],
        )
        .border_gradient(1.0, p.border_hi.alpha(0.9), p.border_soft)
        .box_shadow(dark_shadow(p))
        .box_shadow(top_sheen(p))
}

fn card(key: &'static str, tint: Color, p: &Pal) -> El {
    glass(18.0, tint, p).key(key).padding(20.0).gap(14.0)
}

fn hairline(p: &Pal) -> El {
    el().w_full().h(1.0).fill(p.border_soft.alpha(0.75))
}

fn section_label(label: &str, p: &Pal) -> El {
    text(label)
        .font(st_eyebrow())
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
                .wrap(),
        )
}

fn empty_note(msg: &str, p: &Pal) -> El {
    text(msg).font(st_caption()).color(p.text_secondary).wrap()
}

fn pill(label: &str, color: Color) -> El {
    row()
        .h(20.0)
        .px(7.0)
        .center()
        .radius(6.0)
        .fill(color.alpha(0.14))
        .border(1.0, color.alpha(0.22))
        .child(
            text(label)
                .font(TextStyle::new(10.5, 600.0).features("'tnum' 1"))
                .color(color)
                .single_line(),
        )
}

fn icon_tile(icon: &'static Icon, tint: Color, size: f32) -> El {
    row()
        .size(size, size)
        .radius(size * 0.3)
        .center()
        .fill(tint.alpha(0.12))
        .linear_gradient(
            PI,
            [
                (0.0, tint.alpha(0.22)),
                (0.5, tint.alpha(0.08)),
                (1.0, tint.alpha(0.04)),
            ],
        )
        .border(1.0, tint.alpha(0.28))
        .child(svg_icon(icon, size * 0.54).color(tint))
}

fn img_el(img: &Image, size: f32) -> El {
    el().size(size, size)
        .pixels_fit(img.pixels(), SurfaceFit::Fit)
        .role("img")
}

/// Rounded tile holding an agent or provider mark; falls back to the initial.
fn mark_tile(img: Option<&Image>, label: &str, tint: Color, size: f32, p: &Pal) -> El {
    let mut tile = row()
        .size(size, size)
        .radius(size * 0.3)
        .center()
        .fill(p.card)
        .linear_gradient(PI, [(0.0, p.raised), (1.0, p.card_lo)])
        .border(1.0, p.border);
    match img {
        Some(im) => {
            let inset = (size * 0.2).max(3.0);
            tile = tile.child(img_el(im, size - inset * 2.0));
        }
        None => {
            let initial: String = label
                .chars()
                .find(|c| c.is_alphanumeric())
                .map(|c| c.to_ascii_uppercase().to_string())
                .unwrap_or_else(|| "?".to_string());
            tile = tile.child(
                text(initial)
                    .font(TextStyle::new((size * 0.42).max(10.0), 700.0))
                    .color(tint)
                    .single_line(),
            );
        }
    }
    tile
}

/// Horizontal meter that splits its flexible width by `share`.
fn flex_bar(share: f64, tint: Color, p: &Pal, h: f32) -> El {
    let s = share.clamp(0.0, 1.0) as f32;
    let r = h / 2.0;
    let mut track = row()
        .grow(1.0)
        .min_w(0.0)
        .h(h)
        .radius(r)
        .fill(p.track.alpha(0.9));
    if s > 0.0 {
        track = track.child(
            el().grow(s.max(0.008))
                .min_w(0.0)
                .h(h)
                .radius(r)
                .fill(tint)
                .linear_gradient(
                    FRAC_PI_2,
                    [
                        (0.0, tint.alpha(0.6)),
                        (0.55, tint),
                        (1.0, p.text.alpha(0.85)),
                    ],
                ),
        );
    }
    if s < 1.0 {
        track = track.child(el().grow((1.0 - s).max(0.001)).min_w(0.0).h(h));
    }
    track
}

fn vertical_bar(h: f32, top_r: f32, highlight: bool, empty: bool, p: &Pal) -> El {
    let mut b = el()
        .grow(1.0)
        .min_w(0.0)
        .h(h)
        .corners([top_r, top_r, 1.5, 1.5]);
    if empty {
        b = b.fill(p.track.alpha(0.85));
    } else if highlight {
        b = b
            .fill(p.primary)
            .linear_gradient(
                PI,
                [
                    (0.0, p.primary_hi),
                    (0.35, p.primary),
                    (1.0, p.primary_lo.alpha(0.9)),
                ],
            )
            .box_shadow(glow_shadow(p.glow.alpha(0.75), 0.0, 10.0, 0.0));
    } else {
        b = b.fill(p.bar).linear_gradient(
            PI,
            [
                (0.0, p.bar_hi.alpha(0.95)),
                (0.45, p.bar.alpha(0.9)),
                (1.0, p.bar_lo.alpha(0.75)),
            ],
        );
    }
    b
}

fn logo_el(s: &App, size: f32, p: &Pal) -> El {
    let e = el().size(size, size).radius(size * 0.26);
    let e = match s.marks.logo(s.theme) {
        Some(pixels) => e.pixels_fit(pixels, SurfaceFit::Fit),
        None => e
            .fill(p.primary)
            .center()
            .child(svg_icon(&ic::HOURGLASS, size * 0.6).color(p.on_primary)),
    };
    e.role("img")
        .label("Widetok logo")
        .box_shadow(glow_shadow(p.glow.alpha(0.45), 4.0, 12.0, -3.0))
}

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

fn nav_item(tab: Tab, active: bool, open: bool, p: &Pal) -> El {
    let mut item = row()
        .key(format!("nav-{}", tab.key()))
        .role("button")
        .label(tab.title())
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App, _: &mut Tx| s.select_tab(tab));
    if open {
        item = item
            .w_full()
            .h(38.0)
            .px(10.0)
            .gap(11.0)
            .items_center()
            .radius(11.0);
    } else {
        item = item.size(42.0, 42.0).center().radius(12.0);
    }
    let glyph = svg_icon(tab.icon(), if open { 17.0 } else { 18.0 }).color(if active {
        p.primary_hi
    } else {
        p.text_muted
    });
    if active {
        item = item
            .fill(p.accent_soft)
            .linear_gradient(
                FRAC_PI_2,
                [
                    (0.0, p.primary.alpha(0.24)),
                    (0.55, p.primary.alpha(0.05)),
                    (1.0, p.primary.alpha(0.0)),
                ],
            )
            .border(1.0, p.primary.alpha(0.34))
            .box_shadow(glow_shadow(p.glow.alpha(0.55), 6.0, 16.0, -8.0))
            .child(glyph);
        if open {
            item = item.child(
                text(tab.title())
                    .font(TextStyle::new(13.0, 600.0))
                    .color(p.text)
                    .single_line(),
            );
        }
    } else {
        item = item
            .fill(Color::TRANSPARENT)
            .border(1.0, Color::TRANSPARENT)
            .hover_fill(p.card.alpha(0.9))
            .hover_border(p.border_soft)
            .press_fill(p.raised)
            .press_scale(0.97)
            .child(glyph);
        if open {
            item = item.child(
                text(tab.title())
                    .font(TextStyle::new(13.0, 500.0))
                    .color(p.text_secondary)
                    .single_line(),
            );
        }
    }
    item
}

fn theme_card(id: ThemeId, current: ThemeId, p: &Pal) -> El {
    let active = id == current;
    let sw = id.pal();
    let preview = row()
        .w_full()
        .h(44.0)
        .radius(9.0)
        .fill(sw.bg)
        .border(1.0, sw.border)
        .items_center()
        .px(8.0)
        .gap(7.0)
        .child(
            el().size(11.0, 11.0)
                .radius(5.5)
                .fill(sw.primary)
                .box_shadow(glow_shadow(sw.glow.alpha(0.7), 0.0, 8.0, 0.0)),
        )
        .child(
            col()
                .gap(4.0)
                .min_w(0.0)
                .child(el().w(34.0).h(3.5).radius(1.75).fill(sw.text.alpha(0.88)))
                .child(
                    el().w(22.0)
                        .h(3.5)
                        .radius(1.75)
                        .fill(sw.text_muted.alpha(0.75)),
                ),
        );
    let mut c = col()
        .key(format!("theme-{}", id.as_str()))
        .role("button")
        .label(format!("{} theme", id.name()))
        .grow(1.0)
        .min_w(0.0)
        .padding(7.0)
        .gap(7.0)
        .radius(12.0)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App, _: &mut Tx| s.theme = id);
    if active {
        c = c
            .fill(p.accent_soft)
            .border(1.0, p.primary.alpha(0.6))
            .box_shadow(glow_shadow(p.glow.alpha(0.5), 6.0, 18.0, -6.0));
    } else {
        c = c
            .fill(p.card.alpha(0.7))
            .border(1.0, p.border_soft)
            .hover_fill(p.raised)
            .hover_border(p.border_hi)
            .press_scale(0.97);
    }
    let mut name_row = row().w_full().items_center().gap(5.0).px(2.0).child(
        text(id.name())
            .font(TextStyle::new(12.0, if active { 600.0 } else { 500.0 }))
            .color(if active { p.text } else { p.text_secondary })
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if active {
        name_row = name_row.child(
            row()
                .size(14.0, 14.0)
                .radius(7.0)
                .center()
                .fill(p.primary)
                .child(svg_icon(&ic::CHECK, 9.0).color(p.on_primary)),
        );
    }
    c.child(preview).child(name_row)
}

fn theme_cycle_button(p: &Pal) -> El {
    row()
        .key("theme-cycle")
        .role("button")
        .label("Switch theme")
        .size(42.0, 42.0)
        .center()
        .radius(12.0)
        .fill(p.card)
        .border(1.0, p.border_soft)
        .cursor(Cursor::Pointer)
        .hover_fill(p.raised)
        .hover_border(p.border_hi)
        .press_scale(0.95)
        .on_press(|s: &mut App, _: &mut Tx| s.toggle_theme())
        .child(svg_icon(&ic::PALETTE, 18.0).color(p.text_secondary))
}

fn sidebar_el(s: &App, p: &Pal, narrow: bool) -> El {
    let open = s.sidebar_open && !narrow;
    let width = if open { SIDEBAR_W } else { RAIL_W };
    let pad = if open { 16.0 } else { 12.0 };
    let mut bar = col()
        .key(if open { "sidebar" } else { "rail" })
        .w(width)
        .h_full()
        .padding(pad)
        .gap(0.0)
        .fill(p.surface)
        .linear_gradient(
            PI,
            [(0.0, p.bg_soft.alpha(0.9)), (0.4, p.surface), (1.0, p.bg)],
        );
    if !open {
        bar = bar.items_center();
    }
    if open {
        bar = bar
            .child(el().h(8.0))
            .child(row().w_full().px(10.0).child(section_label("WORKSPACE", p)))
            .child(el().h(10.0));
    } else {
        bar = bar.child(el().h(10.0));
    }
    let mut nav = col()
        .w_full()
        .gap(4.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default());
    if !open {
        nav = nav.items_center();
    }
    for tab in Tab::ALL {
        nav = nav.child(nav_item(tab, s.tab == tab, open, p));
    }
    bar = bar.child(nav).child(el().grow(1.0));
    if open {
        bar = bar
            .child(
                row()
                    .w_full()
                    .px(10.0)
                    .child(section_label("APPEARANCE", p)),
            )
            .child(el().h(9.0))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(theme_card(ThemeId::Widetok, s.theme, p))
                    .child(theme_card(ThemeId::Noir, s.theme, p)),
            );
    } else {
        bar = bar.child(theme_cycle_button(p));
    }
    bar
}

// ---------------------------------------------------------------------------
// Title bar (app-drawn window chrome + toolbar)
// ---------------------------------------------------------------------------

fn sidebar_toggle(open: bool, p: &Pal) -> El {
    row()
        .key("sidebar-toggle")
        .role("button")
        .label("Toggle sidebar")
        .size(34.0, 34.0)
        .center()
        .radius(10.0)
        .fill(Color::TRANSPARENT)
        .border(1.0, Color::TRANSPARENT)
        .cursor(Cursor::Pointer)
        .hover_fill(p.card)
        .hover_border(p.border_soft)
        .press_fill(p.raised)
        .press_scale(0.94)
        .on_press(|s: &mut App, _: &mut Tx| s.sidebar_open = !s.sidebar_open)
        .child(svg_icon(&ic::PANEL, 18.0).color(if open { p.text_secondary } else { p.primary_hi }))
}

fn period_label(days: u32) -> String {
    if days >= 365 {
        "1y".to_string()
    } else {
        format!("{days}d")
    }
}

fn period_name(days: u32) -> String {
    if days >= 365 {
        "Last year".to_string()
    } else {
        format!("Last {days} days")
    }
}

fn period_picker(current: u32, p: &Pal) -> El {
    let mut seg = row()
        .padding(3.0)
        .gap(2.0)
        .radius(12.0)
        .fill(p.card_lo.alpha(0.85))
        .border(1.0, p.border_soft)
        .box_shadow(glow_shadow(p.shadow.alpha(0.6), 2.0, 8.0, -2.0));
    for days in PERIODS {
        let active = days == current;
        let short = period_label(days);
        let mut b = row()
            .key(format!("period-{days}"))
            .role("button")
            .label(period_name(days))
            .h(30.0)
            .px(11.0)
            .center()
            .radius(9.0)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut App, _: &mut Tx| s.set_period(days));
        if active {
            b = b
                .fill(p.primary)
                .linear_gradient(
                    PI,
                    [(0.0, p.primary_hi), (0.45, p.primary), (1.0, p.primary_lo)],
                )
                .box_shadow(glow_shadow(p.glow.alpha(0.6), 4.0, 14.0, -4.0))
                .child(
                    text(short)
                        .font(TextStyle::new(12.0, 700.0).features("'tnum' 1"))
                        .color(p.on_primary)
                        .single_line(),
                );
        } else {
            b = b.hover_fill(p.card).press_scale(0.96).child(
                text(short)
                    .font(TextStyle::new(12.0, 500.0).features("'tnum' 1"))
                    .color(p.text_secondary)
                    .single_line(),
            );
        }
        seg = seg.child(b);
    }
    seg
}

fn filter_chip(
    key: String,
    label: String,
    active: bool,
    tone: Color,
    on_press: impl Fn(&mut App, &mut Tx) + 'static,
    p: &Pal,
) -> El {
    let mut b = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .h(26.0)
        .px(10.0)
        .center()
        .radius(8.0)
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            text(label)
                .font(TextStyle::new(11.5, if active { 600.0 } else { 500.0 }))
                .color(if active { p.text } else { p.text_secondary })
                .single_line(),
        );
    if active {
        b = b.fill(tone.alpha(0.15)).border(1.0, tone.alpha(0.5));
    } else {
        b = b
            .fill(Color::TRANSPARENT)
            .border(1.0, Color::TRANSPARENT)
            .hover_fill(p.card.alpha(0.7))
            .hover_border(p.border_soft)
            .press_scale(0.96);
    }
    b
}

/// Device + agent filter chips. Choices come from the period's facets so the
/// bar never lists a device or agent that has nothing to show.
fn filter_bar_el(s: &App, p: &Pal) -> El {
    // Keep filter choices available while the next report is loading.
    let report = s.report.as_ref();
    let agents: Vec<String> = report.map(|r| r.facets.agents.clone()).unwrap_or_default();
    let devices: Vec<DeviceInfo> = report.map(|r| r.facets.devices.clone()).unwrap_or_default();
    let label_style = || TextStyle::new(9.5, 600.0).tracking(1.1);

    let mut dev_group = row()
        .gap(4.0)
        .items_center()
        .flex_wrap()
        .grow(1.0)
        .min_w(0.0)
        .child(
            text("DEVICE")
                .font(label_style())
                .color(p.text_muted)
                .single_line()
                .mr(4.0),
        )
        .child(filter_chip(
            "filter-device-all".to_string(),
            "All devices".to_string(),
            s.filter_device.is_none(),
            p.primary,
            |s, _| s.set_filter_device(None),
            p,
        ));
    let mut seen_devices = HashSet::new();
    for d in devices.iter().take(5) {
        if !seen_devices.insert(d.device_id.clone()) {
            continue;
        }
        let id = d.device_id.clone();
        let active = s.filter_device.as_deref() == Some(id.as_str());
        let tone = if d.is_local { p.primary } else { p.positive };
        dev_group = dev_group.child(filter_chip(
            format!("filter-device-{}", d.device_id),
            d.name.clone(),
            active,
            tone,
            move |s, _| s.set_filter_device(Some(id.clone())),
            p,
        ));
    }
    if let Some(cur) = &s.filter_device
        && !seen_devices.contains(cur)
    {
        let id = cur.clone();
        dev_group = dev_group.child(filter_chip(
            "filter-device-selected".to_string(),
            "Selected device".to_string(),
            true,
            p.primary,
            move |s, _| s.set_filter_device(Some(id.clone())),
            p,
        ));
    }

    let mut agent_group = row()
        .gap(4.0)
        .items_center()
        .flex_wrap()
        .grow(1.0)
        .min_w(0.0)
        .child(
            text("AGENT")
                .font(label_style())
                .color(p.text_muted)
                .single_line()
                .mr(4.0),
        )
        .child(filter_chip(
            "filter-agent-all".to_string(),
            "All agents".to_string(),
            s.filter_agent.is_none(),
            p.violet,
            |s, _| s.set_filter_agent(None),
            p,
        ));
    let mut seen_agents = HashSet::new();
    for name in agents.iter().take(8) {
        if !seen_agents.insert(name.clone()) {
            continue;
        }
        let id = name.clone();
        let active = s.filter_agent.as_deref() == Some(id.as_str());
        agent_group = agent_group.child(filter_chip(
            format!("filter-agent-{name}"),
            agent_name(name),
            active,
            agent_tint(name, p),
            move |s, _| s.set_filter_agent(Some(id.clone())),
            p,
        ));
    }
    if let Some(cur) = &s.filter_agent
        && !seen_agents.contains(cur)
    {
        let id = cur.clone();
        agent_group = agent_group.child(filter_chip(
            "filter-agent-selected".to_string(),
            agent_name(cur),
            true,
            p.violet,
            move |s, _| s.set_filter_agent(Some(id.clone())),
            p,
        ));
    }

    col()
        .key("filter-bar")
        .w_full()
        .gap(0.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .px(24.0)
                .py(8.0)
                .gap(6.0)
                .items_center()
                .flex_wrap()
                .fill(p.surface.alpha(0.55))
                .child(dev_group)
                .child(el().w(1.0).h(16.0).fill(p.border).mx(6.0))
                .child(agent_group),
        )
        .child(hairline(p))
}

fn scan_button(s: &App, p: &Pal) -> El {
    let busy = s.scanning;
    let b = row()
        .key("scan-now")
        .role("button")
        .label("Scan now")
        .h(36.0)
        .px(14.0)
        .gap(8.0)
        .items_center()
        .radius(11.0)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut App, _: &mut Tx| s.start_scan(false));
    if busy {
        b.fill(p.raised)
            .border(1.0, p.border)
            .child(
                svg_icon(&ic::SCAN, 15.0)
                    .color(p.warning)
                    .looping(LoopSpec::rotation(1.1).essential(true)),
            )
            .child(
                text("Scanning")
                    .font(TextStyle::new(12.5, 600.0))
                    .color(p.text_secondary)
                    .single_line(),
            )
    } else {
        b.fill(p.primary)
            .linear_gradient(
                PI,
                [(0.0, p.primary_hi), (0.45, p.primary), (1.0, p.primary_lo)],
            )
            .border(1.0, p.primary_hi.alpha(0.45))
            .box_shadow(glow_shadow(p.glow.alpha(0.65), 6.0, 20.0, -4.0))
            .hover_brightness(1.08)
            .hover_scale(1.02)
            .press_scale(0.96)
            .child(svg_icon(&ic::SCAN, 15.0).color(p.on_primary))
            .child(
                text("Scan now")
                    .font(TextStyle::new(12.5, 700.0))
                    .color(p.on_primary)
                    .single_line(),
            )
    }
}

/// The Rune-drawn window titlebar: one integrated strip like OpenCode Infinite's
/// tab bar. The OS caption buttons are overlaid by Rune at the trailing edge
/// (Windows) or traffic lights at the leading edge (macOS), so the editable
/// content is padded clear of `leading`/`trailing`. The band drags the window.
fn titlebar_el(s: &App, p: &Pal, leading: f32, trailing: f32, narrow: bool) -> El {
    let current = s.report_current();
    let caption = match current {
        Some(r) => friendly_range(&r.from_day, &r.to_day),
        None => period_name(s.period),
    };
    let updated = s
        .scan
        .as_ref()
        .and_then(|info| info.completed_ms)
        .map(|ts| format!("Scanned {}", fmt_clock(ts)))
        .unwrap_or_default();
    let right = row().key("titlebar-actions").gap(12.0).items_center();
    let tab = row()
        .h(34.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(11.0)
        .fill(p.card)
        .linear_gradient(
            PI,
            [
                (0.0, p.raised.alpha(0.95)),
                (0.55, p.card.alpha(0.95)),
                (1.0, p.card_lo.alpha(0.95)),
            ],
        )
        .border(1.0, p.border)
        .box_shadow(glow_shadow(p.shadow.alpha(0.7), 3.0, 10.0, -3.0))
        .child(logo_el(s, 20.0, p))
        .child(
            text("Widetok")
                .font(TextStyle::new(13.0, 600.0).tracking(-0.2))
                .color(p.text)
                .single_line(),
        )
        .child(el().w(1.0).h(14.0).fill(p.border))
        .child(
            text(s.tab.title())
                .font(TextStyle::new(12.5, 500.0))
                .color(p.text_secondary)
                .single_line(),
        );
    let bar = row()
        .key("titlebar")
        .w_full()
        .h(BAR_H)
        .pl(leading)
        .pr(trailing)
        .gap(12.0)
        .items_center()
        .fill(p.surface)
        .linear_gradient(
            PI,
            [
                (0.0, p.bg_soft.alpha(0.95)),
                (0.5, p.surface),
                (1.0, p.surface),
            ],
        )
        .window_drag_thresholded()
        .child(if narrow {
            el().key("rail-spacer")
        } else {
            sidebar_toggle(s.sidebar_open, p)
        })
        .child(tab);
    let bar = if narrow || s.tab == Tab::Profile {
        bar
    } else {
        bar.child(
            text(caption)
                .key("period-caption")
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_secondary)
                .single_line(),
        )
    };
    bar.child(el().grow(1.0).min_w(0.0)).child(
        right
            .child(if updated.is_empty() {
                el()
            } else {
                text(updated)
                    .font(TextStyle::new(11.0, 450.0))
                    .color(p.text_muted)
                    .single_line()
            })
            .child(if matches!(s.tab, Tab::Profile | Tab::Allowances) {
                el()
            } else {
                period_picker(s.period, p)
            })
            .child(scan_button(s, p)),
    )
}

// ---------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Entry {
    name: String,
    mark_id: &'static str,
    fallback: &'static Icon,
    tint: Color,
    tokens: u64,
    cost_micros: i64,
    calls: u64,
    share: f64,
}

fn entries_agents(r: &Report, p: &Pal) -> Vec<Entry> {
    r.agents
        .iter()
        .map(|a| Entry {
            name: agent_name(&a.name),
            mark_id: marks::agent_mark(&a.name),
            fallback: &ic::AGENTS,
            tint: agent_tint(&a.name, p),
            tokens: a.tokens,
            cost_micros: a.cost_micros,
            calls: a.calls,
            share: a.share,
        })
        .collect()
}

fn entries_models(r: &Report, p: &Pal) -> Vec<Entry> {
    r.models
        .iter()
        .map(|a| Entry {
            name: a.name.clone(),
            mark_id: marks::model_mark(&a.name),
            fallback: &ic::MODELS,
            tint: p.primary,
            tokens: a.tokens,
            cost_micros: a.cost_micros,
            calls: a.calls,
            share: a.share,
        })
        .collect()
}

fn entries_projects(r: &Report, p: &Pal) -> Vec<Entry> {
    r.projects
        .iter()
        .map(|a| Entry {
            name: if a.name.is_empty() || a.name == "no project" {
                "No project".to_string()
            } else {
                a.name.clone()
            },
            mark_id: "",
            fallback: &ic::PROJECTS,
            tint: p.cyan,
            tokens: a.tokens,
            cost_micros: a.cost_micros,
            calls: a.calls,
            share: a.share,
        })
        .collect()
}

fn entries_devices(r: &Report, p: &Pal) -> Vec<Entry> {
    let palette = [p.positive, p.violet, p.cyan, p.warning];
    let mut entries: Vec<_> = r
        .facets
        .devices
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let usage = r.devices.iter().find(|row| row.device_id == d.device_id);
            Entry {
                name: format!("{} · {}", d.name, d.platform),
                mark_id: "",
                fallback: &ic::DEVICES,
                tint: if d.is_local {
                    p.primary
                } else {
                    palette[i % palette.len()]
                },
                tokens: usage.map_or(0, |row| row.tokens),
                cost_micros: usage.map_or(0, |row| row.cost_micros),
                calls: usage.map_or(0, |row| row.calls),
                share: usage.map_or(0.0, |row| row.share),
            }
        })
        .collect();
    entries.sort_by_key(|row| std::cmp::Reverse(row.tokens));
    entries
}

fn today_hero(r: &Report, period: Headline, p: &Pal, narrow: bool) -> El {
    let end = r
        .to_day
        .parse::<NaiveDate>()
        .unwrap_or_else(|_| Local::now().date_naive());
    let today_name = end.to_string();
    let (start, _) = period.range(end);
    let (today, prev_tokens) = period.totals(r, end);
    let (dt, dc) = delta_chip(delta(today.tokens as f64, prev_tokens as f64), false, p);
    let mut choices = row().items_center().gap(4.0).flex_wrap().child(
        el().size(6.0, 6.0)
            .radius(3.0)
            .fill(p.primary_hi)
            .box_shadow(glow_shadow(p.glow.alpha(0.8), 0.0, 8.0, 1.0)),
    );
    for (key, label, range) in [
        ("today", "Today", Headline::Today),
        ("week", "This week", Headline::Week),
        ("month", "This month", Headline::Month),
    ] {
        choices = choices.child(filter_chip(
            format!("headline-{key}"),
            label.into(),
            period == range,
            p.primary,
            move |s, _| s.headline = range,
            p,
        ));
    }
    let comparison = match period {
        Headline::Today => "vs yesterday",
        Headline::Week => "vs last week",
        Headline::Month => "vs last month",
    };
    let left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(9.0)
        .child(choices)
        .child(
            row()
                .items_end()
                .flex_wrap()
                .gap(10.0)
                .child(
                    text(fmt_tokens(today.tokens))
                        .font(st_hero())
                        .text_gradient(Gradient::linear(
                            PI,
                            [(0.0, p.text), (0.55, p.text), (1.0, p.primary_hi)],
                        ))
                        .single_line(),
                )
                .child(
                    text("tokens")
                        .font(TextStyle::new(13.0, 500.0))
                        .color(p.text_secondary)
                        .mb(8.0)
                        .single_line(),
                )
                .child(
                    row()
                        .h(24.0)
                        .px(8.0)
                        .center()
                        .radius(7.0)
                        .fill(p.bg.alpha(0.55))
                        .border(1.0, p.border_soft)
                        .mb(7.0)
                        .child(
                            text(fmt_int(today.tokens))
                                .font(st_mono(11.0, 500.0))
                                .color(p.text_secondary)
                                .single_line(),
                        ),
                ),
        )
        .child(
            row()
                .items_center()
                .flex_wrap()
                .gap(8.0)
                .child(pill(&dt, dc))
                .child(
                    text(comparison)
                        .font(st_caption())
                        .color(p.text_muted)
                        .single_line(),
                )
                .child(
                    el().size(3.0, 3.0)
                        .radius(1.5)
                        .fill(p.text_muted.alpha(0.6)),
                )
                .child(
                    text(fmt_usd(today.cost_micros))
                        .font(TextStyle::new(12.5, 600.0).features("'tnum' 1"))
                        .color(p.text)
                        .single_line(),
                )
                .child(
                    el().size(3.0, 3.0)
                        .radius(1.5)
                        .fill(p.text_muted.alpha(0.6)),
                )
                .child(
                    text(format!("{} calls", fmt_int(today.calls)))
                        .font(TextStyle::new(12.5, 500.0).features("'tnum' 1"))
                        .color(p.text_secondary)
                        .single_line(),
                ),
        );

    let first = if period == Headline::Today {
        end - chrono::Days::new(6)
    } else {
        start
    };
    let from = first.to_string();
    let tail: Vec<&DayPoint> = r
        .calendar
        .iter()
        .filter(|d| d.day >= from && d.day <= today_name)
        .collect();
    let max = tail.iter().map(|d| d.tokens).max().unwrap_or(0) as f32;
    let gap = if tail.len() > 12 { 2.0 } else { 5.0 };
    let mut bars = row().w_full().h(62.0).gap(gap).items_end();
    for d in &tail {
        let is_today = d.day == today_name;
        let frac = if max > 0.0 {
            (d.tokens as f32 / max).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let h = if d.tokens > 0 { 7.0 + frac * 49.0 } else { 4.0 };
        let bar = if d.tokens == 0 {
            el().grow(1.0)
                .min_w(0.0)
                .h(h)
                .corners([5.0, 5.0, 2.0, 2.0])
                .fill(p.track.alpha(0.85))
        } else if is_today {
            el().grow(1.0)
                .min_w(0.0)
                .h(h)
                .corners([5.0, 5.0, 2.0, 2.0])
                .fill(p.primary)
                .linear_gradient(
                    PI,
                    [(0.0, p.primary_hi), (0.5, p.primary), (1.0, p.primary_lo)],
                )
                .box_shadow(glow_shadow(p.glow.alpha(0.7), 0.0, 8.0, 0.0))
        } else {
            el().grow(1.0)
                .min_w(0.0)
                .h(h)
                .corners([5.0, 5.0, 2.0, 2.0])
                .fill(p.track)
                .linear_gradient(
                    PI,
                    [(0.0, p.primary.alpha(0.8)), (1.0, p.primary.alpha(0.18))],
                )
        };
        bars = bars.child(bar.help(format!("{} · {} tokens", d.day, fmt_int(d.tokens))));
    }
    let mut labels = row().w_full().gap(gap);
    for (i, d) in tail.iter().enumerate() {
        let label = if period == Headline::Month {
            if i == 0 || (i + 1) % 5 == 0 {
                (i + 1).to_string()
            } else {
                String::new()
            }
        } else {
            weekday_short(&d.day)
        };
        let is_today = d.day == today_name;
        labels = labels.child(
            row().grow(1.0).min_w(0.0).justify_center().child(
                text(label)
                    .font(TextStyle::new(9.5, if is_today { 600.0 } else { 500.0 }).tracking(0.3))
                    .color(if is_today { p.primary_hi } else { p.text_muted })
                    .single_line(),
            ),
        );
    }
    let days_total: u64 = tail.iter().map(|d| d.tokens).sum();
    let mut right = if narrow {
        col().w_full()
    } else {
        col().w(236.0)
    };
    right = right
        .gap(8.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    text(friendly_range(&from, &today_name))
                        .font(st_caption())
                        .color(p.text_secondary)
                        .single_line(),
                )
                .child(
                    text(fmt_tokens(days_total))
                        .font(st_mono(10.5, 500.0))
                        .color(p.text_secondary)
                        .single_line(),
                ),
        )
        .child(bars)
        .child(labels);

    glass(20.0, p.primary, p)
        .key("stat-today")
        .w_full()
        .padding(24.0)
        .gap(0.0)
        .radial_gradient(
            [0.16, 0.3],
            [640.0, 300.0],
            [
                (0.0, p.primary.alpha(0.30)),
                (0.42, p.primary.alpha(0.09)),
                (1.0, p.primary.alpha(0.0)),
            ],
        )
        .border_gradient(1.0, p.primary_hi.alpha(0.55), p.border_soft)
        .box_shadow(glow_shadow(p.glow.alpha(0.42), 10.0, 30.0, -10.0))
        .child(if narrow {
            col().w_full().gap(18.0).child(left).child(right)
        } else {
            row()
                .w_full()
                .items_center()
                .gap(24.0)
                .child(left)
                .child(right)
        })
}

#[allow(clippy::too_many_arguments)]
fn stat_tile(
    key: &'static str,
    label: &str,
    value: &str,
    chip: &str,
    chip_color: Color,
    hint: &str,
    icon: &'static Icon,
    tint: Color,
    p: &Pal,
) -> El {
    glass(16.0, tint, p)
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .padding(16.0)
        .gap(9.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(icon_tile(icon, tint, 24.0))
                        .child(
                            text(label)
                                .font(st_eyebrow())
                                .color(p.text_secondary)
                                .single_line(),
                        ),
                )
                .child(pill(chip, chip_color)),
        )
        .child(
            text(value)
                .font(st_big())
                .text_gradient(Gradient::linear(
                    PI,
                    [(0.0, p.text), (0.6, p.text), (1.0, tint.alpha(0.9))],
                ))
                .single_line(),
        )
        .child(
            text(hint)
                .font(st_caption())
                .color(p.text_muted)
                .single_line(),
        )
}

fn stat_row(r: &Report, p: &Pal, narrow: bool) -> El {
    let t = &r.totals;
    let prev = &r.prev;
    let days = r.days;
    let hint = format!("vs prev {days}d");
    let (tok_t, tok_c) = delta_chip(delta(t.tokens as f64, prev.tokens as f64), false, p);
    let (cost_t, cost_c) = if t.unpriced_calls > 0 {
        (format!("{} unpriced", fmt_int(t.unpriced_calls)), p.warning)
    } else {
        delta_chip(
            delta(t.cost_micros as f64, prev.cost_micros as f64),
            true,
            p,
        )
    };
    let (call_t, call_c) = delta_chip(delta(t.calls as f64, prev.calls as f64), false, p);
    let active_pct = if days > 0 {
        (t.active_days * 100 / u64::from(days)).min(100)
    } else {
        0
    };
    let tiles = [
        stat_tile(
            "stat-tokens",
            "TOKENS",
            &fmt_tokens(t.tokens),
            &tok_t,
            tok_c,
            &hint,
            &ic::TOKENS,
            p.primary,
            p,
        ),
        stat_tile(
            "stat-cost",
            "COST",
            &fmt_usd(t.cost_micros),
            &cost_t,
            cost_c,
            if t.unpriced_calls > 0 {
                "Known costs only"
            } else {
                &hint
            },
            &ic::COST,
            p.violet,
            p,
        ),
        stat_tile(
            "stat-calls",
            "API CALLS",
            &fmt_int(t.calls),
            &call_t,
            call_c,
            &hint,
            &ic::CALLS,
            p.cyan,
            p,
        ),
        stat_tile(
            "stat-days",
            "ACTIVE DAYS",
            &format!("{}", t.active_days),
            &format!("{active_pct}%"),
            p.positive,
            &format!("of {days} days"),
            &ic::DAYS,
            p.positive,
            p,
        ),
    ];
    if narrow {
        let mut grid = col().w_full().gap(12.0);
        let mut iter = tiles.into_iter();
        while let (Some(a), Some(b)) = (iter.next(), iter.next()) {
            grid = grid.child(row().w_full().gap(12.0).items_stretch().child(a).child(b));
        }
        grid
    } else {
        let mut tiles_row = row().w_full().gap(14.0).items_stretch();
        for tile in tiles {
            tiles_row = tiles_row.child(tile);
        }
        tiles_row
    }
}

fn metric_toggle(cur: Metric, p: &Pal) -> El {
    let mut seg = row()
        .padding(3.0)
        .gap(2.0)
        .radius(10.0)
        .fill(p.bg.alpha(0.65))
        .border(1.0, p.border_soft);
    for m in [Metric::Tokens, Metric::Cost] {
        let active = m == cur;
        let label = text(m.label())
            .font(TextStyle::new(11.5, if active { 600.0 } else { 500.0 }))
            .color(if active { p.text } else { p.text_secondary })
            .single_line();
        let mut b = row()
            .key(m.key())
            .role("button")
            .label(m.label())
            .h(26.0)
            .px(11.0)
            .center()
            .radius(8.0)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut App, _: &mut Tx| s.metric = m)
            .child(label);
        if active {
            b = b
                .fill(p.card)
                .linear_gradient(PI, [(0.0, p.raised), (1.0, p.card)])
                .border(1.0, p.border_hi.alpha(0.8));
        } else {
            b = b
                .fill(Color::TRANSPARENT)
                .hover_fill(p.card.alpha(0.6))
                .press_scale(0.96);
        }
        seg = seg.child(b);
    }
    seg
}

/// Chart series: daily points for up to ~4 months, weekly buckets for a year so
/// the chart stays readable instead of squeezing 365 slivers into one card.
fn chart_points(r: &Report) -> Vec<DayPoint> {
    if r.days <= 120 || r.daily.is_empty() {
        return r.daily.clone();
    }
    let buckets = 53usize;
    let chunk = r.daily.len().div_ceil(buckets).max(1);
    r.daily
        .chunks(chunk)
        .map(|days| {
            let mut point = DayPoint {
                day: days.last().map(|d| d.day.clone()).unwrap_or_default(),
                ..DayPoint::default()
            };
            for d in days {
                point.tokens += d.tokens;
                point.cost_micros += d.cost_micros;
                point.calls += d.calls;
            }
            point
        })
        .collect()
}

fn daily_card(r: &Report, s: &App, p: &Pal) -> El {
    let metric = s.metric;
    let today = today_key();
    let points = chart_points(r);
    let weekly = r.days > 120;
    let vals: Vec<f32> = points
        .iter()
        .map(|d| match metric {
            Metric::Tokens => d.tokens as f32,
            Metric::Cost => d.cost_micros as f32 / 1e6,
        })
        .collect();
    let max = vals.iter().cloned().fold(0.0f32, f32::max);
    let n = vals.len();
    let (bar_gap, top_r) = match n {
        0..=7 => (10.0, 6.0),
        8..=30 => (3.0, 4.0),
        _ => (1.8, 2.5),
    };
    let mut bars = row()
        .w_full()
        .h(184.0)
        .gap(bar_gap)
        .items_end()
        .radial_gradient(
            [0.5, 1.08],
            [460.0, 190.0],
            [
                (0.0, p.primary.alpha(0.18)),
                (0.5, p.primary.alpha(0.05)),
                (1.0, p.primary.alpha(0.0)),
            ],
        );
    for (i, v) in vals.iter().enumerate() {
        let is_today = points.get(i).map(|d| d.day == today).unwrap_or(false);
        let frac = if max > 0.0 {
            (v / max).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let h = if *v > 0.0 { 8.0 + frac * 168.0 } else { 3.0 };
        let bar = vertical_bar(h, top_r, is_today, *v <= 0.0, p);
        bars = bars.child(
            row()
                .key(format!("dbar-{i}"))
                .grow(1.0)
                .min_w(0.0)
                .h(184.0)
                .items_end()
                .child(bar),
        );
    }

    // Sparse axis labels: every day for a week, ~6 evenly spaced dates otherwise.
    let picks: Vec<usize> = if n <= 7 {
        (0..n).collect()
    } else {
        let k = 5usize;
        let mut picks: Vec<usize> = (0..=k).map(|j| ((n - 1) * j + k / 2) / k).collect();
        picks.sort_unstable();
        picks.dedup();
        picks
    };
    let mut axis = row().w_full().justify_between();
    for i in picks {
        if let Some(d) = points.get(i) {
            let is_today = d.day == today;
            axis = axis.child(
                text(if r.days > 120 {
                    NaiveDate::parse_from_str(&d.day, "%Y-%m-%d")
                        .map(|date| date.format("%b %-d").to_string())
                        .unwrap_or_else(|_| d.day.clone())
                } else {
                    day_label(&d.day, r.days)
                })
                .font(TextStyle::new(9.5, if is_today { 600.0 } else { 500.0 }).tracking(0.2))
                .color(if is_today { p.primary_hi } else { p.text_muted })
                .single_line(),
            );
        }
    }

    card("daily-card", p.primary, p)
        .grow(1.9)
        .min_w(0.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_start()
                .justify_between()
                .child(card_header(
                    "Daily usage",
                    match (weekly, metric) {
                        (false, Metric::Tokens) => "Tokens processed per day",
                        (false, Metric::Cost) => "Spend per day in USD",
                        (true, Metric::Tokens) => "Tokens processed per week",
                        (true, Metric::Cost) => "Spend per week in USD",
                    },
                    p,
                ))
                .child(metric_toggle(metric, p)),
        )
        .child(
            col()
                .key("chart-daily")
                .w_full()
                .gap(8.0)
                .child(bars)
                .child(hairline(p))
                .child(axis),
        )
}

fn agent_split_card(r: &Report, s: &App, p: &Pal) -> El {
    let mut c = card("agents-card", p.violet, p)
        .grow(1.0)
        .min_w(296.0)
        .gap(13.0)
        .child(card_header("By agent", "Share of processed tokens", p));
    if r.agents.is_empty() {
        return c.child(empty_note("No agent activity in this period.", p));
    }
    let mut list = col().key("chart-agents").w_full().gap(13.0);
    for e in entries_agents(r, p).iter().take(7) {
        let img = s.marks.get(e.mark_id);
        list = list.child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(9.0)
                        .child(mark_tile(img, &e.name, e.tint, 28.0, p))
                        .child(
                            text(e.name.clone())
                                .font(st_name())
                                .color(p.text)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(
                            text(format!("{:.0}%", e.share * 100.0))
                                .font(st_mono(11.0, 500.0))
                                .color(e.tint)
                                .w(36.0)
                                .align(Align::End)
                                .single_line(),
                        )
                        .child(
                            text(fmt_tokens(e.tokens))
                                .font(st_num())
                                .color(p.text_secondary)
                                .w(62.0)
                                .align(Align::End)
                                .single_line(),
                        ),
                )
                .child(flex_bar(e.share, e.tint, p, 5.0)),
        );
    }
    c = c.child(list);
    let paid: Vec<&Row> = r.agents.iter().filter(|a| a.cost_micros > 0).collect();
    if !paid.is_empty() {
        let mut bills = row().w_full().gap(6.0).items_center().flex_wrap();
        for a in paid.iter().take(3) {
            let tint = agent_tint(&a.name, p);
            bills = bills.child(
                row()
                    .h(24.0)
                    .px(8.0)
                    .gap(6.0)
                    .items_center()
                    .radius(8.0)
                    .fill(tint.alpha(0.10))
                    .border(1.0, tint.alpha(0.22))
                    .child(el().size(5.0, 5.0).radius(2.5).fill(tint))
                    .child(
                        text(format!(
                            "{} {}",
                            agent_name(&a.name),
                            fmt_usd(a.cost_micros)
                        ))
                        .font(TextStyle::new(11.0, 600.0).features("'tnum' 1"))
                        .color(p.text)
                        .single_line(),
                    ),
            );
        }
        if paid.len() > 3 {
            bills = bills.child(
                text(format!("+{} more", paid.len() - 3))
                    .font(st_caption())
                    .color(p.text_muted)
                    .single_line(),
            );
        }
        c = c.child(hairline(p)).child(
            col()
                .w_full()
                .gap(7.0)
                .child(section_label("BILLABLE", p))
                .child(bills),
        );
    }
    c
}

fn th(label: &str, w: Option<f32>, grow: bool, end: bool, p: &Pal) -> El {
    let mut t = text(label).font(st_th()).color(p.text_muted).single_line();
    if let Some(w) = w {
        t = t.w(w);
        if end {
            t = t.align(Align::End);
        }
    }
    if grow {
        t = t.grow(1.0).min_w(0.0);
    }
    t
}

fn small_tile(s: &App, e: &Entry, size: f32, p: &Pal) -> El {
    match s.marks.get(e.mark_id) {
        Some(im) => mark_tile(Some(im), &e.name, e.tint, size, p),
        None => icon_tile(e.fallback, e.tint, size),
    }
}

fn breakdown_card(
    key: &'static str,
    title: &str,
    subtitle: &str,
    rows: &[Entry],
    s: &App,
    p: &Pal,
) -> El {
    let mut c = card(key, p.primary, p)
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .child(card_header(title, subtitle, p));
    if rows.is_empty() {
        return c.child(empty_note("No data in this period.", p));
    }
    for (i, e) in rows.iter().take(6).enumerate() {
        let mut line = row().w_full().items_center().gap(9.0).child(
            text(format!("{:02}", i + 1))
                .font(st_mono(10.0, 500.0))
                .color(if i == 0 { e.tint } else { p.text_muted })
                .w(18.0)
                .single_line(),
        );
        let tile = if e.mark_id.is_empty() {
            icon_tile(e.fallback, p.text_muted, 22.0)
        } else {
            match s.marks.get(e.mark_id) {
                Some(im) => mark_tile(Some(im), &e.name, e.tint, 22.0, p),
                None => mark_tile(None, &e.name, e.tint, 22.0, p),
            }
        };
        line = line
            .child(tile)
            .child(
                text(e.name.clone())
                    .font(st_name())
                    .color(p.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .child(
                text(fmt_tokens(e.tokens))
                    .font(st_num())
                    .color(p.text_secondary)
                    .single_line(),
            )
            .child(
                text(fmt_usd(e.cost_micros))
                    .font(st_num())
                    .color(if e.cost_micros > 0 {
                        p.text
                    } else {
                        p.text_muted
                    })
                    .w(72.0)
                    .align(Align::End)
                    .single_line(),
            );
        c = c.child(
            col()
                .w_full()
                .gap(6.0)
                .child(line)
                .child(flex_bar(e.share, e.tint, p, 4.0)),
        );
    }
    if rows.len() > 6 {
        c = c.child(
            text(format!("+{} more in the full list", rows.len() - 6))
                .font(st_caption())
                .color(p.text_muted)
                .single_line(),
        );
    }
    c
}

fn tools_table(
    tools: &[ToolRow],
    full: bool,
    key: &'static str,
    header_card: Option<(&str, &str)>,
    p: &Pal,
) -> El {
    let mut c = match header_card {
        Some((title, subtitle)) => card(key, p.warning, p)
            .gap(12.0)
            .child(card_header(title, subtitle, p)),
        None => card(key, p.warning, p).gap(0.0),
    };
    // Column header.
    let mut head = row()
        .w_full()
        .h(26.0)
        .gap(10.0)
        .items_center()
        .child(el().w(26.0));
    if full {
        head = head.child(
            text("KIND")
                .font(st_th())
                .color(p.text_muted)
                .single_line()
                .w(70.0)
                .align(Align::Center),
        );
    }
    head = head.child(th("TOOL", None, true, false, p)).child(th(
        "CALLS",
        Some(if full { 56.0 } else { 46.0 }),
        false,
        true,
        p,
    ));
    if full {
        head = head.child(th("TURNS", Some(56.0), false, true, p));
    }
    head = head.child(th(
        "TURN COST",
        Some(if full { 88.0 } else { 72.0 }),
        false,
        true,
        p,
    ));
    c = c.child(head).child(hairline(p));
    for t in tools {
        let (icon, kc) = kind_icon(&t.kind, p);
        let mut r = row()
            .w_full()
            .h(46.0)
            .gap(10.0)
            .items_center()
            .child(icon_tile(icon, kc, 26.0));
        if full {
            r = r.child(
                row().w(70.0).justify_center().child(
                    row()
                        .h(22.0)
                        .px(8.0)
                        .center()
                        .radius(6.0)
                        .fill(kc.alpha(0.12))
                        .border(1.0, kc.alpha(0.25))
                        .child(
                            text(t.kind.to_uppercase())
                                .font(TextStyle::new(9.5, 700.0).tracking(0.9))
                                .color(kc)
                                .single_line(),
                        ),
                ),
            );
        }
        let sub = match (&t.server, full) {
            (Some(server), _) => format!("{} · {}", t.kind, server),
            (None, true) => "Local tool".to_string(),
            (None, false) => t.kind.clone(),
        };
        r = r
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(tool_display(t))
                            .font(st_name())
                            .color(p.text)
                            .truncate(),
                    )
                    .child(
                        text(sub)
                            .font(TextStyle::new(10.5, 400.0))
                            .color(p.text_muted)
                            .truncate(),
                    ),
            )
            .child(
                text(fmt_int(t.calls))
                    .font(st_num())
                    .color(p.text_secondary)
                    .w(if full { 56.0 } else { 46.0 })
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
        r = r.child(
            text(fmt_usd(t.cost_micros))
                .font(st_num())
                .color(if t.cost_micros > 0 {
                    p.text
                } else {
                    p.text_muted
                })
                .w(if full { 88.0 } else { 72.0 })
                .align(Align::End),
        );
        c = c.child(r).child(hairline(p));
    }
    if tools.is_empty() {
        c = c.child(
            text("No tool calls recorded in this period.")
                .font(st_caption())
                .color(p.text_secondary),
        );
    }
    c.child(
        text("Turn cost counts the full cost of every turn that used the tool; rows overlap.")
            .font(st_caption())
            .color(p.text_muted)
            .wrap(),
    )
}

fn tools_card(r: &Report, full: bool, key: &'static str, p: &Pal) -> El {
    let header = if full {
        None
    } else {
        Some(("Tool attribution", "What the tokens were spent on"))
    };
    tools_table(&r.tools, full, key, header, p)
}

fn sessions_card(r: &Report, s: &App, p: &Pal) -> El {
    let mut c = card("sessions-card", p.primary, p)
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .child(card_header("Recent sessions", "Latest activity first", p));
    if r.sessions.is_empty() {
        return c.child(empty_note("No sessions in this period.", p));
    }
    for (i, ses) in r.sessions.iter().take(6).enumerate() {
        if i > 0 {
            c = c.child(hairline(p));
        }
        let tint = agent_tint(&ses.agent, p);
        let name = agent_name(&ses.agent);
        let project = if ses.project.is_empty() {
            "No project".to_string()
        } else {
            ses.project.clone()
        };
        let meta = format!(
            "{} · {} · {} · {}",
            name,
            if ses.device.is_empty() {
                "unknown device"
            } else {
                &ses.device
            },
            if ses.model.is_empty() {
                "unknown"
            } else {
                &ses.model
            },
            fmt_when(ses.ts_ms)
        );
        c = c.child(
            row()
                .w_full()
                .py(6.0)
                .gap(10.0)
                .items_center()
                .child(mark_tile(s.marks.agent(&ses.agent), &name, tint, 28.0, p))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(project).font(st_name()).color(p.text).truncate())
                        .child(
                            text(meta)
                                .font(TextStyle::new(10.5, 400.0))
                                .color(p.text_secondary)
                                .truncate(),
                        ),
                )
                .child(
                    col()
                        .items_end()
                        .gap(2.0)
                        .child(
                            text(fmt_usd(ses.cost_micros))
                                .font(st_num())
                                .color(if ses.cost_micros > 0 {
                                    p.text
                                } else {
                                    p.text_muted
                                })
                                .single_line(),
                        )
                        .child(
                            text(fmt_tokens(ses.tokens))
                                .font(st_mono(10.5, 500.0))
                                .color(p.text_muted)
                                .single_line(),
                        ),
                ),
        );
    }
    c.child(hairline(p)).child(
        row()
            .key("sessions-all")
            .role("button")
            .label("View all sessions")
            .w_full()
            .h(32.0)
            .px(8.0)
            .items_center()
            .justify_between()
            .radius(8.0)
            .cursor(Cursor::Pointer)
            .hover_fill(p.card.alpha(0.8))
            .press_scale(0.98)
            .on_press(|s: &mut App, _: &mut Tx| s.select_tab(Tab::Sessions))
            .child(
                text(match r.session_count {
                    n if n > 6 => format!("All {n} sessions"),
                    _ => "All sessions".to_string(),
                })
                .font(TextStyle::new(12.0, 600.0))
                .color(p.primary_hi)
                .single_line(),
            )
            .child(svg_icon(&ic::CHEVRON_RIGHT, 13.0).color(p.primary_hi)),
    )
}

/// Per-device mini cards; clicking one filters every panel to that device.
fn devices_strip(r: &Report, p: &Pal) -> El {
    let palette = [p.positive, p.violet, p.cyan, p.warning];
    let mut strip = row()
        .key("devices-strip")
        .w_full()
        .gap(14.0)
        .items_stretch()
        .flex_wrap();
    for (i, d) in r.devices.iter().take(4).enumerate() {
        let tint = if d.is_local {
            p.primary
        } else {
            palette[i % palette.len()]
        };
        let id = d.device_id.clone();
        let name = d.name.clone();
        let sub = format!("{} · {} calls", d.platform, fmt_int(d.calls));
        strip = strip.child(
            glass(16.0, tint, p)
                .key(format!("device-card-{}", d.device_id))
                .role("button")
                .label(format!("Filter by {name}"))
                .grow(1.0)
                .min_w(260.0)
                .padding(14.0)
                .gap(10.0)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App, _: &mut Tx| {
                    let next = if s.filter_device.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id.clone())
                    };
                    s.set_filter_device(next);
                })
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(10.0)
                        .child(icon_tile(&ic::DEVICES, tint, 32.0))
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(2.0)
                                .child(
                                    text(name)
                                        .font(st_name())
                                        .color(p.text)
                                        .single_line()
                                        .truncate(),
                                )
                                .child(
                                    text(sub)
                                        .font(TextStyle::new(10.5, 400.0))
                                        .color(p.text_muted)
                                        .single_line()
                                        .truncate(),
                                ),
                        )
                        .child(
                            col()
                                .items_end()
                                .gap(2.0)
                                .child(
                                    text(fmt_tokens(d.tokens))
                                        .font(st_num())
                                        .color(p.text)
                                        .single_line(),
                                )
                                .child(
                                    text(fmt_usd(d.cost_micros))
                                        .font(st_mono(10.5, 500.0))
                                        .color(p.text_muted)
                                        .single_line(),
                                ),
                        ),
                )
                .child(flex_bar(d.share, tint, p, 5.0)),
        );
    }
    strip
}

fn overview(r: &Report, s: &App, p: &Pal, narrow: bool) -> El {
    let mut page = col()
        .key("tab-overview")
        .w_full()
        .gap(16.0)
        .child(today_hero(r, s.headline, p, narrow))
        .child(stat_row(r, p, narrow));
    if !r.devices.is_empty() && (s.sync.is_some() || r.facets.devices.len() > 1) {
        page = page.child(devices_strip(r, p));
    }
    let daily = daily_card(r, s, p);
    let agents = agent_split_card(r, s, p);
    let models = breakdown_card(
        "models-card",
        "Top models",
        "By token volume",
        &entries_models(r, p),
        s,
        p,
    );
    let projects = breakdown_card(
        "projects-card",
        "Top projects",
        "Where the work happened",
        &entries_projects(r, p),
        s,
        p,
    );
    let tools = tools_card(r, false, "tools-card", p).grow(1.35).min_w(0.0);
    let sessions = sessions_card(r, s, p).grow(1.0).min_w(0.0);
    if narrow {
        page.child(daily)
            .child(agents)
            .child(models)
            .child(projects)
            .child(tools)
            .child(sessions)
    } else {
        page.child(
            row()
                .w_full()
                .gap(16.0)
                .items_stretch()
                .child(daily)
                .child(agents),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_stretch()
                .child(models)
                .child(projects),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .items_stretch()
                .child(tools)
                .child(sessions),
        )
    }
}

// ---------------------------------------------------------------------------
// Detail tabs
// ---------------------------------------------------------------------------

fn tab_hero(
    title: &str,
    subtitle: &str,
    icon: &'static Icon,
    tint: Color,
    stat_value: &str,
    stat_label: &str,
    p: &Pal,
) -> El {
    glass(20.0, tint, p)
        .padding(20.0)
        .gap(0.0)
        .radial_gradient(
            [0.85, 0.2],
            [460.0, 240.0],
            [
                (0.0, tint.alpha(0.24)),
                (0.5, tint.alpha(0.06)),
                (1.0, tint.alpha(0.0)),
            ],
        )
        .border_gradient(1.0, tint.alpha(0.5), p.border_soft)
        .box_shadow(glow_shadow(tint.alpha(0.25), 10.0, 26.0, -12.0))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(14.0)
                .child(icon_tile(icon, tint, 44.0))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            text(title)
                                .font(TextStyle::new(22.0, 600.0).tracking(-0.5))
                                .color(p.text)
                                .single_line(),
                        )
                        .child(
                            text(subtitle)
                                .font(TextStyle::new(12.5, 400.0))
                                .color(p.text_secondary)
                                .single_line(),
                        ),
                )
                .child(
                    col()
                        .items_end()
                        .gap(1.0)
                        .child(
                            text(stat_value)
                                .font(
                                    TextStyle::new(24.0, 700.0)
                                        .tracking(-0.6)
                                        .features("'tnum' 1"),
                                )
                                .color(p.text)
                                .single_line(),
                        )
                        .child(
                            text(stat_label)
                                .font(st_caption())
                                .color(p.text_muted)
                                .single_line(),
                        ),
                ),
        )
}

#[allow(clippy::too_many_arguments)]
fn breakdown_tab(
    key: &'static str,
    chart_key: &'static str,
    title: &str,
    subtitle: &str,
    chart_title: &str,
    chart_subtitle: &str,
    icon: &'static Icon,
    tint: Color,
    entries: &[Entry],
    stat_value: &str,
    stat_label: &str,
    s: &App,
    p: &Pal,
) -> El {
    let mut chart =
        card(chart_key, tint, p)
            .gap(14.0)
            .child(card_header(chart_title, chart_subtitle, p));
    if entries.is_empty() {
        chart = chart.child(empty_note("No data in this period.", p));
    } else {
        let mut rows = col().w_full().gap(12.0);
        for e in entries.iter().take(8) {
            rows = rows.child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .child(small_tile(s, e, 22.0, p))
                    .child(
                        text(e.name.clone())
                            .font(st_name())
                            .color(p.text)
                            .w(178.0)
                            .truncate(),
                    )
                    .child(flex_bar(e.share, e.tint, p, 8.0))
                    .child(
                        text(fmt_tokens(e.tokens))
                            .font(st_num())
                            .color(p.text)
                            .w(78.0)
                            .align(Align::End)
                            .single_line(),
                    ),
            );
        }
        chart = chart.child(rows);
    }

    let mut table = card("breakdown-table", tint, p).gap(0.0).child(
        row()
            .w_full()
            .h(28.0)
            .gap(10.0)
            .items_center()
            .px(4.0)
            .child(th("NAME", None, true, false, p))
            .child(th("TOKENS", Some(86.0), false, true, p))
            .child(th("SHARE", Some(96.0), false, false, p))
            .child(th("", Some(46.0), false, true, p))
            .child(th("COST", Some(86.0), false, true, p))
            .child(th("CALLS", Some(54.0), false, true, p)),
    );
    if entries.is_empty() {
        table = table
            .child(el().h(8.0))
            .child(empty_note("No data in this period.", p));
    }
    for e in entries {
        table = table.child(
            row()
                .w_full()
                .h(46.0)
                .gap(10.0)
                .items_center()
                .px(4.0)
                .radius(8.0)
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(9.0)
                        .items_center()
                        .child(small_tile(s, e, 24.0, p))
                        .child(
                            text(e.name.clone())
                                .font(st_name())
                                .color(p.text)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        ),
                )
                .child(
                    text(fmt_tokens(e.tokens))
                        .font(st_num())
                        .color(p.text_secondary)
                        .w(86.0)
                        .align(Align::End)
                        .single_line(),
                )
                .child(row().w(96.0).child(flex_bar(e.share, e.tint, p, 4.0)))
                .child(
                    text(format!("{:.1}%", e.share * 100.0))
                        .font(st_mono(11.0, 500.0))
                        .color(p.text_muted)
                        .w(46.0)
                        .align(Align::End)
                        .single_line(),
                )
                .child(
                    text(fmt_usd(e.cost_micros))
                        .font(st_num())
                        .color(if e.cost_micros > 0 {
                            p.text
                        } else {
                            p.text_muted
                        })
                        .w(86.0)
                        .align(Align::End)
                        .single_line(),
                )
                .child(
                    text(fmt_int(e.calls))
                        .font(st_num())
                        .color(p.text_muted)
                        .w(54.0)
                        .align(Align::End)
                        .single_line(),
                ),
        );
    }

    col()
        .key(key)
        .w_full()
        .gap(16.0)
        .child(tab_hero(
            title, subtitle, icon, tint, stat_value, stat_label, p,
        ))
        .child(chart)
        .child(table)
}

fn tools_tab(r: &Report, p: &Pal) -> El {
    let total_calls: u64 = r.tools.iter().map(|t| t.calls).sum();
    let max_calls = r.tools.iter().map(|t| t.calls).max().unwrap_or(1) as f32;
    let mut chart = card("chart-tools", p.warning, p)
        .gap(14.0)
        .child(card_header(
            "Calls by tool",
            "Tool invocations in this period",
            p,
        ));
    if r.tools.is_empty() {
        chart = chart.child(empty_note("No tool calls recorded in this period.", p));
    } else {
        let mut rows = col().w_full().gap(12.0);
        for t in r.tools.iter().take(8) {
            let (icon, kc) = kind_icon(&t.kind, p);
            let share = (t.calls as f32 / max_calls.max(1.0)).clamp(0.0, 1.0) as f64;
            rows = rows.child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .child(icon_tile(icon, kc, 22.0))
                    .child(
                        text(tool_display(t))
                            .font(st_name())
                            .color(p.text)
                            .w(190.0)
                            .truncate(),
                    )
                    .child(flex_bar(share, kc, p, 8.0))
                    .child(
                        text(fmt_int(t.calls))
                            .font(st_num())
                            .color(p.text)
                            .w(64.0)
                            .align(Align::End)
                            .single_line(),
                    ),
            );
        }
        chart = chart.child(rows);
    }
    col()
        .key("tab-tools")
        .w_full()
        .gap(16.0)
        .child(tab_hero(
            "Tool attribution",
            "Which tools the tokens were spent on",
            &ic::TOOL,
            p.warning,
            &fmt_int(total_calls),
            "tool calls in period",
            p,
        ))
        .child(chart)
        .child(tools_card(r, true, "tools-full", p))
}

// ---------------------------------------------------------------------------
// Devices + Sync tabs
// ---------------------------------------------------------------------------

fn devices_tab(r: &Report, s: &App, p: &Pal) -> El {
    breakdown_tab(
        "tab-devices",
        "tab-chart-devices",
        "Devices",
        "All devices · Selected period",
        "Tokens by device",
        "Share of processed tokens",
        &ic::DEVICES,
        p.positive,
        &entries_devices(r, p),
        &fmt_tokens(r.totals.tokens),
        "tokens in period",
        s,
        p,
    )
}

// ---------------------------------------------------------------------------
// Frame assembly
// ---------------------------------------------------------------------------

fn placeholder(s: &App, key: &'static str, title: &str, body: String, p: &Pal) -> El {
    glass(22.0, p.primary, p)
        .key(key)
        .w_full()
        .min_h(420.0)
        .padding(32.0)
        .items_center()
        .justify_center()
        .gap(14.0)
        .child(logo_el(s, 64.0, p))
        .child(
            text(title)
                .font(TextStyle::new(22.0, 600.0).tracking(-0.4))
                .color(p.text)
                .align(Align::Center),
        )
        .child(
            text(body)
                .font(TextStyle::new(13.0, 400.0))
                .color(p.text_secondary)
                .max_w(440.0)
                .align(Align::Center)
                .wrap(),
        )
}

fn content_el(s: &App, p: &Pal, narrow: bool) -> El {
    let report = if s.loading_since.is_some() && s.tab != Tab::Devices {
        s.report.as_ref()
    } else {
        s.report_current()
    };
    let body = match report {
        _ if s.tab == Tab::Profile => profile::view(s, p, narrow),
        _ if s.tab == Tab::Sync => sync_tab(s, p),
        _ if s.tab == Tab::Allowances => allowance_ui::view(s, p),
        Some(r) if s.tab == Tab::Sessions => sessions::view(r, s, p),
        Some(r) if s.tab == Tab::Devices => devices_tab(r, s, p),
        None => match &s.error {
            Some(err) => placeholder(s, "state-error", "Could not load usage", tail(err, 180), p),
            None => loading::view(s.tab, p, narrow),
        },
        Some(r)
            if r.totals.calls == 0
                && !(s.tab == Tab::Overview && r.calendar.iter().any(|d| d.calls > 0)) =>
        {
            placeholder(
                s,
                "state-empty",
                "Nothing recorded yet",
                format!(
                    "No usage found between {} and {}. Run an agent, then press Scan now.",
                    r.from_day, r.to_day
                ),
                p,
            )
        }
        Some(r) => match s.tab {
            Tab::Overview => overview(r, s, p, narrow),
            Tab::Agents => breakdown_tab(
                "tab-agents",
                "tab-chart-agents",
                "Agents",
                "Which coding agent consumes the most",
                "Tokens by agent",
                "Processed tokens per agent",
                &ic::AGENTS,
                p.violet,
                &entries_agents(r, p),
                &fmt_tokens(r.totals.tokens),
                "tokens in period",
                s,
                p,
            ),
            Tab::Models => breakdown_tab(
                "tab-models",
                "tab-chart-models",
                "Models",
                "Top 10 models by processed tokens",
                "Tokens by model",
                "Provider share of processed tokens",
                &ic::MODELS,
                p.primary,
                &entries_models(r, p),
                &fmt_tokens(r.totals.tokens),
                "tokens in period",
                s,
                p,
            ),
            Tab::Projects => breakdown_tab(
                "tab-projects",
                "tab-chart-projects",
                "Projects",
                "Top 10 working directories",
                "Tokens by project",
                "Where the tokens were spent",
                &ic::PROJECTS,
                p.cyan,
                &entries_projects(r, p),
                &fmt_tokens(r.totals.tokens),
                "tokens in period",
                s,
                p,
            ),
            Tab::Devices => devices_tab(r, s, p),
            Tab::Tools => tools_tab(r, p),
            Tab::Skills => skills::view(r, s, p),
            Tab::Sessions => sessions::view(r, s, p),
            Tab::Allowances => allowance_ui::view(s, p),
            Tab::Profile => profile::view(s, p, narrow),
            Tab::Sync => sync_tab(s, p),
        },
    };
    let mut content = col()
        .key("content")
        .w_full()
        .padding(24.0)
        .pt(18.0)
        .gap(16.0);
    if let Some(error) = s
        .error
        .as_ref()
        .filter(|_| report.is_some())
        .or_else(|| s.scan.as_ref().and_then(|info| info.error.as_ref()))
    {
        content = content.child(
            text(tail(error, 180))
                .key("report-error")
                .font(st_caption())
                .color(p.negative)
                .wrap(),
        );
    }
    content.child(body.disabled(
        s.loading_since.is_some() && !matches!(s.tab, Tab::Profile | Tab::Sync | Tab::Allowances),
    ))
}

fn view(s: &App, cx: &mut Cx<App>) -> El {
    let p = s.theme.pal();
    // Half-screen windows: rail sidebar and stacked cards so nothing gets squeezed.
    let narrow = cx.window_size().0 < 1180.0;
    let insets = cx.chrome_insets();
    // Clear the OS-drawn caption buttons (Windows, trailing) or traffic lights (macOS, leading).
    let leading = if insets.leading > 0.0 {
        insets.leading + 8.0
    } else {
        14.0
    };
    let trailing = if insets.trailing > 0.0 {
        insets.trailing + 8.0
    } else {
        14.0
    };
    let main = col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .fill(p.bg)
        .linear_gradient(
            PI,
            [(0.0, p.bg_soft.alpha(0.95)), (0.26, p.bg), (1.0, p.bg)],
        )
        .child(
            if matches!(s.tab, Tab::Profile | Tab::Allowances | Tab::Devices) {
                el()
            } else {
                filter_bar_el(s, &p)
            },
        )
        .child(
            col()
                .key("content-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(content_el(s, &p, narrow)),
        );
    col()
        .key("app")
        .w_full()
        .h_full()
        .fill(p.bg)
        .child(titlebar_el(s, &p, leading, trailing, narrow))
        .child(hairline(&p))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .items_stretch()
                .child(sidebar_el(s, &p, narrow))
                .child(el().w(1.0).h_full().fill(p.border_soft))
                .child(main),
        )
}

// ---------------------------------------------------------------------------
// Scenes for headless snapshots
// ---------------------------------------------------------------------------

fn scene_overview(_s: &mut App) {}

fn scene_sync_telegram(s: &mut App) {
    s.tab = Tab::Sync;
    s.sync = None;
    s.sync_mode = SyncMode::Telegram;
}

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

fn scene_skills(s: &mut App) {
    s.tab = Tab::Skills;
}

fn scene_tools(s: &mut App) {
    s.tab = Tab::Tools;
}

fn scene_sessions(s: &mut App) {
    s.tab = Tab::Sessions;
    if let Ok(store) = Store::open(&default_db_path()) {
        s.session_results = store.sessions_page(&s.query(), "", 0).ok();
    }
}

fn scene_profile(s: &mut App) {
    s.tab = Tab::Profile;
    s.profile.stats = Some(
        Store::open(&default_db_path())
            .and_then(|store| store.profile(None))
            .map(Box::new),
    );
}

fn scene_allowances(s: &mut App) {
    s.tab = Tab::Allowances;
    if let Ok(store) = Store::open(&default_db_path()) {
        s.allowances = store.allowances().unwrap_or_default();
    }
}

fn scene_noir_overview(s: &mut App) {
    s.theme = ThemeId::Noir;
    s.saved_theme = ThemeId::Noir;
    s.tab = Tab::Overview;
}

fn scene_cost(s: &mut App) {
    s.metric = Metric::Cost;
}

fn scene_collapsed(s: &mut App) {
    s.sidebar_open = false;
}

fn scene_devices(s: &mut App) {
    s.tab = Tab::Devices;
}

fn scene_year(s: &mut App) {
    s.period = 365;
    s.report = initial_report(365);
}

fn scene_sync(s: &mut App) {
    s.tab = Tab::Sync;
    s.sync = None;
    s.sync_folder = TextEdit::new("C:\\Users\\You\\Google Drive\\WidetokVault");
}

fn scene_sync_on(s: &mut App) {
    s.tab = Tab::Sync;
    s.sync = Some(SyncConfig {
        folder: Path::new(
            "C:\\Users\\You\\AppData\\Roaming\\Widetok\\vaults\\a1b2c3d4e5f60718293a4b5c6d7e8f90",
        )
        .to_path_buf(),
        vault_id: "a1b2c3d4e5f60718293a4b5c6d7e8f90".to_string(),
        key: "A".repeat(43),
        role: SyncRole::Host,
        port: 47821,
        hub_urls: vec![
            "http://100.101.102.103:47821".to_string(),
            "http://192.168.1.42:47821".to_string(),
        ],
        telegram_token: String::new(),
        telegram_chat: String::new(),
    });
    s.show_code = true;
    s.sync_last = Some(SyncOutcome {
        exported_frames: 1,
        exported_records: 42,
        imported_frames: 2,
        imported_records: 318,
        profile_changed: false,
        devices: 1,
        errors: Vec::new(),
        telegram: None,
    });
}

fn main() {
    if let Some(png) = app_icon_png() {
        let _ = rune::set_app_icon(png);
    }
    let spec = AppSpec::<App> {
        fonts: FONT_FILES,
        families: FONT_FAMILIES,
        scenes: &[
            ("overview", scene_overview),
            ("sync-telegram", scene_sync_telegram),
            ("noir", scene_noir),
            ("agents", scene_agents),
            ("models", scene_models),
            ("projects", scene_projects),
            ("tools", scene_tools),
            ("skills", scene_skills),
            ("sessions", scene_sessions),
            ("profile", scene_profile),
            ("allowances", scene_allowances),
            ("noir-overview", scene_noir_overview),
            ("cost", scene_cost),
            ("collapsed", scene_collapsed),
            ("devices", scene_devices),
            ("year", scene_year),
            ("sync", scene_sync),
            ("sync-on", scene_sync_on),
        ],
        setup: Some(setup),
        poll: Some(poll),
        min_size: Some((900.0, 680.0)),
        ..AppSpec::new("Widetok", (1280.0, 860.0), init, view)
    };
    // App-drawn titlebar: Rune keeps native resize/Aero Snap/window menu, and draws
    // the OS caption buttons over the trailing edge (Windows) or traffic lights (macOS).
    rune::App::new(spec)
        .titlebar(rune::Titlebar::new(BAR_H).traffic_lights(TRAFFIC.0, TRAFFIC.1))
        .chrome(rune::Chrome {
            full_size_content: true,
            traffic_lights: Some(TRAFFIC),
            drag_regions: true,
        })
        .color_scheme(rune::ColorScheme::Dark)
        .run();
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use wt_store::report::{DeviceRow, Facets, Filter, SessionRow, Totals};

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
        let local_device = DeviceInfo {
            device_id: "dev-local".to_string(),
            name: "DESKTOP-VONE".to_string(),
            platform: "Windows".to_string(),
            is_local: true,
            last_seen_ms: today.timestamp_millis(),
        };
        let mac_device = DeviceInfo {
            device_id: "dev-mac".to_string(),
            name: "MacBook-Pro".to_string(),
            platform: "macOS".to_string(),
            is_local: false,
            last_seen_ms: today.timestamp_millis() - 60_000,
        };
        Report {
            generated_at_ms: today.timestamp_millis(),
            days,
            from_day: "2026-11-29".to_string(),
            to_day: today.format("%Y-%m-%d").to_string(),
            filter: Filter::default(),
            devices: vec![
                DeviceRow {
                    device_id: local_device.device_id.clone(),
                    name: local_device.name.clone(),
                    platform: local_device.platform.clone(),
                    is_local: true,
                    tokens: 800_000_000,
                    cost_micros: 100_000_000,
                    calls: calls.saturating_sub(3152),
                    share: 800_000_000.0 / 1_262_000_000.0,
                    last_ts_ms: today.timestamp_millis(),
                },
                DeviceRow {
                    device_id: mac_device.device_id.clone(),
                    name: mac_device.name.clone(),
                    platform: mac_device.platform.clone(),
                    is_local: false,
                    tokens: 462_000_000,
                    cost_micros: 68_420_000,
                    calls: 3152,
                    share: 462_000_000.0 / 1_262_000_000.0,
                    last_ts_ms: today.timestamp_millis() - 60_000,
                },
            ],
            facets: Facets {
                agents: vec![
                    "omp".to_string(),
                    "opencode".to_string(),
                    "codex".to_string(),
                ],
                devices: vec![local_device, mac_device],
            },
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
            calendar: if calls == 0 {
                Vec::new()
            } else {
                daily.clone()
            },
            skills: vec![wt_store::report::SkillRow {
                name: "pdfs".into(),
                calls: 4,
                turns: 3,
                tokens: 11000,
                ..Default::default()
            }],
            daily,
            session_count: 1,
            sessions: vec![SessionRow {
                agent: "opencode".to_string(),
                session_id: "ses_1".to_string(),
                device: "DESKTOP-VONE".to_string(),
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
            headline: Headline::Today,
            skill_sort: skills::Sort::Calls,
            filter_device: None,
            filter_agent: None,
            theme: ThemeId::Widetok,
            saved_theme: ThemeId::Widetok,
            sidebar_open: true,
            report: Some(report),
            scan: None,
            session_search: TextEdit::default(),
            session_page: 0,
            session_results: None,
            session_detail: None,
            profile: profile::Profile::default(),
            allowances: Allowances::default(),
            allowance_agent: "codex".into(),
            allowance_day: TextEdit::new("1"),
            allowance_cap: TextEdit::default(),
            allowance_error: None,
            scanning: false,
            loading: false,
            loading_since: None,
            recent_reports: Vec::new(),
            error: None,
            jobs: job_tx,
            inbox: msg_rx,
            waker_slot: Arc::new(Mutex::new(None)),
            marks: Marks::load(noop_waker()),
            sync: None,
            sync_busy: false,
            sync_last: None,
            telegram_progress: None,
            sync_error: None,
            sync_folder: TextEdit::default(),
            sync_code_input: TextEdit::default(),
            sync_token: TextEdit::default(),
            sync_chat: TextEdit::default(),
            show_code: false,
            sync_mode: SyncMode::Direct,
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
            "sidebar-toggle",
            "period-365",
            "filter-bar",
            "filter-device-all",
            "filter-device-dev-mac",
            "filter-agent-all",
            "filter-agent-codex",
            "devices-strip",
            "device-card-dev-mac",
            "stat-today",
            "stat-tokens",
            "stat-cost",
            "chart-daily",
            "chart-agents",
            "models-card",
            "projects-card",
            "tools-card",
            "sessions-card",
            "sessions-all",
            "theme-widetok",
            "theme-noir",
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
    fn sidebar_collapses_to_a_rail_and_keeps_navigation() {
        let (app, _jobs, _msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 860.0), env());
        rt.frame(0.0);
        rt.click("sidebar-toggle");
        assert!(!rt.state.sidebar_open);
        // Exiting nodes stay presented until their transition settles.
        for step in 1..=60 {
            rt.frame(f64::from(step) * 0.016);
            if rt.presented("theme-noir").is_none() {
                break;
            }
        }
        assert!(rt.presented("nav-overview").is_some());
        assert!(rt.presented("nav-sessions").is_some());
        assert!(
            rt.presented("theme-noir").is_none(),
            "theme cards hide in the rail"
        );
        assert!(rt.presented("theme-cycle").is_some());
        rt.click("nav-sessions");
        assert_eq!(rt.state.tab, Tab::Sessions);
        rt.click("theme-cycle");
        assert_eq!(rt.state.theme, ThemeId::Noir);
        rt.click("sidebar-toggle");
        assert!(rt.state.sidebar_open);
        rt.frame(0.032);
        assert!(rt.presented("theme-noir").is_some());
    }

    #[test]
    fn nav_clicks_swap_the_active_tab() {
        let (app, _jobs, _msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 1360.0), env());
        rt.frame(0.0);
        for (key, tab, marker) in [
            ("nav-agents", Tab::Agents, "tab-agents"),
            ("nav-models", Tab::Models, "tab-models"),
            ("nav-projects", Tab::Projects, "tab-projects"),
            ("nav-devices", Tab::Devices, "tab-devices"),
            ("nav-tools", Tab::Tools, "chart-tools"),
            ("nav-skills", Tab::Skills, "tab-skills"),
            ("nav-sessions", Tab::Sessions, "tab-sessions"),
            ("nav-profile", Tab::Profile, "tab-profile"),
            ("nav-allowances", Tab::Allowances, "tab-allowances"),
            ("nav-sync", Tab::Sync, "tab-sync"),
            ("nav-overview", Tab::Overview, "stat-tokens"),
        ] {
            rt.click(key);
            assert_eq!(rt.state.tab, tab, "clicking {key}");
            rt.frame(0.016);
            assert!(rt.presented(marker).is_some(), "{marker} missing on {key}");
        }
        rt.click("nav-tools");
        rt.frame(0.032);
        assert!(rt.presented("tools-full").is_some());
        rt.click("nav-overview");
        rt.frame(0.048);
        rt.click("sessions-all");
        assert_eq!(rt.state.tab, Tab::Sessions);
    }

    #[test]
    fn profile_preview_captures_only_the_share_card() {
        let (mut app, jobs, msgs) = test_app(fixture(30, 7152));
        app.select_tab(Tab::Profile);
        assert!(matches!(jobs.try_recv(), Ok(Job::Profile(None))));
        let stats = wt_store::report::ProfileStats {
            daily: fixture(365, 9000).daily.into_iter().rev().collect(),
            ..Default::default()
        };
        msgs.send(Msg::Profile(None, Ok(Box::new(stats)))).unwrap();
        app.drain();
        let mut rt = Runtime::new(app, view, (900.0, 680.0), env());
        rt.frame(0.0);
        rt.click("profile-edit");
        rt.frame(0.016);
        for field in [
            "profile-nickname",
            "profile-username",
            "profile-photo",
            "profile-bio",
        ] {
            assert!(rt.presented(field).is_some());
        }
        rt.click("profile-cancel");
        rt.frame(0.032);
        rt.click("profile-Weekly");
        rt.frame(0.048);
        rt.click("profile-Cumulative");
        rt.frame(0.064);
        rt.click("profile-preview");
        rt.frame(0.080);
        assert!(rt.find("profile-showcase").is_none());
        assert!(rt.find("profile-all").is_none());
        let pixels = rt.capture_subtree_pixels("profile-share").unwrap();
        assert!(pixels.to_png().unwrap().starts_with(b"\x89PNG"));
        rt.click("share-activity");
        rt.frame(0.096);
        let compact = rt.capture_subtree_pixels("profile-share").unwrap();
        assert!(compact.size().1 < pixels.size().1);
        rt.click("profile-back");
        rt.frame(0.112);
        let id = rt.state.report.as_ref().unwrap().facets.devices[0]
            .device_id
            .clone();
        rt.click(&format!("profile-device-{id}"));
        assert!(matches!(jobs.try_recv(), Ok(Job::Profile(Some(device))) if device == id));
        msgs.send(Msg::Profile(None, Ok(Box::default()))).unwrap();
        rt.state.drain();
        assert!(rt.state.profile.loading_since.is_some());
        rt.state.profile.loading_since = None;
        rt.state.profile.stats = None;
        rt.invalidate();
        rt.frame(0.128);
        assert!(rt.find("state-loading").is_some());
        assert!(rt.find("profile-preview").is_none());
        rt.click("profile-all");
        assert!(matches!(jobs.try_recv(), Ok(Job::Profile(None))));
        assert!(rt.state.profile.loading_since.is_none());
        assert!(rt.state.profile.stats.is_some());
        msgs.send(Msg::Profile(Some(id), Ok(Box::default())))
            .unwrap();
        rt.state.drain();
        assert!(matches!(&rt.state.profile.stats, Some(Ok(stats)) if !stats.daily.is_empty()));
        msgs.send(Msg::Profile(None, Ok(Box::default()))).unwrap();
        rt.state.drain();
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.find("state-loading").is_none());
        assert!(rt.find("profile-preview").is_some());
    }

    #[test]
    fn session_search_discards_stale_results_and_opens_costs() {
        let (mut app, jobs, msgs) = test_app(fixture(30, 7152));
        app.select_tab(Tab::Sessions);
        let query = app.query();
        assert!(matches!(jobs.try_recv(), Ok(Job::Sessions { page: 0, .. })));
        app.session_search = TextEdit::new("demo");
        app.load_sessions(0);
        msgs.send(Msg::Sessions {
            query: query.clone(),
            search: String::new(),
            page: 0,
            result: Ok(SessionPage::default()),
        })
        .unwrap();
        app.drain();
        assert!(app.session_results.is_none());
        let rows = app.report.as_ref().unwrap().sessions.clone();
        msgs.send(Msg::Sessions {
            query,
            search: "demo".into(),
            page: 0,
            result: Ok(SessionPage {
                rows,
                total: 15,
                costs: vec![vec![]],
            }),
        })
        .unwrap();
        app.drain();
        let mut rt = Runtime::new(app, view, (900.0, 680.0), env());
        rt.frame(0.0);
        rt.click("session-0");
        rt.frame(0.016);
        assert!(rt.presented("session-costs-0").is_some());
        rt.click("sessions-next");
        assert_eq!(rt.state.session_page, 1);
    }

    #[test]
    fn allowance_form_validates_and_queues_a_plan() {
        let (mut app, jobs, _) = test_app(fixture(30, 0));
        app.tab = Tab::Allowances;
        app.allowance_day = TextEdit::new("32");
        app.save_plan(false);
        assert!(app.allowance_error.is_some());
        assert!(jobs.try_recv().is_err());
        app.allowance_day = TextEdit::new("15");
        app.allowance_cap = TextEdit::new("10,000");
        app.save_plan(false);
        assert!(matches!(
            jobs.try_recv(),
            Ok(Job::SavePlan {
                plan: Some(Plan {
                    reset_day: 15,
                    cap: Some(10_000),
                    ..
                }),
                ..
            })
        ));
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
            Ok(Job::Load { query }) if query.days == 7 => {}
            _ => panic!("expected a Load job for 7 days"),
        }
        rt.frame(0.016);
        assert!(rt.state.report_current().is_none());
        assert!(rt.find("state-loading").is_none());
        assert!(rt.find("stat-tokens").is_some());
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
            Ok(Job::Scan { query, full }) if query.days == 30 && !full => {}
            _ => panic!("expected an incremental 30-day scan"),
        }
        rt.frame(0.016);
        msgs.send(Msg::Scanned(ScanInfo {
            inserted: 3,
            completed_ms: Some(wt_store::now_ms()),
            error: None,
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
        rt.click("nav-sync");
        rt.frame(0.016);
        assert!(rt.presented("sync-setup").is_some());

        let (mut app, _jobs, _msgs) = test_app(fixture(30, 7152));
        app.metric = Metric::Cost;
        let mut rt = Runtime::new(app, view, (1280.0, 1000.0), env());
        rt.frame(0.0);
        assert!(rt.presented("chart-daily").is_some());
        rt.click("metric-tokens");
        assert_eq!(rt.state.metric, Metric::Tokens);
    }

    #[test]
    fn today_hero_reads_todays_bucket() {
        let r = fixture(30, 10);
        let (today, yday) = Headline::Today.totals(&r, Local::now().date_naive());
        assert_eq!(today.tokens, 12_000_000);
        assert_eq!(today.cost_micros, 1_200_000);
        assert_eq!(yday, 13_500_000);
    }

    #[test]
    fn calendar_headline_uses_local_week_and_month_boundaries() {
        let end = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        assert_eq!(Headline::Week.range(end).0.to_string(), "2025-12-29");
        assert_eq!(Headline::Month.range(end).1.to_string(), "2025-12-01");
        let (app, jobs, _) = test_app(fixture(7, 600));
        let mut rt = Runtime::new(app, view, (900.0, 680.0), env());
        rt.frame(0.0);
        rt.click("headline-week");
        assert!(rt.state.headline == Headline::Week);
        rt.frame(0.016);
        rt.click("headline-month");
        assert!(rt.state.headline == Headline::Month);
        assert_eq!(rt.state.period, 7);
        assert!(jobs.try_recv().is_err());
    }

    #[test]
    fn date_range_is_friendly() {
        assert_eq!(
            friendly_range("2026-11-29", "2026-12-28"),
            "Nov 29 – Dec 28, 2026"
        );
        assert_eq!(
            friendly_range("2026-12-22", "2026-12-28"),
            "Dec 22 – 28, 2026"
        );
        assert_eq!(friendly_range("2026-12-28", "2026-12-28"), "Dec 28, 2026");
        assert_eq!(
            friendly_range("2025-12-20", "2026-01-03"),
            "Dec 20, 2025 – Jan 3, 2026"
        );
        assert_eq!(friendly_range("bad", "also"), "bad – also");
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
    }

    #[test]
    fn year_period_requests_365_days() {
        let (app, jobs, msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 860.0), env());
        rt.frame(0.0);
        assert_eq!(period_label(365), "1y");
        assert_eq!(period_label(90), "90d");
        rt.click("period-365");
        assert_eq!(rt.state.period, 365);
        match jobs.try_recv() {
            Ok(Job::Load { query }) if query.days == 365 => {}
            _ => panic!("expected a Load job for 365 days"),
        }
        msgs.send(Msg::Loaded(Box::new(fixture(365, 9000))))
            .unwrap();
        assert!(rt.state.drain());
        rt.frame(0.016);
        assert!(rt.presented("chart-daily").is_some());
        assert!(rt.state.report_current().is_some());
    }

    #[test]
    fn filter_chips_reload_with_device_and_agent_scope() {
        let (app, jobs, msgs) = test_app(fixture(30, 7152));
        let mut rt = Runtime::new(app, view, (1280.0, 1100.0), env());
        rt.frame(0.0);
        rt.click("filter-device-dev-mac");
        assert_eq!(rt.state.filter_device.as_deref(), Some("dev-mac"));
        match jobs.try_recv() {
            Ok(Job::Load { query }) => {
                assert_eq!(query.device.as_deref(), Some("dev-mac"));
                assert_eq!(query.agent, None);
            }
            _ => panic!("expected a filtered Load job"),
        }
        let mut mac = fixture(30, 7152);
        mac.filter.device = Some("dev-mac".to_string());
        msgs.send(Msg::Loaded(Box::new(mac))).unwrap();
        assert!(rt.state.drain());
        rt.frame(0.016);
        assert!(rt.state.report_current().is_some());
        assert!(!rt.state.loading);
        rt.click("filter-agent-codex");
        assert_eq!(rt.state.filter_agent.as_deref(), Some("codex"));
        match jobs.try_recv() {
            Ok(Job::Load { query }) => {
                assert_eq!(query.device.as_deref(), Some("dev-mac"));
                assert_eq!(query.agent.as_deref(), Some("codex"));
            }
            _ => panic!("expected a device+agent Load job"),
        }
        // A reply for the unfiltered scope must not land in the filtered view.
        msgs.send(Msg::Loaded(Box::new(fixture(30, 7152)))).unwrap();
        assert!(rt.state.drain());
        assert!(rt.state.loading);
        rt.state.loading_since = None;
        rt.invalidate();
        rt.frame(0.032);
        assert!(rt.presented("state-loading").is_some());
        let mut scoped = fixture(30, 7152);
        scoped.filter = Filter {
            device: Some("dev-mac".to_string()),
            agent: Some("codex".to_string()),
        };
        msgs.send(Msg::Loaded(Box::new(scoped))).unwrap();
        assert!(rt.state.drain());
        assert!(!rt.state.loading);
        rt.frame(0.048);
        rt.click("filter-device-all");
        assert_eq!(rt.state.filter_device, None);
        rt.click("filter-agent-all");
        assert_eq!(rt.state.filter_agent, None);
    }

    #[test]
    fn revisiting_a_loaded_range_uses_its_snapshot_immediately() {
        let (mut app, _jobs, msgs) = test_app(fixture(30, 7152));
        app.set_period(7);
        msgs.send(Msg::Loaded(Box::new(fixture(7, 600)))).unwrap();
        app.drain();
        app.set_period(30);
        assert_eq!(app.report_current().unwrap().totals.calls, 7152);
        assert!(app.loading_since.is_none());
        app.set_period(7);
        assert_eq!(app.report_current().unwrap().totals.calls, 600);
        msgs.send(Msg::Scanned(ScanInfo {
            inserted: 1,
            ..Default::default()
        }))
        .unwrap();
        app.drain();
        app.set_period(30);
        assert!(app.report_current().is_none());
        assert!(app.loading_since.is_some());
    }

    #[test]
    fn switching_devices_keeps_filters_and_replaces_old_usage_on_each_tab() {
        let (mut app, _jobs, _msgs) = test_app(fixture(30, 7152));
        app.set_filter_device(Some("dev-mac".into()));
        assert!(app.report_current().is_none());
        app.loading_since = None;
        let mut rt = Runtime::new(app, view, (900.0, 680.0), env());
        for (i, tab) in [
            Tab::Overview,
            Tab::Agents,
            Tab::Models,
            Tab::Projects,
            Tab::Devices,
            Tab::Tools,
            Tab::Skills,
            Tab::Sessions,
        ]
        .into_iter()
        .enumerate()
        {
            rt.state.tab = tab;
            rt.invalidate();
            rt.frame(i as f64 * 0.016);
            assert!(rt.find("state-loading").is_some(), "{tab:?}");
            assert_eq!(rt.find("filter-device-all").is_some(), tab != Tab::Devices);
            assert_eq!(
                rt.find("filter-device-dev-mac").is_some(),
                tab != Tab::Devices
            );
            assert!(rt.find("stat-tokens").is_none());
        }
    }

    #[test]
    fn skills_sort_and_device_tab_keep_the_active_dashboard_filters() {
        let (mut app, jobs, _) = test_app(fixture(30, 7152));
        app.tab = Tab::Skills;
        let mut rt = Runtime::new(app, view, (900.0, 680.0), env());
        rt.frame(0.0);
        rt.click("skill-Tokens");
        assert!(rt.state.skill_sort == skills::Sort::Tokens);
        rt.frame(0.016);
        rt.click("skill-Cost");
        assert!(rt.state.skill_sort == skills::Sort::Cost);
        rt.state.filter_device = Some("dev-mac".into());
        rt.state.select_tab(Tab::Devices);
        assert!(matches!(jobs.try_recv(), Ok(Job::Load { query }) if query.device.is_none()));
        assert_eq!(rt.state.filter_device.as_deref(), Some("dev-mac"));
    }

    #[test]
    fn devices_tab_shows_both_machines() {
        let (mut app, _jobs, _msgs) = test_app(fixture(30, 7152));
        app.tab = Tab::Devices;
        let mut rt = Runtime::new(app, view, (1280.0, 1000.0), env());
        rt.frame(0.0);
        for key in ["tab-devices", "tab-chart-devices", "breakdown-table"] {
            assert!(rt.presented(key).is_some(), "missing {key}");
        }
        let pal = ThemeId::Widetok.pal();
        let entries = entries_devices(rt.state.report.as_ref().unwrap(), &pal);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "DESKTOP-VONE · Windows");
        assert_eq!(entries[1].name, "MacBook-Pro · macOS");
        let mut report = fixture(7, 1);
        report.devices.pop();
        let entries = entries_devices(&report, &pal);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].tokens, 0);
        assert!(rt.find("filter-device-all").is_none());
    }

    fn sync_cfg_host() -> SyncConfig {
        SyncConfig {
            folder: Path::new("C:\\Users\\You\\AppData\\Roaming\\Widetok\\vaults\\a1b2")
                .to_path_buf(),
            vault_id: "a1b2c3d4e5f60718293a4b5c6d7e8f90".to_string(),
            key: "A".repeat(43),
            role: SyncRole::Host,
            port: 47821,
            hub_urls: vec![
                "http://100.101.102.103:47821".to_string(),
                "http://192.168.1.42:47821".to_string(),
            ],
            telegram_token: String::new(),
            telegram_chat: String::new(),
        }
    }

    fn sync_cfg_telegram() -> SyncConfig {
        SyncConfig {
            folder: Path::new("C:\\Users\\You\\AppData\\Roaming\\Widetok\\vaults\\b1b2")
                .to_path_buf(),
            vault_id: "b1b2c3d4e5f60718293a4b5c6d7e8f90".to_string(),
            key: "A".repeat(43),
            role: SyncRole::Telegram,
            port: 0,
            hub_urls: Vec::new(),
            telegram_token: "123456789:AAFakeTokenForTests".to_string(),
            telegram_chat: "-1001234567890".to_string(),
        }
    }

    #[test]
    fn sync_setup_hosts_direct_vault_and_shows_code() {
        let (mut app, jobs, msgs) = test_app(fixture(30, 7152));
        app.tab = Tab::Sync;
        let mut rt = Runtime::new(app, view, (1280.0, 1000.0), env());
        rt.frame(0.0);
        assert!(rt.presented("sync-setup").is_some());
        assert!(rt.presented("sync-mode-toggle").is_some());
        rt.click("sync-host");
        assert!(rt.state.sync_busy);
        match jobs.try_recv() {
            Ok(Job::Sync {
                action: SyncAction::Host,
                ..
            }) => {}
            _ => panic!("expected a Host sync job"),
        }
        let cfg = sync_cfg_host();
        let expected_code = sync::connect_code(&cfg).unwrap();
        assert!(expected_code.len() > 70, "direct code carries host URLs");
        assert!(sync::join_direct_vault("bad").is_err());
        msgs.send(Msg::Synced(Box::new(SyncUpdate {
            config: Some(cfg.clone()),
            outcome: Some(SyncOutcome {
                exported_records: 5,
                imported_records: 7,
                devices: 1,
                ..Default::default()
            }),
            error: None,
        })))
        .unwrap();
        assert!(rt.state.drain());
        assert!(rt.state.sync.is_some());
        assert!(!rt.state.sync_busy);
        assert!(rt.state.show_code);
        assert_eq!(rt.state.sync_last.as_ref().unwrap().imported_records, 7);
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.presented("sync-connected").is_some());
        assert!(rt.presented("sync-code-value").is_some());
        rt.click("sync-now");
        match jobs.try_recv() {
            Ok(Job::Sync {
                action: SyncAction::Run,
                ..
            }) => {}
            _ => panic!("expected a Run sync job"),
        }
        msgs.send(Msg::Synced(Box::new(SyncUpdate {
            config: Some(cfg),
            outcome: Some(SyncOutcome::default()),
            error: None,
        })))
        .unwrap();
        assert!(rt.state.drain());
        rt.invalidate();
        rt.frame(0.024);
        rt.click("sync-leave");
        match jobs.try_recv() {
            Ok(Job::Sync {
                action: SyncAction::Leave,
                ..
            }) => {}
            _ => panic!("expected a Leave sync job"),
        }
        msgs.send(Msg::Synced(Box::new(SyncUpdate {
            config: None,
            outcome: None,
            error: None,
        })))
        .unwrap();
        assert!(rt.state.drain());
        assert!(rt.state.sync.is_none());
        rt.invalidate();
        rt.frame(0.032);
        assert!(rt.presented("sync-setup").is_some());
    }

    #[test]
    fn sync_setup_toggles_folder_mode_and_joins_direct_host() {
        let (mut app, jobs, _msgs) = test_app(fixture(30, 7152));
        app.tab = Tab::Sync;
        app.sync_code_input = TextEdit::new("V1RVMdirectcode");
        let mut rt = Runtime::new(app, view, (1280.0, 1000.0), env());
        rt.frame(0.0);
        rt.click("sync-mode-toggle");
        assert!(rt.state.sync_mode == SyncMode::Folder);
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.presented("sync-folder").is_some());
        assert!(rt.presented("sync-create").is_some());
        assert!(rt.presented("sync-join").is_some());
        rt.click("sync-mode-telegram");
        assert!(rt.state.sync_mode == SyncMode::Telegram);
        rt.invalidate();
        rt.frame(0.024);
        assert!(rt.presented("sync-telegram-token").is_some());
        assert!(rt.presented("sync-telegram-chat").is_some());
        assert!(rt.presented("sync-telegram-create").is_some());
        assert!(rt.presented("sync-telegram-join").is_some());
        rt.click("sync-mode-toggle");
        assert!(rt.state.sync_mode == SyncMode::Direct);
        rt.invalidate();
        rt.frame(0.032);
        rt.click("sync-direct-join");
        match jobs.try_recv() {
            Ok(Job::Sync {
                action: SyncAction::JoinDirect { code },
                ..
            }) => assert_eq!(code, "V1RVMdirectcode"),
            _ => panic!("expected a JoinDirect sync job"),
        }
    }

    #[test]
    fn sync_setup_telegram_creates_and_joins_with_code() {
        let (mut app, jobs, msgs) = test_app(fixture(30, 7152));
        app.tab = Tab::Sync;
        app.sync_mode = SyncMode::Telegram;
        app.sync_token = TextEdit::new("123456789:AAFakeTokenForTests");
        app.sync_chat = TextEdit::new("-1001234567890");
        let mut rt = Runtime::new(app, view, (1280.0, 1000.0), env());
        rt.frame(0.0);
        rt.click("sync-telegram-create");
        assert!(rt.state.sync_busy);
        match jobs.try_recv() {
            Ok(Job::Sync {
                action: SyncAction::TelegramCreate { token, chat },
                ..
            }) => {
                assert_eq!(token, "123456789:AAFakeTokenForTests");
                assert_eq!(chat, "-1001234567890");
            }
            _ => panic!("expected a TelegramCreate sync job"),
        }
        let cfg = sync_cfg_telegram();
        let code = sync::connect_code(&cfg).unwrap();
        let parsed = sync::join_from_code(&code).unwrap();
        assert_eq!(parsed.role, SyncRole::Telegram);
        assert_eq!(parsed.telegram_chat, cfg.telegram_chat);
        msgs.send(Msg::Synced(Box::new(SyncUpdate {
            config: Some(cfg.clone()),
            outcome: Some(SyncOutcome {
                exported_records: 3,
                imported_records: 4,
                devices: 1,
                ..Default::default()
            }),
            error: None,
        })))
        .unwrap();
        assert!(rt.state.drain());
        assert!(rt.state.sync.is_some());
        assert!(rt.state.show_code);
        rt.invalidate();
        rt.frame(0.016);
        assert!(rt.presented("sync-connected").is_some());
        assert!(rt.presented("sync-code-value").is_some());
        assert!(rt.presented("sync-toggle-code").is_some());
    }

    #[test]
    fn year_chart_buckets_days_into_weeks() {
        let mut r = fixture(30, 10);
        r.days = 365;
        let today = Local::now();
        r.daily = (0..365)
            .rev()
            .map(|back| DayPoint {
                day: (today - chrono::Duration::days(back))
                    .format("%Y-%m-%d")
                    .to_string(),
                tokens: 1_000,
                cost_micros: 10,
                calls: 1,
            })
            .collect();
        let points = chart_points(&r);
        assert!(points.len() <= 53, "{} buckets", points.len());
        assert_eq!(points.iter().map(|p| p.tokens).sum::<u64>(), 365_000);
        assert_eq!(
            points.last().unwrap().day,
            today.format("%Y-%m-%d").to_string()
        );
        assert_eq!(chart_points(&fixture(30, 10)).len(), 14);
    }
}
