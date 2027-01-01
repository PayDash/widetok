//! Codex CLI rollouts. `token_usage_record` entries carry per-response usage
//! directly; older rollouts only have cumulative `token_count` events, whose
//! `last_token_usage` is the per-response delta. Tool calls seen since the
//! previous usage entry are attributed to it.

use crate::{Parser, home, iso_ms, jsonl_files, parse_json, s, u};

use std::path::{Path, PathBuf};
use wt_core::{ToolKind, ToolUse, UsageRecord, record_id};

pub struct Codex;

#[derive(Debug, Clone)]
pub struct CodexAllowance {
    pub plan: String,
    pub observed_ms: i64,
    pub windows: Vec<LimitWindow>,
}

#[derive(Debug, Clone)]
pub struct LimitWindow {
    pub minutes: u64,
    pub used_percent: f64,
    pub reset_ms: Option<i64>,
}

fn allowance(line: &str) -> Option<CodexAllowance> {
    if !line.contains("rate_limits") {
        return None;
    }
    let event = parse_json(line)?;
    let payload = event.get("payload")?;
    if s(event.get("type")) != "event_msg" || s(payload.get("type")) != "token_count" {
        return None;
    }
    let limits = payload.get("rate_limits")?;
    let id = s(limits.get("limit_id"));
    if !id.is_empty() && id != "codex" {
        return None;
    }
    let windows: Vec<_> = ["primary", "secondary"]
        .into_iter()
        .filter_map(|key| {
            let window = limits.get(key)?;
            let used_percent = window.get("used_percent")?.as_f64()?;
            let minutes = window.get("window_minutes")?.as_u64()?;
            if minutes == 0 || used_percent < 0.0 {
                return None;
            }
            Some(LimitWindow {
                minutes,
                used_percent,
                reset_ms: window
                    .get("resets_at")
                    .and_then(|v| v.as_i64())
                    .filter(|t| *t > 0)
                    .and_then(|t| t.checked_mul(1000)),
            })
        })
        .collect();
    if windows.is_empty() {
        return None;
    }
    Some(CodexAllowance {
        plan: s(limits.get("plan_type")).to_string(),
        observed_ms: iso_ms(event.get("timestamp"))?,
        windows,
    })
}

/// Read the latest account snapshot without retaining prompts or credentials.
/// Newest rollouts usually have it in the final few lines.
pub fn latest_allowance() -> Option<CodexAllowance> {
    let mut files = Codex
        .files()
        .into_iter()
        .filter_map(|path| {
            let modified = path.metadata().ok()?.modified().ok()?;
            Some((modified, path))
        })
        .collect::<Vec<_>>();
    files.sort_unstable_by_key(|item| std::cmp::Reverse(item.0));
    for (_, path) in files {
        if let Some(snapshot) = file_allowance(&path) {
            return Some(snapshot);
        }
    }
    None
}

fn file_allowance(path: &Path) -> Option<CodexAllowance> {
    use std::io::{Read, Seek, SeekFrom};
    if path.extension().is_some_and(|ext| ext == "zst") {
        let mut latest = None;
        crate::scan_lines(path, None, (), |_, line| {
            if let Some(snapshot) = allowance(line) {
                latest = Some(snapshot);
            }
            Ok(())
        })
        .ok()?;
        return latest;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut end = size;
    let mut partial = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(64 * 1024);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut bytes = vec![0; (end - start) as usize];
        file.read_exact(&mut bytes).ok()?;
        bytes.extend_from_slice(&partial);
        let mut lines = bytes.split(|b| *b == b'\n');
        partial = lines.next()?.to_vec();
        for line in lines.rev() {
            if let Some(snapshot) = std::str::from_utf8(line).ok().and_then(allowance) {
                return Some(snapshot);
            }
        }
        end = start;
    }
    allowance(std::str::from_utf8(&partial).ok()?)
}

fn homes() -> Vec<PathBuf> {
    if let Some(h) = std::env::var_os("CODEX_HOME") {
        return vec![PathBuf::from(h)];
    }
    vec![home().join(".codex")]
}

fn is_rollout(name: &str) -> bool {
    name.starts_with("rollout-") && (name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
}

impl Parser for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn version(&self) -> u32 {
        4
    }

    fn files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for root in homes() {
            out.extend(jsonl_files(&root.join("sessions"), &is_rollout));
            out.extend(jsonl_files(&root.join("archived_sessions"), &is_rollout));
        }
        out.sort();
        out.dedup();
        out
    }

    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String> {
        Ok(self.scan(path, None)?.records)
    }

    fn scan(&self, path: &Path, checkpoint: Option<&str>) -> Result<crate::Parsed, String> {
        let mut pending: Vec<ToolUse> = Vec::new();
        let mut fallback_tools = Vec::new();
        let mut last_total = None;
        let mut primary: Vec<UsageRecord> = Vec::new();
        let mut fallback: Vec<UsageRecord> = Vec::new();
        let (session, checkpoint) =
            crate::scan_lines(path, checkpoint, Session::default(), |state, line| {
                state.ordinal += 1;
                let ordinal = state.ordinal;
                let Some(o) = parse_json(line) else {
                    return Ok(());
                };
                let pl = o.get("payload").unwrap_or(&serde_json::Value::Null);
                let ts = iso_ms(o.get("timestamp")).unwrap_or(0);
                match s(o.get("type")) {
                    "session_meta" => {
                        state.session_id = s(pl.get("session_id")).to_string();
                        if state.session_id.is_empty() {
                            state.session_id = s(pl.get("id")).to_string();
                        }
                        if let Some(c) = pl.get("cwd").and_then(|v| v.as_str()) {
                            state.cwd = Some(c.to_string());
                        }
                    }
                    "turn_context" => {
                        if let Some(m) = pl.get("model").and_then(|v| v.as_str()) {
                            state.model = m.to_string();
                        }
                    }
                    "response_item" => {
                        let tool = match s(pl.get("type")) {
                            "function_call" => {
                                let name = s(pl.get("name"));
                                let is_shell = name.contains("shell") || name.contains("exec");
                                let args = pl.get("arguments").and_then(|a| a.as_str());
                                Some(if is_shell {
                                    let cmd = args.and_then(extract_cmd);
                                    if let Some(skill) = cmd.as_deref().and_then(crate::shell_skill)
                                    {
                                        ToolUse::classify("Skill", Some(skill))
                                    } else {
                                        ToolUse {
                                            kind: ToolKind::Shell,
                                            name: cmd
                                                .as_deref()
                                                .and_then(wt_core::first_word)
                                                .unwrap_or(name)
                                                .to_string(),
                                            server: None,
                                        }
                                    }
                                } else {
                                    let input = args.and_then(parse_json).unwrap_or_default();
                                    crate::tool(name, &input)
                                })
                            }
                            "custom_tool_call" => Some(ToolUse::classify(s(pl.get("name")), None)),
                            "local_shell_call" => Some(ToolUse::new(ToolKind::Shell, "shell")),
                            "web_search_call" => Some(ToolUse::classify("web_search", None)),
                            _ => None,
                        };
                        if let Some(t) = tool {
                            if !state.primary {
                                fallback_tools.push(t.clone());
                            }
                            pending.push(t);
                        }
                    }
                    "token_usage_record" => {
                        let id_tail = {
                            let r = s(pl.get("response_id"));
                            if r.is_empty() {
                                format!("o{ordinal}")
                            } else {
                                r.to_string()
                            }
                        };
                        let Some(usage) = pl.get("usage") else {
                            return Ok(());
                        };
                        let rec = make_record(
                            &state.session_id,
                            &id_tail,
                            &state.model,
                            &state.cwd,
                            ts,
                            usage,
                            std::mem::take(&mut pending),
                        );
                        if let Some(r) = rec {
                            state.primary = true;
                            primary.push(r);
                        }
                    }
                    "event_msg" if !state.primary && s(pl.get("type")) == "token_count" => {
                        let Some(last) = pl.get("info").and_then(|i| i.get("last_token_usage"))
                        else {
                            return Ok(());
                        };
                        // Codex may repeat the last usage when reporting rate limits.
                        if let Some(total) = pl["info"].get("total_token_usage") {
                            if last_total.as_ref() == Some(total) {
                                return Ok(());
                            }
                            last_total = Some(total.clone());
                        }
                        let rec = make_record(
                            &state.session_id,
                            &format!("o{ordinal}"),
                            &state.model,
                            &state.cwd,
                            ts,
                            last,
                            std::mem::take(&mut fallback_tools),
                        );
                        if let Some(r) = rec {
                            fallback.push(r);
                        }
                    }
                    _ => {}
                }
                Ok(())
            })?;
        let checkpoint = checkpoint.filter(|_| session.primary && pending.is_empty());
        Ok(crate::Parsed {
            records: if session.primary { primary } else { fallback },
            checkpoint,
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    primary: bool,
    session_id: String,
    cwd: Option<String>,
    model: String,
    ordinal: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            primary: false,
            session_id: String::new(),
            cwd: None,
            model: "unknown".into(),
            ordinal: 0,
        }
    }
}

fn extract_cmd(args: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(args).ok()?;
    if let Some(arr) = v.get("cmd").and_then(|c| c.as_array()) {
        return Some(
            arr.iter()
                .filter_map(|x| x.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    v.get("command")
        .or_else(|| v.get("cmd"))
        .and_then(|c| c.as_str())
        .map(str::to_string)
}

#[allow(clippy::too_many_arguments)]
fn make_record(
    session_id: &str,
    id_tail: &str,
    model: &str,
    cwd: &Option<String>,
    ts: i64,
    usage: &serde_json::Value,
    tools: Vec<ToolUse>,
) -> Option<UsageRecord> {
    let raw_input = u(usage.get("input_tokens"));
    let cached = u(usage.get("cached_input_tokens"));
    let cache_write = u(usage.get("cache_write_input_tokens"));
    let output = u(usage.get("output_tokens"));
    let reasoning = u(usage.get("reasoning_output_tokens"));
    let input = raw_input.saturating_sub(cached + cache_write);
    if input + output + cached + cache_write == 0 {
        return None;
    }
    let session = if session_id.is_empty() {
        "unknown"
    } else {
        session_id
    };
    Some(UsageRecord {
        id: record_id(&["codex", session, id_tail]),
        agent: "codex",
        session_id: session.to_string(),
        turn_key: id_tail.to_string(),
        ts_ms: ts,
        project_path: cwd.clone(),
        model_raw: model.to_string(),
        input,
        output,
        cache_read: cached,
        cache_write,
        reasoning,
        reported_cost_micros: None,
        tools,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowance_uses_latest_snapshot_even_when_usage_is_unchanged() {
        let dir = crate::testutil::temp_dir("codex-allowance");
        let file = dir.join("rollout-test.jsonl");
        let snapshot = r#"{"type":"event_msg","timestamp":"2026-12-24T07:24:44Z","payload":{"type":"token_count","rate_limits":{"limit_id":"codex","plan_type":"plus","primary":{"window_minutes":300,"used_percent":63.5,"resets_at":1798500297},"secondary":{"window_minutes":10080,"used_percent":41}}}}"#;
        std::fs::write(
            &file,
            format!(
                "{}\n{}\n{}\n{{",
                snapshot.replace("63.5", "40.0"),
                snapshot,
                "x".repeat(66000)
            ),
        )
        .unwrap();
        let latest = file_allowance(&file).unwrap();
        assert_eq!(latest.plan, "plus");
        assert_eq!(latest.windows[0].used_percent, 63.5);
        assert_eq!(latest.windows[0].reset_ms, Some(1798500297000));
        assert_eq!(latest.windows[1].minutes, 10080);
        assert!(allowance(&snapshot.replace("codex", "other")).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resumed_rollouts_match_full_parsing_and_reject_rewritten_prefixes() {
        let dir = crate::testutil::temp_dir("codex-resume");
        let file = dir.join("rollout-test.jsonl");
        let meta = r#"{"type":"session_meta","payload":{"id":"demo","cwd":"C:\\work"}}"#;
        let context = r#"{"type":"turn_context","payload":{"model":"gpt-5-codex"}}"#;
        let usage = r#"{"type":"token_usage_record","payload":{"usage":{"input_tokens":42}}}"#;
        let tool = r#"{"type":"response_item","payload":{"type":"local_shell_call"}}"#;
        let prefix = format!("{meta}\n{context}\n{usage}\n");
        std::fs::write(&file, &prefix).unwrap();
        let first = Codex.scan(&file, None).unwrap();
        let checkpoint = first.checkpoint.as_deref().unwrap();
        std::fs::write(&file, format!("{prefix}{tool}\n{{")).unwrap();
        let partial = Codex.scan(&file, Some(checkpoint)).unwrap();
        assert!(partial.records.is_empty());
        assert!(partial.checkpoint.is_none());
        let complete = format!("{prefix}{tool}\n{usage}\n");
        std::fs::write(&file, &complete).unwrap();
        let resumed = Codex.scan(&file, Some(checkpoint)).unwrap();
        let full = Codex.parse(&file).unwrap();
        assert_eq!(resumed.records, full[1..]);
        assert_eq!(resumed.records[0].tools.len(), 1);
        std::fs::write(&file, complete.replace("demo", "next")).unwrap();
        let replaced = Codex.scan(&file, Some(checkpoint)).unwrap();
        assert_eq!(replaced.records, Codex.parse(&file).unwrap());
        assert_eq!(replaced.records.len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_usage_records_and_attributes_tools() {
        let dir = crate::testutil::temp_dir("codex");
        let file = dir.join("rollout-test.jsonl");
        std::fs::write(
            &file,
            [
                r#"{"timestamp":"2026-12-24T07:24:37.268Z","type":"session_meta","payload":{"session_id":"sess-1","cwd":"C:\\repo\\demo"}}"#,
                r#"{"timestamp":"2026-12-24T07:24:39.753Z","type":"turn_context","payload":{"model":"gpt-5-codex"}}"#,
                r#"{"timestamp":"2026-12-24T07:24:40.000Z","type":"response_item","payload":{"type":"function_call","name":"exec_command","arguments":"{\"cmd\":[\"cargo\",\"test\"]}"}}"#,
                r#"{"timestamp":"2026-12-24T07:24:44.583Z","type":"token_usage_record","payload":{"session_id":"sess-1","response_id":"resp_1","usage":{"input_tokens":12109,"cached_input_tokens":11000,"cache_write_input_tokens":0,"output_tokens":73,"reasoning_output_tokens":69,"total_tokens":12182}}}"#,
                r#"{"timestamp":"2026-12-24T07:24:44.608Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":12109,"cached_input_tokens":11000,"output_tokens":73,"reasoning_output_tokens":69}}}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        let recs = Codex.parse(&file).unwrap();
        assert_eq!(recs.len(), 1, "usage record preferred over token_count");
        let r = &recs[0];
        assert_eq!(r.model_raw, "gpt-5-codex");
        assert_eq!(r.input, 1109);
        assert_eq!(r.cache_read, 11000);
        assert_eq!(r.output, 73);
        assert_eq!(r.reasoning, 69);
        assert_eq!(r.ts_ms, 1798097084583);
        assert_eq!(r.project_path.as_deref(), Some("C:\\repo\\demo"));
        assert_eq!(r.tools.len(), 1);
        assert_eq!(r.tools[0].kind, ToolKind::Shell);
        assert_eq!(r.tools[0].name, "cargo");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn falls_back_to_token_count_when_no_usage_records() {
        let dir = crate::testutil::temp_dir("codex2");
        let file = dir.join("rollout-old.jsonl");
        std::fs::write(
            &file,
            [
                r#"{"timestamp":"2026-12-24T07:24:37.268Z","type":"session_meta","payload":{"id":"sess-2","cwd":"C:/x"}}"#,
                r#"{"type":"response_item","payload":{"type":"function_call","name":"read"}}"#,
                r#"{"timestamp":"2026-12-24T07:24:44.608Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":10},"last_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":10,"reasoning_output_tokens":4}}}}"#,
                r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":10},"last_token_usage":{"input_tokens":100,"output_tokens":10}}}}"#,
                r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":200},"last_token_usage":{"input_tokens":100}}}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        let recs = Codex.parse(&file).unwrap();
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].tools.len(), 1);
        assert!(recs[1].tools.is_empty());
        assert_eq!(recs[0].input, 100);
        assert_eq!(recs[0].output, 10);
        assert_eq!(recs[0].model_raw, "unknown");
        let _ = std::fs::remove_dir_all(dir);
    }
}
