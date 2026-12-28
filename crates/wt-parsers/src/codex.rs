//! Codex CLI rollouts. `token_usage_record` entries carry per-response usage
//! directly; older rollouts only have cumulative `token_count` events, whose
//! `last_token_usage` is the per-response delta. Tool calls seen since the
//! previous usage entry are attributed to it.

use crate::{Parser, for_each_line, home, iso_ms, jsonl_files, parse_json, s, u};
use std::path::{Path, PathBuf};
use wt_core::{ToolKind, ToolUse, UsageRecord, record_id};

pub struct Codex;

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
        2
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
        let mut session_id = String::new();
        let mut cwd: Option<String> = None;
        let mut model = String::from("unknown");
        let mut pending: Vec<ToolUse> = Vec::new();
        let mut primary: Vec<UsageRecord> = Vec::new();
        let mut fallback: Vec<UsageRecord> = Vec::new();
        let mut ordinal: u64 = 0;

        for_each_line(path, |line| {
            ordinal += 1;
            let Some(o) = parse_json(line) else {
                return Ok(());
            };
            let pl = o.get("payload").unwrap_or(&serde_json::Value::Null);
            let ts = iso_ms(o.get("timestamp")).unwrap_or(0);
            match s(o.get("type")) {
                "session_meta" => {
                    session_id = s(pl.get("session_id")).to_string();
                    if session_id.is_empty() {
                        session_id = s(pl.get("id")).to_string();
                    }
                    if let Some(c) = pl.get("cwd").and_then(|v| v.as_str()) {
                        cwd = Some(c.to_string());
                    }
                }
                "turn_context" => {
                    if let Some(m) = pl.get("model").and_then(|v| v.as_str()) {
                        model = m.to_string();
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
                                ToolUse {
                                    kind: ToolKind::Shell,
                                    name: cmd
                                        .as_deref()
                                        .and_then(wt_core::first_word)
                                        .unwrap_or(name)
                                        .to_string(),
                                    server: None,
                                }
                            } else {
                                ToolUse::classify(name, None)
                            })
                        }
                        "custom_tool_call" => Some(ToolUse::classify(s(pl.get("name")), None)),
                        "local_shell_call" => Some(ToolUse::new(ToolKind::Shell, "shell")),
                        "web_search_call" => Some(ToolUse::classify("web_search", None)),
                        _ => None,
                    };
                    if let Some(t) = tool {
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
                        &session_id,
                        &id_tail,
                        &model,
                        &cwd,
                        ts,
                        usage,
                        std::mem::take(&mut pending),
                    );
                    if let Some(r) = rec {
                        primary.push(r);
                    }
                }
                "event_msg" if s(pl.get("type")) == "token_count" => {
                    let Some(last) = pl.get("info").and_then(|i| i.get("last_token_usage")) else {
                        return Ok(());
                    };
                    // Carry pending tools forward: a later token_usage_record
                    // would own them, so only fold them into fallback records.
                    let rec = make_record(
                        &session_id,
                        &format!("o{ordinal}"),
                        &model,
                        &cwd,
                        ts,
                        last,
                        pending.clone(),
                    );
                    if let Some(r) = rec {
                        fallback.push(r);
                    }
                }
                _ => {}
            }
            Ok(())
        })?;

        if !primary.is_empty() {
            Ok(primary)
        } else {
            Ok(fallback)
        }
    }
}

fn extract_cmd(args: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(args).ok()?;
    if let Some(arr) = v.get("cmd").and_then(|c| c.as_array()) {
        return arr
            .iter()
            .filter_map(|x| x.as_str())
            .next()
            .map(str::to_string);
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
                r#"{"timestamp":"2026-12-24T07:24:44.608Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":10},"last_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":10,"reasoning_output_tokens":4}}}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        let recs = Codex.parse(&file).unwrap();
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].input, 100);
        assert_eq!(recs[0].output, 10);
        assert_eq!(recs[0].model_raw, "unknown");
        let _ = std::fs::remove_dir_all(dir);
    }
}
