//! OMP and Pi share one JSONL session schema; only the root directory differs.
//! Forked sessions copy their parent's entries verbatim, so record ids exclude
//! the session/file and use the entry id + timestamp: copied history counts once.

use crate::{Parser, epoch_ms, for_each_line, home, jsonl_files, parse_json, s, u};
use std::path::{Path, PathBuf};
use wt_core::{ToolUse, UsageRecord, record_id};

pub struct Omp;
pub struct Pi;

fn root_for(agent: &str) -> PathBuf {
    match agent {
        "omp" => std::env::var_os("OMP_CODING_AGENT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".omp").join("agent")),
        _ => std::env::var_os("PI_CODING_AGENT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".pi").join("agent")),
    }
}

fn sessions_root(agent: &str) -> PathBuf {
    root_for(agent).join("sessions")
}

fn list(agent: &str) -> Vec<PathBuf> {
    jsonl_files(&sessions_root(agent), &|name| name.ends_with(".jsonl"))
}

fn parse_file(agent: &'static str, path: &Path) -> Result<Vec<UsageRecord>, String> {
    let mut session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_string();
    let mut cwd: Option<String> = None;
    let mut current_model: Option<String> = None;
    let mut out = Vec::new();
    let mut line_no: u64 = 0;

    for_each_line(path, |line| {
        line_no += 1;
        let Some(o) = parse_json(line) else {
            return Ok(());
        };
        match s(o.get("type")) {
            "session" => {
                if let Some(id) = o.get("id").and_then(|v| v.as_str()) {
                    session_id = id.to_string();
                }
                if let Some(c) = o.get("cwd").and_then(|v| v.as_str()) {
                    cwd = Some(c.to_string());
                }
            }
            "model_change" => {
                if let Some(m) = o.get("model").and_then(|v| v.as_str()) {
                    current_model = Some(m.to_string());
                }
            }
            "message" => {
                let Some(m) = o.get("message") else {
                    return Ok(());
                };
                if s(m.get("role")) != "assistant" {
                    return Ok(());
                }
                if s(m.get("stopReason")) == "error" {
                    return Ok(());
                }
                let Some(usage) = m.get("usage").filter(|x| x.is_object()) else {
                    return Ok(());
                };
                let input = u(usage.get("input"));
                let output = u(usage.get("output"));
                let cache_read = u(usage.get("cacheRead"));
                let cache_write = u(usage.get("cacheWrite"));
                let reasoning = u(usage.get("reasoning"));
                if input + output + cache_read + cache_write == 0 {
                    return Ok(());
                }
                let ts = m
                    .get("timestamp")
                    .and_then(|v| v.as_i64())
                    .map(epoch_ms)
                    .or_else(|| crate::iso_ms(o.get("timestamp")))
                    .unwrap_or(0);
                let model = m
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .or_else(|| current_model.clone())
                    .unwrap_or_else(|| "unknown".to_string());
                let cost = usage
                    .get("cost")
                    .and_then(|c| c.get("total"))
                    .and_then(|v| v.as_f64())
                    .filter(|c| *c > 0.0)
                    .map(|c| (c * 1e6).round() as i64);
                let mut tools = Vec::new();
                if let Some(items) = m.get("content").and_then(|c| c.as_array()) {
                    for item in items {
                        let t = s(item.get("type"));
                        if t == "toolCall" || t == "tool_use" || t == "tool_call" {
                            let name = s(item.get("name"));
                            if !name.is_empty() {
                                let arg = item
                                    .get("arguments")
                                    .and_then(|a| a.get("skill").or_else(|| a.get("subagent_type")))
                                    .and_then(|v| v.as_str())
                                    .or_else(|| {
                                        item.get("input")
                                            .and_then(|a| {
                                                a.get("skill").or_else(|| a.get("subagent_type"))
                                            })
                                            .and_then(|v| v.as_str())
                                    });
                                tools.push(ToolUse::classify(name, arg));
                            }
                        }
                    }
                }
                let entry_id = o
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .or_else(|| {
                        m.get("responseId")
                            .or_else(|| m.get("id"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| format!("{session_id}:{line_no}"));
                out.push(UsageRecord {
                    id: record_id(&[agent, &entry_id, &ts.to_string()]),
                    agent,
                    session_id: session_id.clone(),
                    turn_key: entry_id,
                    ts_ms: ts,
                    project_path: cwd.clone(),
                    model_raw: model,
                    input,
                    output,
                    cache_read,
                    cache_write,
                    reasoning,
                    reported_cost_micros: cost,
                    tools,
                });
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(out)
}

impl Parser for Omp {
    fn id(&self) -> &'static str {
        "omp"
    }
    fn files(&self) -> Vec<PathBuf> {
        list("omp")
    }
    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String> {
        parse_file("omp", path)
    }
}

impl Parser for Pi {
    fn id(&self) -> &'static str {
        "pi"
    }
    fn files(&self) -> Vec<PathBuf> {
        list("pi")
    }
    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String> {
        parse_file("pi", path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_assistant_usage_and_skips_error_turns() {
        let dir = crate::testutil::temp_dir("omp");
        let file = dir.join("sess.jsonl");
        std::fs::write(
            &file,
            [
                r#"{"type":"session","version":3,"id":"sess-1","timestamp":"2026-12-23T11:23:00.855Z","cwd":"C:\\repo\\demo"}"#,
                r#"{"type":"model_change","id":"e0","model":"openproxy/deepseek"}"#,
                r#"{"type":"message","id":"e1","timestamp":"2026-12-23T11:24:00.000Z","message":{"role":"assistant","model":"deepseek-v4.1-flash-free","usage":{"input":1000,"output":200,"cacheRead":300,"cacheWrite":50,"totalTokens":1550,"cost":{"total":0}},"content":[{"type":"toolCall","name":"bash","arguments":{"command":"ls"}},{"type":"toolCall","name":"read"}],"timestamp":1798025040000}}"#,
                r#"{"type":"message","id":"e2","message":{"role":"assistant","timestamp":1798025050000,"usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"cost":{"total":0}},"stopReason":"error","content":[]}}"#,
                r#"{"type":"message","id":"e3","message":{"role":"user","timestamp":1798025060000}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        let recs = Omp.parse(&file).unwrap();
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.session_id, "sess-1");
        assert_eq!(r.project_path.as_deref(), Some("C:\\repo\\demo"));
        assert_eq!(r.model_raw, "deepseek-v4.1-flash-free");
        assert_eq!(r.input, 1000);
        assert_eq!(r.cache_read, 300);
        assert_eq!(r.cache_write, 50);
        assert_eq!(r.ts_ms, 1798025040000);
        assert_eq!(r.tools.len(), 2);
        assert_eq!(r.tools[0].kind, wt_core::ToolKind::Shell);
        assert_eq!(r.tools[1].name, "read");
        // id is independent of the session id, so a fork copy dedupes
        let second: String = std::fs::read_to_string(&file).unwrap();
        let copy = dir.join("fork.jsonl");
        std::fs::write(&copy, second).unwrap();
        let recs2 = Omp.parse(&copy).unwrap();
        assert_eq!(recs[0].id, recs2[0].id);
        let _ = std::fs::remove_dir_all(dir);
    }
}
