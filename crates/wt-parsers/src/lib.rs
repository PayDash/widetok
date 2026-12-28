//! Agent log parsers. Every parser turns agent-native logs into `UsageRecord`s
//! with deterministic ids; re-parsing the same source never duplicates a record.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use wt_core::UsageRecord;

pub mod claude;
pub mod codex;
pub mod omp;
pub mod opencode;
pub mod zcode;

pub trait Parser: Send + Sync {
    fn id(&self) -> &'static str;
    /// Bump when parsing logic changes; the store invalidates checkpoints.
    fn version(&self) -> u32 {
        1
    }
    /// Source files/databases currently present on disk.
    fn files(&self) -> Vec<PathBuf>;
    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String>;
}

pub fn all() -> Vec<Box<dyn Parser>> {
    vec![
        Box::new(zcode::ZCode),
        Box::new(opencode::OpenCode),
        Box::new(omp::Omp),
        Box::new(omp::Pi),
        Box::new(codex::Codex),
        Box::new(claude::Claude),
    ]
}

/// Agent-specific roots so callers (store, tests) agree on discovery.
pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn jsonl_files(root: &Path, predicate: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    if !root.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if predicate(&name) {
            out.push(entry.into_path());
        }
    }
    out.sort();
    out
}

/// Streams lines from plain or zstd-compressed text files.
pub(crate) fn for_each_line(
    path: &Path,
    mut f: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let file = File::open(path).map_err(|e| format!("open: {e}"))?;
    let reader: Box<dyn BufRead> = if path.extension().is_some_and(|e| e == "zst") {
        let dec = zstd::stream::read::Decoder::new(file).map_err(|e| format!("zstd: {e}"))?;
        Box::new(BufReader::new(dec))
    } else {
        Box::new(BufReader::new(file))
    };
    for line in reader.lines() {
        let line = line.map_err(|e| format!("read: {e}"))?;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        f(line)?;
    }
    Ok(())
}

pub(crate) fn parse_json(line: &str) -> Option<serde_json::Value> {
    serde_json::from_str(line).ok()
}

pub(crate) fn u(v: Option<&serde_json::Value>) -> u64 {
    match v {
        Some(serde_json::Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_i64().map(|x| x.max(0) as u64))
            .or_else(|| n.as_f64().map(|x| x.max(0.0) as u64))
            .unwrap_or(0),
        Some(serde_json::Value::String(s)) => {
            s.parse::<f64>().map(|x| x.max(0.0) as u64).unwrap_or(0)
        }
        _ => 0,
    }
}

pub(crate) fn f(v: Option<&serde_json::Value>) -> Option<f64> {
    match v {
        Some(serde_json::Value::Number(n)) => n.as_f64(),
        Some(serde_json::Value::String(s)) => s.parse::<f64>().ok(),
        _ => None,
    }
}

pub(crate) fn s(v: Option<&serde_json::Value>) -> &str {
    v.and_then(|x| x.as_str()).unwrap_or("")
}

pub(crate) fn iso_ms(v: Option<&serde_json::Value>) -> Option<i64> {
    let raw = v.and_then(|x| x.as_str())?;
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// Epoch milliseconds, tolerating values that were stored as seconds.
pub(crate) fn epoch_ms(raw: i64) -> i64 {
    if raw > 0 && raw < 100_000_000_000 {
        raw * 1000
    } else {
        raw
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::PathBuf;

    pub fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wt-parser-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
