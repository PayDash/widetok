//! Local SQLite store: schema, incremental ingest from parser sources, reports.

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
CREATE TABLE IF NOT EXISTS turn_tools (
  usage_id TEXT NOT NULL,
  ord INTEGER NOT NULL,
  kind TEXT NOT NULL,
  name TEXT NOT NULL,
  server TEXT,
  count INTEGER NOT NULL,
  PRIMARY KEY (usage_id, ord)
) WITHOUT ROWID;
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

pub struct Store {
    conn: Connection,
    device_id: String,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create dir: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("open db: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| e.to_string())?;
        conn.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO meta(key, value) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![SCHEMA_VERSION.to_string()],
        )
        .map_err(|e| e.to_string())?;
        let device_id = ensure_device_identity(&conn)?;
        // Pre-identity databases tagged local rows with the literal 'local'.
        conn.execute(
            "UPDATE usage SET device_id = ?1 WHERE device_id = 'local'",
            params![device_id],
        )
        .map_err(|e| e.to_string())?;
        let name = device_name(&conn);
        conn.execute(
            "INSERT INTO devices(device_id, name, platform, last_seen_ms, is_local)
             VALUES (?1, ?2, ?3, ?4, 1)
             ON CONFLICT(device_id) DO UPDATE SET
               name = excluded.name, platform = excluded.platform,
               last_seen_ms = excluded.last_seen_ms, is_local = 1",
            params![device_id, name, platform(), now_ms()],
        )
        .map_err(|e| e.to_string())?;
        Ok(Store { conn, device_id })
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
            for file in parser.files() {
                stats.files_seen += 1;
                let path = file.to_string_lossy().to_string();
                let (mtime_ns, size) = match std::fs::metadata(&file) {
                    Ok(m) => (mtime_ns(&m), m.len() as i64),
                    Err(_) => continue,
                };
                if !full && self.source_fresh(&path, mtime_ns, size, parser.version()) {
                    stats.files_skipped += 1;
                    continue;
                }
                stats.files_parsed += 1;
                match parser.parse(&file) {
                    Ok(records) => {
                        stats.records += records.len();
                        match self.apply_records(parser.id(), &records, pricing) {
                            Ok(n) => stats.inserted += n,
                            Err(e) => {
                                stats.errors.push(format!("{path}: {e}"));
                                self.record_source(
                                    &path,
                                    parser.id(),
                                    mtime_ns,
                                    size,
                                    parser.version(),
                                    Some(&e),
                                );
                                continue;
                            }
                        }
                        self.record_source(
                            &path,
                            parser.id(),
                            mtime_ns,
                            size,
                            parser.version(),
                            None,
                        );
                    }
                    Err(e) => {
                        stats.errors.push(format!("{path}: {e}"));
                        self.record_source(
                            &path,
                            parser.id(),
                            mtime_ns,
                            size,
                            parser.version(),
                            Some(&e),
                        );
                    }
                }
            }
        }
        stats
    }

    /// Recomputes cost for every row that was priced by us (not reported by the agent).
    pub fn reprice(&mut self, pricing: &Pricing) -> Result<usize, String> {
        let rows: Vec<(String, String, u64, u64, u64, u64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, model_raw, input, output, cache_read, cache_write FROM usage WHERE cost_source != 'reported'")
                .map_err(|e| e.to_string())?;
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
            mapped.flatten().collect()
        };
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut changed = 0usize;
        for (id, model, input, output, cache_read, cache_write) in rows {
            let (cost, source) =
                match pricing.cost_micros(&model, input, output, cache_read, cache_write) {
                    Some(c) => (c, "priced"),
                    None => (0, "unpriced"),
                };
            changed += tx
                .execute(
                    "UPDATE usage SET cost_micros = ?2, cost_source = ?3 WHERE id = ?1",
                    params![id, cost, source],
                )
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(changed)
    }

    fn source_fresh(&self, path: &str, mtime_ns: i64, size: i64, version: u32) -> bool {
        self.conn
            .query_row(
                "SELECT mtime_ns, size, parser_version FROM sources WHERE path = ?1 AND error IS NULL",
                params![path],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
            )
            .optional()
            .ok()
            .flatten()
            .is_some_and(|(m, s, v)| m == mtime_ns && s == size && v == i64::from(version))
    }

    fn record_source(
        &self,
        path: &str,
        agent: &str,
        mtime_ns: i64,
        size: i64,
        version: u32,
        error: Option<&str>,
    ) {
        let _ = self.conn.execute(
            "INSERT INTO sources(path, agent, mtime_ns, size, parser_version, error, parsed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(path) DO UPDATE SET agent=excluded.agent, mtime_ns=excluded.mtime_ns, size=excluded.size,
               parser_version=excluded.parser_version, error=excluded.error, parsed_at=excluded.parsed_at",
            params![path, agent, mtime_ns, size, i64::from(version), error, now_ms()],
        );
    }

    pub(crate) fn apply_records(
        &mut self,
        agent: &str,
        records: &[UsageRecord],
        pricing: &Pricing,
    ) -> Result<usize, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut inserted = 0usize;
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
            let project = rec.project_path.as_deref().and_then(project_key);
            let (project_id, label) = match &project {
                Some((id, label)) => (Some(id.as_str()), Some(label.as_str())),
                None => (None, None),
            };
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO usage(id, device_id, agent, session_id, turn_key, ts_ms, day, tz_off_min,
                       project_id, model_raw, model, input, output, cache_read, cache_write, reasoning, cost_micros, cost_source)
                     VALUES (?1, ?18, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                    params![
                        rec.id, agent, rec.session_id, rec.turn_key, rec.ts_ms, day, tz_off_min,
                        project_id, rec.model_raw, wt_core::canonical_model(&rec.model_raw),
                        rec.input as i64, rec.output as i64, rec.cache_read as i64, rec.cache_write as i64,
                        rec.reasoning as i64, cost_micros, cost_source, self.device_id
                    ],
                )
                .map_err(|e| e.to_string())?;
            if let (Some(id), Some(label)) = (project_id, label) {
                tx.execute(
                    "INSERT INTO projects(project_id, label) VALUES (?1, ?2)
                     ON CONFLICT(project_id) DO UPDATE SET label = excluded.label",
                    params![id, label],
                )
                .map_err(|e| e.to_string())?;
            }
            if changed == 0 {
                continue;
            }
            inserted += 1;
            for (ord, (tool, count)) in wt_core::ToolUse::dedupe(rec.tools.clone())
                .into_iter()
                .enumerate()
            {
                tx.execute(
                    "INSERT OR REPLACE INTO turn_tools(usage_id, ord, kind, name, server, count) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![rec.id, ord as i64, tool.kind.as_str(), tool.name, tool.server, count as i64],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(inserted)
    }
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
