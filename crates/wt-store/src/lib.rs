//! Local SQLite store: schema, incremental ingest from parser sources, reports.

pub mod allowance;
pub mod report;
pub mod sync;

use chrono::{Local, TimeZone};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use wt_core::{Pricing, UsageRecord, project_key};

pub const SCHEMA_VERSION: i64 = 2;

pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("WIDETOK_DATA_DIR") {
        return PathBuf::from(d);
    }
    if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Widetok")
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library")
            .join("Application Support")
            .join("Widetok")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("widetok")
    }
}

pub fn default_db_path() -> PathBuf {
    data_dir().join("widetok.db")
}

pub fn pricing_cache_path() -> PathBuf {
    data_dir().join("pricing.cache.json")
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS usage (
  id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL,
  agent TEXT NOT NULL,
  session_id TEXT NOT NULL,
  turn_key TEXT NOT NULL,
  ts_ms INTEGER NOT NULL,
  day TEXT NOT NULL,
  tz_off_min INTEGER NOT NULL,
  project_id TEXT,
  model_raw TEXT NOT NULL,
  model TEXT NOT NULL,
  input INTEGER NOT NULL,
  output INTEGER NOT NULL,
  cache_read INTEGER NOT NULL,
  cache_write INTEGER NOT NULL,
  reasoning INTEGER NOT NULL,
  cost_micros INTEGER NOT NULL,
  cost_source TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS usage_ts ON usage(ts_ms);
CREATE INDEX IF NOT EXISTS usage_day ON usage(day);
CREATE INDEX IF NOT EXISTS usage_unpriced ON usage(id) WHERE cost_source = 'unpriced';
CREATE TABLE IF NOT EXISTS turn_tools (
  usage_id TEXT NOT NULL,
  ord INTEGER NOT NULL,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  server TEXT,
  count INTEGER NOT NULL,
  PRIMARY KEY (usage_id, ord)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS legacy_skill_turns ON turn_tools(usage_id) WHERE kind = 'tool' AND name = 'skill';
CREATE TABLE IF NOT EXISTS projects (
  project_id TEXT PRIMARY KEY,
  label TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sources (
  path TEXT PRIMARY KEY,
  agent TEXT NOT NULL,
  mtime_ns INTEGER NOT NULL,
  size INTEGER NOT NULL,
  parser_version INTEGER NOT NULL,
  error TEXT,
  parsed_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS scan_state (
  path TEXT PRIMARY KEY,
  checkpoint TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS devices (
  device_id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  platform TEXT NOT NULL,
  last_seen_ms INTEGER NOT NULL,
  is_local INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS sync_exported (usage_id TEXT PRIMARY KEY) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS sync_frames (
  frame_id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL,
  imported_at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS usage_device ON usage(device_id);
CREATE INDEX IF NOT EXISTS usage_session ON usage(agent, session_id, device_id, ts_ms);
";

#[derive(Debug, Default)]
pub struct ScanStats {
    pub files_seen: usize,
    pub files_parsed: usize,
    pub files_skipped: usize,
    pub records: usize,
    pub inserted: usize,
    pub errors: Vec<String>,
}

struct PreviousSource {
    mtime_ns: i64,
    size: i64,
    checkpoint: Option<String>,
}

struct Source {
    path: String,
    mtime_ns: i64,
    size: i64,
    parsed: Result<wt_parsers::Parsed, String>,
}

pub struct Store {
    conn: Connection,
    device_id: String,
    profile_path: Option<PathBuf>,
    hub: Option<sync::Hub>,
    telegram_cache: Option<sync::TelegramCache>,
    telegram_batch_time: std::time::Duration,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create dir: {e}"))?;
        }
        let mut conn = Connection::open(path).map_err(|e| format!("open db: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| e.to_string())?;
        // Keep the usage and tool indexes resident during a large import.
        conn.pragma_update(None, "cache_size", -32768)
            .map_err(|e| e.to_string())?;
        conn.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![SCHEMA_VERSION.to_string()],
        )
        .map_err(|e| e.to_string())?;
        // A CLI scan and the dashboard can open a new store at the same time.
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let device_id = ensure_device_identity(&tx)?;
        // Pre-identity databases tagged local rows with the literal 'local'.
        tx.execute(
            "UPDATE usage SET device_id = ?1 WHERE device_id = 'local'",
            params![device_id],
        )
        .map_err(|e| e.to_string())?;
        let name = device_name(&tx);
        tx.execute(
            "INSERT INTO devices(device_id, name, platform, last_seen_ms, is_local)
             VALUES (?1, ?2, ?3, ?4, 1)
             ON CONFLICT(device_id) DO UPDATE SET
               name = excluded.name, platform = excluded.platform,
               last_seen_ms = excluded.last_seen_ms, is_local = 1",
            params![device_id, name, platform(), now_ms()],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Store {
            conn,
            device_id,
            profile_path: (path != Path::new(":memory:"))
                .then(|| path.with_file_name("profile.json")),
            hub: None,
            telegram_cache: None,
            telegram_batch_time: std::time::Duration::from_secs(10),
        })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// Display name and platform for a device id, falling back to the id.
    pub fn device_info(&self, device_id: &str) -> (String, String) {
        self.conn
            .query_row(
                "SELECT name, platform FROM devices WHERE device_id = ?1",
                params![device_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or_else(|| ("Unknown device".to_string(), String::new()))
    }

    /// Resolves a device id, exact name, or case-insensitive name to a device id.
    pub fn resolve_device(&self, needle: &str) -> Option<String> {
        let needle = needle.trim();
        self.conn
            .query_row(
                "SELECT device_id FROM devices
                 WHERE device_id = ?1 OR lower(name) = lower(?1) OR lower(name) LIKE '%' || lower(?1) || '%'
                 ORDER BY is_local DESC, last_seen_ms DESC LIMIT 1",
                params![needle],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Incremental scan across every known agent source.
    pub fn scan(&mut self, pricing: &Pricing, full: bool) -> ScanStats {
        let mut stats = ScanStats::default();
        for parser in wt_parsers::all() {
            let mut batch = Vec::new();
            let mut records = 0;
            for file in parser.files() {
                stats.files_seen += 1;
                let path = file.to_string_lossy().to_string();
                let Ok((mtime_ns, size)) = source_stamp(&file) else {
                    continue;
                };
                let mut checkpoint = None;
                if !full && let Some(prior) = self.previous_source(&path, parser.as_ref()) {
                    if prior.mtime_ns == mtime_ns && prior.size == size {
                        stats.files_skipped += 1;
                        continue;
                    }
                    if prior.size < size {
                        checkpoint = prior.checkpoint;
                    }
                }
                stats.files_parsed += 1;
                let parsed = parser.scan(&file, checkpoint.as_deref());
                if let Ok(data) = &parsed {
                    records += data.records.len();
                    stats.records += data.records.len();
                }
                batch.push(Source {
                    path,
                    mtime_ns,
                    size,
                    parsed,
                });
                // Keep disk reads outside the write transaction and bound the batch.
                if batch.len() >= 128 || records >= 5000 {
                    self.write_batch(parser.as_ref(), &mut batch, pricing, &mut stats);
                    records = 0;
                }
            }
            self.write_batch(parser.as_ref(), &mut batch, pricing, &mut stats);
        }
        // New bundled prices can cover previously unknown models on unchanged sources.
        if let Err(e) = self.update_prices(pricing, true) {
            stats.errors.push(format!("pricing: {e}"));
        }
        stats
    }

    /// Recomputes cost for every row that was priced by us (not reported by the agent).
    pub fn reprice(&mut self, pricing: &Pricing) -> Result<usize, String> {
        self.update_prices(pricing, false)
    }

    fn update_prices(&mut self, pricing: &Pricing, missing_only: bool) -> Result<usize, String> {
        let rows: Vec<(String, String, u64, u64, u64, u64)> = {
            let sql = if missing_only {
                "SELECT id, model_raw, input, output, cache_read, cache_write FROM usage WHERE cost_source = 'unpriced'"
            } else {
                "SELECT id, model_raw, input, output, cache_read, cache_write FROM usage WHERE cost_source != 'reported'"
            };
            let mut stmt = self.conn.prepare_cached(sql).map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? as u64,
                        r.get::<_, i64>(3)? as u64,
                        r.get::<_, i64>(4)? as u64,
                        r.get::<_, i64>(5)? as u64,
                    ))
                })
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        };
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut changed = 0usize;
        for (id, model, input, output, cache_read, cache_write) in rows {
            let (cost, source) =
                match pricing.cost_micros(&model, input, output, cache_read, cache_write) {
                    Some(c) => (c, "priced"),
                    None if missing_only => continue,
                    None => (0, "unpriced"),
                };
            changed += tx
                .execute(
                    "UPDATE usage SET cost_micros = ?2, cost_source = ?3 WHERE id = ?1 AND cost_source != 'reported' AND (NOT ?4 OR cost_source = 'unpriced')",
                    params![id, cost, source, missing_only],
                )
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed)
    }

    fn previous_source(
        &self,
        path: &str,
        parser: &dyn wt_parsers::Parser,
    ) -> Option<PreviousSource> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT mtime_ns, size, checkpoint FROM sources LEFT JOIN scan_state USING(path)
             WHERE path = ?1 AND agent = ?2 AND parser_version = ?3 AND error IS NULL",
            )
            .ok()?;
        stmt.query_row(params![path, parser.id(), parser.version()], |row| {
            Ok(PreviousSource {
                mtime_ns: row.get(0)?,
                size: row.get(1)?,
                checkpoint: row.get(2)?,
            })
        })
        .ok()
    }

    fn write_batch(
        &mut self,
        parser: &dyn wt_parsers::Parser,
        batch: &mut Vec<Source>,
        pricing: &Pricing,
        stats: &mut ScanStats,
    ) {
        if batch.is_empty() {
            return;
        }
        let result = (|| -> Result<usize, String> {
            let mut tx = self.conn.transaction().map_err(|e| e.to_string())?;
            let mut inserted = 0;
            for source in batch.drain(..) {
                let mut checkpoint = None;
                let result = source.parsed.and_then(|parsed| {
                    // A failing file must roll back its rows and leave its checkpoint retryable.
                    let savepoint = tx.savepoint().map_err(|e| e.to_string())?;
                    let count = insert_records(
                        &savepoint,
                        &self.device_id,
                        parser.id(),
                        &parsed.records,
                        pricing,
                    )?;
                    savepoint.commit().map_err(|e| e.to_string())?;
                    checkpoint = parsed.checkpoint;
                    Ok(count)
                });
                let error = match result {
                    Ok(count) => {
                        inserted += count;
                        None
                    }
                    Err(e) => {
                        stats.errors.push(format!("{}: {e}", source.path));
                        Some(e)
                    }
                };
                let mut source_stmt = tx.prepare_cached(
                    "INSERT INTO sources(path, agent, mtime_ns, size, parser_version, error, parsed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(path) DO UPDATE SET agent=excluded.agent, mtime_ns=excluded.mtime_ns, size=excluded.size,
                       parser_version=excluded.parser_version, error=excluded.error, parsed_at=excluded.parsed_at",
                ).map_err(|e| e.to_string())?;
                source_stmt
                    .execute(params![
                        source.path,
                        parser.id(),
                        source.mtime_ns,
                        source.size,
                        parser.version(),
                        error,
                        now_ms()
                    ])
                    .map_err(|e| e.to_string())?;
                if let Some(state) = checkpoint {
                    tx.prepare_cached(
                        "INSERT OR REPLACE INTO scan_state(path, checkpoint) VALUES (?1, ?2)",
                    )
                    .and_then(|mut stmt| stmt.execute(params![source.path, state]))
                    .map_err(|e| e.to_string())?;
                } else {
                    tx.prepare_cached("DELETE FROM scan_state WHERE path = ?1")
                        .and_then(|mut stmt| stmt.execute([source.path]))
                        .map_err(|e| e.to_string())?;
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
            Ok(inserted)
        })();
        batch.clear();
        match result {
            Ok(count) => stats.inserted += count,
            Err(e) => stats.errors.push(format!("{}: {e}", parser.id())),
        }
    }

    #[cfg(test)]
    pub(crate) fn apply_records(
        &mut self,
        agent: &str,
        records: &[UsageRecord],
        pricing: &Pricing,
    ) -> Result<usize, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let inserted = insert_records(&tx, &self.device_id, agent, records, pricing)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(inserted)
    }
}

fn insert_records(
    tx: &Connection,
    device_id: &str,
    agent: &str,
    records: &[UsageRecord],
    pricing: &Pricing,
) -> Result<usize, String> {
    let mut inserted = 0usize;
    // Prior OpenCode scans treated the tool name "skill" as a generic tool,
    // including failed calls. Revisit just those turns even when no skill succeeded.
    let mut legacy = std::collections::HashSet::new();
    if agent == "opencode" {
        let mut stmt = tx
            .prepare("SELECT usage_id FROM turn_tools WHERE kind = 'tool' AND name = 'skill'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        legacy = rows.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    }
    let mut previous_path = None;
    let mut project_id = None;
    let mut labels = std::collections::HashMap::new();
    let mut usage = tx.prepare_cached(
            "INSERT OR IGNORE INTO usage(id, device_id, agent, session_id, turn_key, ts_ms, day, tz_off_min,
               project_id, model_raw, model, input, output, cache_read, cache_write, reasoning, cost_micros, cost_source)
             VALUES (?1, ?18, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)"
        ).map_err(|e| e.to_string())?;
    let mut tools = tx.prepare_cached(
            "INSERT OR REPLACE INTO turn_tools(usage_id, ord, kind, name, server, count) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
        ).map_err(|e| e.to_string())?;
    for rec in records {
        let (cost_micros, cost_source) = match rec.reported_cost_micros {
            Some(c) => (c, "reported"),
            None => match pricing.cost_micros(
                &rec.model_raw,
                rec.input,
                rec.output,
                rec.cache_read,
                rec.cache_write,
            ) {
                Some(c) => (c, "priced"),
                None => (0, "unpriced"),
            },
        };
        let (day, tz_off_min) = local_day(rec.ts_ms);
        // Consecutive turns usually share one project. Keep the last label for
        // each ID even when the same path is spelled with different casing.
        if previous_path != rec.project_path.as_deref() {
            previous_path = rec.project_path.as_deref();
            project_id = previous_path.and_then(project_key).map(|(id, label)| {
                labels.insert(id.clone(), label);
                id
            });
        }
        let changed = usage
            .execute(params![
                rec.id,
                agent,
                rec.session_id,
                rec.turn_key,
                rec.ts_ms,
                day,
                tz_off_min,
                project_id,
                rec.model_raw,
                wt_core::canonical_model(&rec.model_raw),
                rec.input as i64,
                rec.output as i64,
                rec.cache_read as i64,
                rec.cache_write as i64,
                rec.reasoning as i64,
                cost_micros,
                cost_source,
                device_id
            ])
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            if (legacy.contains(&rec.id)
                || rec
                    .tools
                    .iter()
                    .any(|tool| tool.kind == wt_core::ToolKind::Skill && tool.name != "unknown"))
                && sync::upgrade_skills(tx, &rec.id, device_id, &sync::tool_counts(&rec.tools))?
            {
                // Only corrected records need to be sent again.
                tx.execute("DELETE FROM sync_exported WHERE usage_id = ?1", [&rec.id])
                    .map_err(|e| e.to_string())?;
            }
            continue;
        }
        inserted += 1;
        for (ord, (tool, count)) in wt_core::ToolUse::dedupe(rec.tools.clone())
            .into_iter()
            .enumerate()
        {
            tools
                .execute(params![
                    rec.id,
                    ord as i64,
                    tool.kind.as_str(),
                    tool.name,
                    tool.server,
                    count as i64
                ])
                .map_err(|e| e.to_string())?;
        }
    }
    let mut project = tx.prepare_cached(
            "INSERT INTO projects(project_id, label) VALUES (?1, ?2)
             ON CONFLICT(project_id) DO UPDATE SET label = excluded.label WHERE label != excluded.label"
        ).map_err(|e| e.to_string())?;
    for (id, label) in labels {
        project
            .execute(params![id, label])
            .map_err(|e| e.to_string())?;
    }
    Ok(inserted)
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn random_bytes(n: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).map_err(|e| format!("random: {e}"))?;
    Ok(buf)
}

/// Machine name without the macOS `.local` suffix, bounded for display.
pub fn hostname() -> String {
    let raw = hostname::get()
        .ok()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_default();
    let trimmed = raw.trim().trim_end_matches(".local");
    if trimmed.is_empty() {
        if cfg!(target_os = "macos") {
            "Mac".to_string()
        } else if cfg!(windows) {
            "PC".to_string()
        } else {
            "Device".to_string()
        }
    } else {
        trimmed.chars().take(40).collect()
    }
}

fn platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        std::env::consts::OS
    }
}

fn meta_get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
        r.get(0)
    })
    .optional()
    .ok()
    .flatten()
}

fn ensure_device_identity(conn: &Connection) -> Result<String, String> {
    if let Some(id) = meta_get(conn, "device_id")
        && id.len() == 32
    {
        return Ok(id);
    }
    let id = hex_encode(&random_bytes(16)?);
    conn.execute(
        "INSERT INTO meta(key, value) VALUES ('device_id', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![id],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO meta(key, value) VALUES ('device_name', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![hostname()],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

fn device_name(conn: &Connection) -> String {
    meta_get(conn, "device_name")
        .filter(|n| !n.is_empty())
        .unwrap_or_else(hostname)
}

fn local_day(ts_ms: i64) -> (String, i64) {
    match Local.timestamp_millis_opt(ts_ms).single() {
        Some(dt) => (
            dt.format("%Y-%m-%d").to_string(),
            i64::from(dt.offset().local_minus_utc() / 60),
        ),
        None => ("1970-01-01".to_string(), 0),
    }
}

fn source_stamp(path: &Path) -> std::io::Result<(i64, i64)> {
    let main = std::fs::metadata(path)?;
    let mut stamp = (mtime_ns(&main), main.len() as i64);
    // SQLite can commit to the WAL without touching the database file.
    if path
        .extension()
        .is_some_and(|ext| ext == "db" || ext == "sqlite")
    {
        let mut wal = path.as_os_str().to_owned();
        wal.push("-wal");
        match std::fs::metadata(wal) {
            Ok(meta) => {
                stamp.0 = stamp.0.wrapping_add(mtime_ns(&meta));
                stamp.1 += meta.len() as i64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(stamp)
}

#[cfg(unix)]
fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    use std::os::unix::fs::MetadataExt;
    m.mtime() * 1_000_000_000 + m.mtime_nsec()
}

#[cfg(not(unix))]
fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    use std::time::UNIX_EPOCH;
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
#[test]
fn failed_source_rolls_back_its_rows_and_retries_without_losing_other_files() {
    use wt_parsers::{Parser, codex::Codex};

    let mut store = Store::open(Path::new(":memory:")).unwrap();
    let parser = Codex;
    let pricing = Pricing::bundled();
    let mut stats = ScanStats::default();
    let source = |path: &str, ids: &[&str]| Source {
        path: path.to_owned(),
        mtime_ns: 1,
        size: 1,
        parsed: Ok(wt_parsers::Parsed {
            records: ids
                .iter()
                .map(|id| UsageRecord {
                    id: id.to_string(),
                    agent: parser.id(),
                    session_id: path.to_string(),
                    turn_key: id.to_string(),
                    ts_ms: 1,
                    project_path: None,
                    model_raw: "test".into(),
                    input: 1,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    reasoning: 0,
                    reported_cost_micros: None,
                    tools: Vec::new(),
                })
                .collect(),
            checkpoint: Some("saved".into()),
        }),
    };
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER fail_insert BEFORE INSERT ON usage WHEN NEW.id = 'bad'
         BEGIN SELECT RAISE(ABORT, 'test error'); END;",
        )
        .unwrap();
    let mut batch = vec![
        source("first", &["good"]),
        source("second", &["partial", "bad"]),
    ];
    store.write_batch(&parser, &mut batch, &pricing, &mut stats);
    assert_eq!(stats.inserted, 1);
    assert_eq!(stats.errors.len(), 1);
    assert!(store.previous_source("second", &parser).is_none());
    assert_eq!(
        store
            .previous_source("first", &parser)
            .unwrap()
            .checkpoint
            .as_deref(),
        Some("saved")
    );
    store
        .conn
        .execute_batch("DROP TRIGGER fail_insert")
        .unwrap();
    batch.push(source("second", &["partial", "bad"]));
    store.write_batch(&parser, &mut batch, &pricing, &mut stats);
    assert_eq!(stats.inserted, 3);
}

#[cfg(test)]
#[test]
fn sqlite_source_detects_wal_only_writes() {
    let path = std::env::temp_dir().join(format!("wt-wal-{}.db", std::process::id()));
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(x)")
        .unwrap();
    let before = source_stamp(&path).unwrap();
    db.execute("INSERT INTO t VALUES (1)", []).unwrap();
    assert_ne!(source_stamp(&path).unwrap(), before);
    drop(db);
    std::fs::remove_file(path).unwrap();
}
