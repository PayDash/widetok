//! OpenCode / OpenCode-compatible forks. Reads the SQLite store under the
//! data dir. 2.x writes assistant turns into `session_message` (payload JSON);
//! older databases keep them in `message`.

use crate::{Parser, f, home, parse_json, s, u};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use wt_core::{ToolKind, ToolUse, UsageRecord, record_id};

pub struct OpenCode;

fn data_dir() -> PathBuf {
    if let Some(exact) = std::env::var_os("OPENCODE_DATA_DIR") {
        return PathBuf::from(exact);
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("opencode");
    }
    home().join(".local").join("share").join("opencode")
}

impl Parser for OpenCode {
    fn id(&self) -> &'static str {
        "opencode"
    }

    fn files(&self) -> Vec<PathBuf> {
        let dir = data_dir();
        let prefix = std::env::var("OPENCODE_DB_PREFIX").unwrap_or_else(|_| "opencode".to_string());
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    return false;
                };
                name.starts_with(&prefix) && name.ends_with(".db")
            })
            .collect();
        out.sort();
        out
    }

    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String> {
        let con = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("open: {e}"))?;
        let has_v2: bool = con
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='session_message'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if has_v2 {
            self.parse_v2(&con)
        } else {
            self.parse_legacy(&con)
        }
    }
}

impl OpenCode {
    fn parse_v2(&self, con: &Connection) -> Result<Vec<UsageRecord>, String> {
        let mut stmt = con
            .prepare(
                "SELECT m.id, m.session_id, m.time_created, m.data, COALESCE(s.directory, '')
                 FROM session_message m LEFT JOIN session_v2 s ON s.id = m.session_id
                 WHERE m.type = 'assistant' ORDER BY m.time_created",
            )
            .map_err(|e| format!("session_message: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| format!("session_message: {e}"))?;

        let mut out = Vec::new();
        for row in rows.flatten() {
            let (mid, sid, created, data_raw, dir) = row;
            let Some(d) = parse_json(&data_raw) else {
                continue;
            };
            let Some(tok) = d.get("tokens").filter(|t| t.is_object()) else {
                continue;
            };
            let input = u(tok.get("input"));
            let output = u(tok.get("output"));
            let reasoning = u(tok.get("reasoning"));
            let cache = tok.get("cache");
            let cr = u(cache.and_then(|c| c.get("read")));
            let cw = u(cache.and_then(|c| c.get("write")));
            if input + output + cr + cw == 0 {
                continue;
            }
            let ts = d
                .get("time")
                .and_then(|t| t.get("created"))
                .and_then(|v| v.as_i64())
                .unwrap_or(created);
            let model = d
                .get("model")
                .and_then(|m| m.get("id"))
                .map(|v| s(Some(v)).to_string())
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "unknown".to_string());
            let cost = f(d.get("cost")).map(|c| (c * 1e6).round() as i64);
            let mut tools = Vec::new();
            if let Some(items) = d.get("content").and_then(|c| c.as_array()) {
                for item in items {
                    if s(item.get("type")) == "tool" {
                        let name = s(item.get("name"));
                        if !name.is_empty() {
                            let arg = item
                                .get("state")
                                .and_then(|st| st.get("input"))
                                .and_then(|i| i.get("skill"))
                                .and_then(|v| v.as_str());
                            tools.push(ToolUse::classify(name, arg));
                        }
                    }
                }
            }
            out.push(UsageRecord {
                id: record_id(&["opencode", &mid]),
                agent: "opencode",
                session_id: sid,
                turn_key: mid,
                ts_ms: ts,
                project_path: (!dir.is_empty()).then_some(dir),
                model_raw: model,
                input,
                output,
                cache_read: cr,
                cache_write: cw,
                reasoning,
                reported_cost_micros: cost,
                tools,
            });
        }
        Ok(out)
    }

    /// 1.x schema: `message(id, session_id, data)` with the same payload fields.
    fn parse_legacy(&self, con: &Connection) -> Result<Vec<UsageRecord>, String> {
        let mut stmt = con
            .prepare("SELECT id, session_id, data FROM message")
            .map_err(|e| format!("message: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("message: {e}"))?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            let (mid, sid, raw) = row;
            let Some(d) = parse_json(&raw) else { continue };
            if s(d.get("role")) != "assistant" {
                continue;
            }
            let Some(tok) = d.get("tokens").filter(|t| t.is_object()) else {
                continue;
            };
            let input = u(tok.get("input"));
            let output = u(tok.get("output"));
            let reasoning = u(tok.get("reasoning"));
            let cache = tok.get("cache");
            let cr = u(cache.and_then(|c| c.get("read")));
            let cw = u(cache.and_then(|c| c.get("write")));
            if input + output + cr + cw == 0 {
                continue;
            }
            let model = d
                .get("modelID")
                .or_else(|| d.get("model").and_then(|m| m.get("id")))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let ts = d
                .get("time")
                .and_then(|t| t.get("created"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let cost = f(d.get("cost")).map(|c| (c * 1e6).round() as i64);
            out.push(UsageRecord {
                id: record_id(&["opencode", &mid]),
                agent: "opencode",
                session_id: sid,
                turn_key: mid,
                ts_ms: ts,
                project_path: None,
                model_raw: model,
                input,
                output,
                cache_read: cr,
                cache_write: cw,
                reasoning,
                reported_cost_micros: cost,
                tools: Vec::new(),
            });
        }
        let _ = ToolKind::Tool;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_session_message_is_parsed_with_tools() {
        let dir = crate::testutil::temp_dir("opencode");
        let db = dir.join("opencode.db");
        {
            let con = Connection::open(&db).unwrap();
            con.execute_batch(
                "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, directory TEXT);
                 CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, time_updated INTEGER, data TEXT);
                 INSERT INTO session_v2 VALUES ('ses1', 'C:/repo/wide');
                 INSERT INTO session_message VALUES ('msg1','ses1','user',1,1,1,'{\"text\":\"hi\"}');
                 INSERT INTO session_message VALUES ('msg2','ses1','assistant',2,1700000000000,1700000000000,
                   '{\"time\":{\"created\":1700000000000},\"model\":{\"id\":\"glm-5.3-flash-free\",\"providerID\":\"opencode\"},\"cost\":0,\"tokens\":{\"input\":5113,\"output\":217,\"reasoning\":38,\"cache\":{\"read\":100,\"write\":0}},\"content\":[{\"type\":\"reasoning\"},{\"type\":\"tool\",\"name\":\"shell\"},{\"type\":\"tool\",\"name\":\"mcp__github__create_issue\"}]}');",
            )
            .unwrap();
        }
        let p = OpenCode;
        let files = p.files();
        let _ = files;
        let recs = p.parse(&db).unwrap();
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.input, 5113);
        assert_eq!(r.output, 217);
        assert_eq!(r.reasoning, 38);
        assert_eq!(r.cache_read, 100);
        assert_eq!(r.reported_cost_micros, Some(0));
        assert_eq!(r.project_path.as_deref(), Some("C:/repo/wide"));
        assert_eq!(r.model_raw, "glm-5.3-flash-free");
        assert_eq!(r.tools.len(), 2);
        assert_eq!(r.tools[1].name, "create_issue");
        let _ = std::fs::remove_dir_all(dir);
    }
}
