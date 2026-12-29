//! ZCode CLI (z.ai). One global SQLite database with `model_usage` and `tool_usage`.
//! Cached prompt tokens are folded into `input_tokens` (OpenAI style), so the
//! uncached prompt is `input - cache_creation - cache_read`.

use crate::{Parser, home};
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use wt_core::{ToolUse, UsageRecord, record_id};

pub struct ZCode;

impl Parser for ZCode {
    fn id(&self) -> &'static str {
        "zcode"
    }

    fn version(&self) -> u32 {
        3
    }
    fn files(&self) -> Vec<PathBuf> {
        let root = std::env::var_os("ZCODE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".zcode"));
        let p = root.join("cli").join("db").join("db.sqlite");
        if p.is_file() { vec![p] } else { Vec::new() }
    }

    fn parse(&self, path: &Path) -> Result<Vec<UsageRecord>, String> {
        let con = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("open: {e}"))?;

        // tool_usage records the invocation, while the matching message part holds
        // its skill name. Join on both session and call ID, never on turn alone.
        let mut names = HashMap::new();
        if let Ok(mut stmt) = con.prepare(
            "SELECT session_id, json_extract(data, '$.callID'), json_extract(data, '$.state.input.skill')
             FROM part WHERE json_valid(data) AND json_extract(data, '$.tool') = 'Skill'
             AND json_type(data, '$.state.input.skill') = 'text' ORDER BY time_updated"
        ) {
            let rows = stmt.query_map([], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?)))
                .map_err(|e| e.to_string())?;
            for (sid, call, name) in rows.flatten() {
                names.insert((sid, call), name);
            }
        }
        let mut tools: HashMap<(String, String), Vec<ToolUse>> = HashMap::new();
        let sql = if con
            .prepare("SELECT tool_call_id, status FROM tool_usage")
            .is_ok()
        {
            "SELECT session_id, COALESCE(turn_id, ''), tool_name, tool_call_id FROM tool_usage
             WHERE lower(tool_name) != 'skill' OR status = 'completed'"
        } else {
            "SELECT session_id, COALESCE(turn_id, ''), tool_name, NULL FROM tool_usage"
        };
        if let Ok(mut stmt) = con.prepare(sql) {
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(|e| format!("tool_usage: {e}"))?;
            for row in rows {
                let (sid, turn, name, call) = row.map_err(|e| format!("tool_usage row: {e}"))?;
                let skill = call.and_then(|call| names.remove(&(sid.clone(), call)));
                tools
                    .entry((sid, turn))
                    .or_default()
                    .push(ToolUse::classify(&name, skill.as_deref()));
            }
        }

        let mut stmt = con
            .prepare(
                "SELECT m.id, m.session_id, COALESCE(NULLIF(m.turn_id, ''), m.id), m.model_id,
                        m.input_tokens, m.output_tokens, m.reasoning_tokens,
                        m.cache_creation_input_tokens, m.cache_read_input_tokens,
                        m.started_at, COALESCE(m.completed_at, 0), COALESCE(s.directory, '')
                 FROM model_usage m LEFT JOIN session s ON s.id = m.session_id
                 ORDER BY m.started_at",
            )
            .map_err(|e| format!("model_usage: {e}"))?;

        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, String>(11)?,
                ))
            })
            .map_err(|e| format!("model_usage: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            let (id, sid, turn, model, input, output, reasoning, cw, cr, started, completed, dir) =
                row.map_err(|e| format!("row: {e}"))?;
            let cw = cw.max(0) as u64;
            let cr = cr.max(0) as u64;
            let input = (input.max(0) as u64).saturating_sub(cw + cr);
            let output = output.max(0) as u64;
            let reasoning = reasoning.max(0) as u64;
            let ts = crate::epoch_ms(if completed > 0 { completed } else { started });
            if input + output + cr + cw == 0 {
                continue;
            }
            let key = (sid.clone(), turn.clone());
            let tools = tools.remove(&key).unwrap_or_default();
            out.push(UsageRecord {
                id: record_id(&["zcode", &id]),
                agent: "zcode",
                session_id: sid,
                turn_key: turn,
                ts_ms: ts,
                project_path: (!dir.is_empty()).then_some(dir),
                model_raw: if model.is_empty() {
                    "unknown".to_string()
                } else {
                    model
                },
                input,
                output,
                cache_read: cr,
                cache_write: cw,
                reasoning,
                reported_cost_micros: None,
                tools,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_db(path: &Path) {
        let con = Connection::open(path).unwrap();
        con.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY, directory TEXT NOT NULL);
             CREATE TABLE model_usage (
               id TEXT PRIMARY KEY, session_id TEXT, turn_id TEXT, model_id TEXT,
               input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER,
               cache_creation_input_tokens INTEGER, cache_read_input_tokens INTEGER,
               started_at INTEGER, completed_at INTEGER);
             CREATE TABLE tool_usage (session_id TEXT, turn_id TEXT, tool_name TEXT, started_at INTEGER);
             INSERT INTO session VALUES ('s1', 'C:/repo/demo');
             INSERT INTO model_usage VALUES ('m1','s1','t1','GLM-5.2', 1000, 200, 50, 100, 400, 1700000000000, 1700000001000);
             INSERT INTO tool_usage VALUES ('s1','t1','read', 1700000000000);
             INSERT INTO tool_usage VALUES ('s1','t1','mcp__docs__search', 1700000000001);",
        )
        .unwrap();
    }

    #[test]
    fn skill_names_follow_call_ids_and_skip_failed_calls() {
        let dir = crate::testutil::temp_dir("zcode-skills");
        let db = dir.join("db.sqlite");
        fixture_db(&db);
        let con = Connection::open(&db).unwrap();
        con.execute_batch(r#"ALTER TABLE tool_usage ADD COLUMN tool_call_id TEXT;
            ALTER TABLE tool_usage ADD COLUMN status TEXT;
            CREATE TABLE part(session_id TEXT, data TEXT, time_updated INTEGER);
            INSERT INTO part VALUES ('other','{"tool":"Skill","callID":"a","state":{"input":{"skill":"different"}}}',3);
            INSERT INTO part VALUES ('s1','{"tool":"Skill","callID":"a","state":{"input":{"skill":"docs"}}}',1);
            INSERT INTO part VALUES ('s1','{"tool":"Skill","callID":"b","state":{"input":{"skill":"bad"}}}',2);
            INSERT INTO tool_usage VALUES ('s1','t1','Skill',1,'a','completed');
            INSERT INTO tool_usage VALUES ('s1','t1','Skill',2,'b','failed');"#).unwrap();
        let records = ZCode.parse(&db).unwrap();
        assert_eq!(records[0].tools.len(), 3);
        assert_eq!(records[0].tools[2].name, "docs");
        drop(con);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn folds_cached_tokens_and_attaches_tools() {
        let dir = crate::testutil::temp_dir("zcode");
        let db = dir.join("db.sqlite");
        fixture_db(&db);
        let recs = ZCode.parse(&db).unwrap();
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.input, 500); // 1000 - 100 - 400
        assert_eq!(r.cache_write, 100);
        assert_eq!(r.cache_read, 400);
        assert_eq!(r.output, 200);
        assert_eq!(r.reasoning, 50);
        assert_eq!(r.ts_ms, 1700000001000);
        assert_eq!(r.project_path.as_deref(), Some("C:/repo/demo"));
        assert_eq!(r.tools.len(), 2);
        assert_eq!(r.tools[1].server.as_deref(), Some("docs"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
