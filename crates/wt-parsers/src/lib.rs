//! Agent log parsers. Every parser turns agent-native logs into `UsageRecord`s
//! with deterministic ids; re-parsing the same source never duplicates a record.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use wt_core::{ToolUse, UsageRecord};

pub mod claude;
pub mod codex;
pub mod omp;
pub mod opencode;
pub mod zcode;

pub struct Parsed {
    pub records: Vec<UsageRecord>,
    pub checkpoint: Option<String>,
}

pub trait Parser: Send + Sync {
    fn id(&self) -> &'static str;
    /// Bump when parsing logic changes; the store invalidates checkpoints.
    fn version(&self) -> u32 {
        2
    }
    /// Source files/databases currently present on disk.
    fn files(&self) -> Vec<PathBuf>;
    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String>;

    /// Parsers that can safely resume an appended file may persist their context.
    fn scan(&self, path: &Path, _checkpoint: Option<&str>) -> Result<Parsed, String> {
        Ok(Parsed {
            records: self.parse(path)?,
            checkpoint: None,
        })
    }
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

#[derive(serde::Serialize, serde::Deserialize)]
struct LogCheckpoint<S> {
    offset: u64,
    digest: String,
    state: S,
}

/// Resume only after verifying the entire prefix. A larger file might be a
/// replacement, and a writer can leave the last JSON line unfinished.
fn scan_lines<S: serde::Serialize + serde::de::DeserializeOwned>(
    path: &Path,
    previous: Option<&str>,
    mut state: S,
    mut parse: impl FnMut(&mut S, &str) -> Result<(), String>,
) -> Result<(S, Option<String>), String> {
    let mut file = File::open(path).map_err(|e| format!("open: {e}"))?;
    let compressed = path.extension().is_some_and(|e| e == "zst");
    let mut hash = blake3::Hasher::new();
    let mut offset = 0;
    if !compressed
        && let Some(saved) = previous.and_then(|s| serde_json::from_str::<LogCheckpoint<S>>(s).ok())
    {
        hash.update_reader((&mut file).take(saved.offset))
            .map_err(|e| e.to_string())?;
        if file.stream_position().map_err(|e| e.to_string())? == saved.offset
            && hash.finalize().to_hex().as_str() == saved.digest
        {
            state = saved.state;
            offset = saved.offset;
        } else {
            file.rewind().map_err(|e| e.to_string())?;
            hash.reset();
        }
    }
    let mut reader: Box<dyn BufRead> = if compressed {
        let dec = zstd::stream::read::Decoder::new(file).map_err(|e| format!("zstd: {e}"))?;
        Box::new(BufReader::new(dec))
    } else {
        Box::new(BufReader::with_capacity(64 * 1024, file))
    };
    let mut complete = true;
    let mut buffer = String::new();
    while reader
        .read_line(&mut buffer)
        .map_err(|e| format!("read: {e}"))?
        != 0
    {
        complete = buffer.ends_with('\n');
        if !compressed {
            offset += buffer.len() as u64;
            hash.update(buffer.as_bytes());
        }
        let line = buffer.trim();
        if !line.is_empty() {
            parse(&mut state, line)?;
        }
        buffer.clear();
    }
    if compressed || !complete {
        return Ok((state, None));
    }
    let saved = LogCheckpoint {
        offset,
        digest: hash.finalize().to_hex().to_string(),
        state: &state,
    };
    let checkpoint = serde_json::to_string(&saved).map_err(|e| e.to_string())?;
    Ok((state, Some(checkpoint)))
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

fn skill_path(path: &str) -> Option<&str> {
    let mut parts = path.rsplit(['/', '\\']);
    if parts.next() != Some("SKILL.md") {
        return None;
    }
    parts
        .next()
        .filter(|name| !name.is_empty() && !matches!(*name, "." | ".."))
}

/// Recognize an explicit read of a skill definition, never a mention in prose,
/// a search, or a command that writes to the file.
fn shell_skill(cmd: &str) -> Option<&str> {
    if cmd.contains([';', '|', '&', '>', '<', '\n', '$', '`']) {
        return None;
    }
    let mut words = cmd.split_whitespace();
    let mut command = words.next()?;
    if command == "rtk" {
        command = words.next()?;
        if command == "proxy" {
            command = words.next()?;
        }
    }
    if !matches!(
        command,
        "cat" | "head" | "tail" | "bat" | "read" | "Get-Content" | "sed"
    ) {
        return None;
    }
    let path = words.last()?.trim_matches(['\'', '"']);
    skill_path(path)
}

/// Extract only a display name from a structured invocation. Never store the arguments.
fn tool(name: &str, input: &serde_json::Value) -> ToolUse {
    let arg = match name {
        "Skill" | "skill" => input.get("skill").or_else(|| input.get("name")),
        "Task" | "Agent" => input.get("subagent_type"),
        "Bash" | "bash" | "shell" => {
            if let Some(skill) = shell_skill(s(input.get("command"))) {
                return ToolUse::classify("Skill", Some(skill));
            }
            input.get("command")
        }
        "read" | "Read" | "read_file" => {
            let path = s(input
                .get("file_path")
                .or_else(|| input.get("filePath"))
                .or_else(|| input.get("path")));
            if let Some(skill) = skill_path(path) {
                return ToolUse::classify("Skill", Some(skill));
            }
            None
        }
        _ => None,
    };
    ToolUse::classify(name, arg.and_then(|v| v.as_str()))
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

#[cfg(test)]
mod skill_tests {
    use super::*;

    #[test]
    fn detects_explicit_reads_only() {
        assert_eq!(
            shell_skill("rtk proxy cat /tmp/skills/review/SKILL.md"),
            Some("review")
        );
        assert_eq!(
            shell_skill("sed -n '1,50p' ./skills/docs/SKILL.md"),
            Some("docs")
        );
        assert_eq!(shell_skill("echo /tmp/skills/review/SKILL.md"), None);
        assert_eq!(shell_skill("cat foo > /tmp/skills/review/SKILL.md"), None);
        assert_eq!(
            shell_skill("rg -n 'skill' /tmp/skills/review/SKILL.md"),
            None
        );
        let read = tool(
            "Read",
            &serde_json::json!({"file_path":r"C:\skills\design\SKILL.md"}),
        );
        assert_eq!(read.name, "design");
        assert_eq!(read.kind, wt_core::ToolKind::Skill);
    }
}
