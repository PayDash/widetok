//! Claude Code project transcripts (`~/.claude/projects/**/*.jsonl`).
//! Each assistant message with `usage` is one billing event; content blocks
//! carry tool calls (MCP tools are named `mcp__server__tool`).

use crate::{Parser, home, iso_ms, jsonl_files, parse_json, s, u};
use std::path::{Path, PathBuf};
use wt_core::{UsageRecord, record_id};

pub struct Claude;

fn config_root() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".claude"))
}

impl Parser for Claude {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn version(&self) -> u32 {
        3
    }
    fn files(&self) -> Vec<PathBuf> {
        jsonl_files(&config_root().join("projects"), &|name| {
            name.ends_with(".jsonl")
        })
    }

    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String> {
        Ok(self.scan(path, None)?.records)
    }

    fn scan(&self, path: &Path, checkpoint: Option<&str>) -> Result<crate::Parsed, String> {
        let mut out = Vec::new();
        let (_, checkpoint) = crate::scan_lines(path, checkpoint, (), |_, line| {
            let Some(o) = parse_json(line) else {
                return Ok(());
            };
            if s(o.get("type")) != "assistant" {
                return Ok(());
            }
            let Some(m) = o.get("message") else {
                return Ok(());
            };
            if s(m.get("role")) != "assistant" {
                return Ok(());
            }
            let model = s(m.get("model"));
            if model.is_empty() || model == "<synthetic>" {
                return Ok(());
            }
            let Some(usage) = m.get("usage").filter(|x| x.is_object()) else {
                return Ok(());
            };
            let input = u(usage.get("input_tokens"));
            let output = u(usage.get("output_tokens"));
            let cache_write = u(usage.get("cache_creation_input_tokens"));
            let cache_read = u(usage.get("cache_read_input_tokens"));
            if input + output + cache_write + cache_read == 0 {
                return Ok(());
            }
            let msg_id = s(m.get("id"));
            let fallback = s(o.get("uuid"));
            let id_tail = if !msg_id.is_empty() { msg_id } else { fallback };
            if id_tail.is_empty() {
                return Ok(());
            }
            let mut tools = Vec::new();
            if let Some(items) = m.get("content").and_then(|c| c.as_array()) {
                for item in items {
                    if s(item.get("type")) != "tool_use" {
                        continue;
                    }
                    let name = s(item.get("name"));
                    if name.is_empty() {
                        continue;
                    }
                    let input = item
                        .get("arguments")
                        .or_else(|| item.get("input"))
                        .unwrap_or(&serde_json::Value::Null);
                    tools.push(crate::tool(name, input));
                }
            }
            let session_id = s(o.get("sessionId")).to_string();
            out.push(UsageRecord {
                id: record_id(&["claude", id_tail]),
                agent: "claude-code",
                session_id: if session_id.is_empty() {
                    "unknown".to_string()
                } else {
                    session_id
                },
                turn_key: id_tail.to_string(),
                ts_ms: iso_ms(o.get("timestamp")).unwrap_or(0),
                project_path: o.get("cwd").and_then(|v| v.as_str()).map(str::to_string),
                model_raw: model.to_string(),
                input,
                output,
                cache_read,
                cache_write,
                reasoning: 0,
                reported_cost_micros: None,
                tools,
            });
            Ok(())
        })?;
        Ok(crate::Parsed {
            records: out,
            checkpoint,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usage_and_skill_mcp_tools() {
        let dir = crate::testutil::temp_dir("claude");
        let file = dir.join("sess.jsonl");
        std::fs::write(
            &file,
            [
                r#"{"type":"user","sessionId":"s1","cwd":"C:/repo/demo","message":{"role":"user","content":"hi"}}"#,
                r#"{"type":"assistant","timestamp":"2026-12-24T08:43:12.564Z","sessionId":"s1","cwd":"C:/repo/demo","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude-sonnet-4-5-20250929","usage":{"input_tokens":10,"output_tokens":200,"cache_creation_input_tokens":300,"cache_read_input_tokens":4000},"content":[{"type":"text","text":"hi"},{"type":"tool_use","name":"Skill","input":{"skill":"pdfs"}},{"type":"tool_use","name":"mcp__github__create_issue","input":{}},{"type":"tool_use","name":"Bash","input":{"command":"git status"}}]}}"#,
                r#"{"type":"assistant","timestamp":"2026-12-24T08:43:13.000Z","sessionId":"s1","message":{"id":"msg_syn","role":"assistant","model":"<synthetic>","usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"content":[]}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        let recs = Claude.parse(&file).unwrap();
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.input, 10);
        assert_eq!(r.output, 200);
        assert_eq!(r.cache_write, 300);
        assert_eq!(r.cache_read, 4000);
        assert_eq!(r.tools.len(), 3);
        assert_eq!(r.tools[0].kind, wt_core::ToolKind::Skill);
        assert_eq!(r.tools[0].name, "pdfs");
        assert_eq!(r.tools[1].server.as_deref(), Some("github"));
        assert_eq!(r.tools[2].name, "git");
        let _ = std::fs::remove_dir_all(dir);
    }
}
