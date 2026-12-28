//! Aggregated report used by both the CLI and the desktop app. Everything here
//! is bounded: fixed periods, top-N lists, recent sessions.

use crate::{Store, now_ms};
use chrono::{Duration, Local};
use rusqlite::params;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Totals {
    pub tokens: u64,
    pub cost_micros: i64,
    pub calls: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    pub active_days: u64,
    pub unpriced_calls: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Row {
    pub name: String,
    pub tokens: u64,
    pub cost_micros: i64,
    pub calls: u64,
    pub share: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolRow {
    pub kind: String,
    pub name: String,
    pub server: Option<String>,
    pub calls: u64,
    pub turns: u64,
    pub cost_micros: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DayPoint {
    pub day: String,
    pub tokens: u64,
    pub cost_micros: i64,
    pub calls: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionRow {
    pub agent: String,
    pub session_id: String,
    pub project: String,
    pub model: String,
    pub ts_ms: i64,
    pub tokens: u64,
    pub cost_micros: i64,
    pub calls: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub generated_at_ms: i64,
    pub days: u32,
    pub from_day: String,
    pub to_day: String,
    pub totals: Totals,
    pub prev: Totals,
    pub agents: Vec<Row>,
    pub models: Vec<Row>,
    pub projects: Vec<Row>,
    pub tools: Vec<ToolRow>,
    pub daily: Vec<DayPoint>,
    pub sessions: Vec<SessionRow>,
}

const TOKEN_SUM: &str = "(input + output + cache_read + cache_write)";

fn totals(store: &Store, from_ms: i64, to_ms: i64) -> Result<Totals, String> {
    store
        .conn()
        .query_row(
            &format!(
                "SELECT COALESCE(SUM({TOKEN_SUM}),0), COALESCE(SUM(cost_micros),0), COUNT(*),
                        COALESCE(SUM(input),0), COALESCE(SUM(output),0), COALESCE(SUM(cache_read),0),
                        COALESCE(SUM(cache_write),0), COALESCE(SUM(reasoning),0), COUNT(DISTINCT day),
                        COALESCE(SUM(CASE WHEN cost_source='unpriced' THEN 1 ELSE 0 END),0)
                 FROM usage WHERE ts_ms >= ?1 AND ts_ms < ?2"
            ),
            params![from_ms, to_ms],
            |r| {
                Ok(Totals {
                    tokens: r.get(0)?,
                    cost_micros: r.get(1)?,
                    calls: r.get(2)?,
                    input: r.get(3)?,
                    output: r.get(4)?,
                    cache_read: r.get(5)?,
                    cache_write: r.get(6)?,
                    reasoning: r.get(7)?,
                    active_days: r.get(8)?,
                    unpriced_calls: r.get(9)?,
                })
            },
        )
        .map_err(|e| e.to_string())
}

fn breakdown(store: &Store, sql: &str, from_ms: i64, total_tokens: u64) -> Vec<Row> {
    let Ok(mut stmt) = store.conn().prepare(sql) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params![from_ms], |r| {
        Ok(Row {
            name: r.get(0)?,
            tokens: r.get(1)?,
            cost_micros: r.get(2)?,
            calls: r.get(3)?,
            share: 0.0,
        })
    });
    let Ok(rows) = rows else { return Vec::new() };
    rows.flatten()
        .map(|mut row| {
            row.share = if total_tokens > 0 {
                row.tokens as f64 / total_tokens as f64
            } else {
                0.0
            };
            row
        })
        .collect()
}

impl Store {
    /// Report for the trailing `days` days (including today) plus the previous
    /// equal-length window for deltas.
    pub fn report(&self, days: u32) -> Result<Report, String> {
        let days = days.clamp(1, 3650);
        let now = now_ms();
        let from_ms = now - i64::from(days) * 86_400_000;
        let prev_from = from_ms - i64::from(days) * 86_400_000;
        let t = totals(self, from_ms, now + 1)?;
        let prev = totals(self, prev_from, from_ms)?;

        let agents = breakdown(
            self,
            &format!(
                "SELECT agent, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*) FROM usage
                 WHERE ts_ms >= ?1 GROUP BY agent ORDER BY 2 DESC LIMIT 12"
            ),
            from_ms,
            t.tokens,
        );
        let models = breakdown(
            self,
            &format!(
                "SELECT model, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*) FROM usage
                 WHERE ts_ms >= ?1 GROUP BY model ORDER BY 2 DESC LIMIT 10"
            ),
            from_ms,
            t.tokens,
        );
        let projects = breakdown(
            self,
            &format!(
                "SELECT COALESCE((SELECT label FROM projects p WHERE p.project_id = usage.project_id), 'no project'),
                        SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*)
                 FROM usage WHERE ts_ms >= ?1 GROUP BY project_id ORDER BY 2 DESC LIMIT 10"
            ),
            from_ms,
            t.tokens,
        );

        let tools = self.top_tools(from_ms, 12);
        let daily = self.daily(days, from_ms, now);
        let sessions = self.recent_sessions(from_ms, 14);

        let to_day = Local::now().format("%Y-%m-%d").to_string();
        let from_day = (Local::now() - Duration::days(i64::from(days) - 1))
            .format("%Y-%m-%d")
            .to_string();

        Ok(Report {
            generated_at_ms: now,
            days,
            from_day,
            to_day,
            totals: t,
            prev,
            agents,
            models,
            projects,
            tools,
            daily,
            sessions,
        })
    }

    fn top_tools(&self, from_ms: i64, limit: usize) -> Vec<ToolRow> {
        let Ok(mut stmt) = self.conn().prepare(
            "SELECT t.kind, t.name, t.server, SUM(t.count) AS calls, COUNT(DISTINCT u.id) AS turns,
                    SUM(u.cost_micros) AS cost
             FROM turn_tools t JOIN usage u ON u.id = t.usage_id
             WHERE u.ts_ms >= ?1
             GROUP BY t.kind, COALESCE(t.server, ''), t.name
             ORDER BY cost DESC, calls DESC LIMIT ?2",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params![from_ms, limit as i64], |r| {
            Ok(ToolRow {
                kind: r.get(0)?,
                name: r.get(1)?,
                server: r.get(2)?,
                calls: r.get(3)?,
                turns: r.get(4)?,
                cost_micros: r.get(5)?,
            })
        });
        rows.map(|it| it.flatten().collect()).unwrap_or_default()
    }

    fn daily(&self, days: u32, from_ms: i64, _now: i64) -> Vec<DayPoint> {
        let mut points: Vec<DayPoint> = (0..days)
            .rev()
            .map(|back| {
                let d = Local::now() - Duration::days(i64::from(back));
                DayPoint {
                    day: d.format("%Y-%m-%d").to_string(),
                    ..DayPoint::default()
                }
            })
            .collect();
        let Ok(mut stmt) = self.conn().prepare(&format!(
            "SELECT day, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*) FROM usage
                 WHERE ts_ms >= ?1 GROUP BY day ORDER BY day"
        )) else {
            return points;
        };
        let Ok(rows) = stmt.query_map(params![from_ms], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, u64>(3)?,
            ))
        }) else {
            return points;
        };
        for (day, tokens, cost_micros, calls) in rows.flatten() {
            if let Some(p) = points.iter_mut().find(|p| p.day == day) {
                p.tokens = tokens;
                p.cost_micros = cost_micros;
                p.calls = calls;
            }
        }
        points
    }

    fn recent_sessions(&self, from_ms: i64, limit: usize) -> Vec<SessionRow> {
        let Ok(mut stmt) = self.conn().prepare(
            &format!(
                "SELECT agent, session_id, COALESCE(MAX((SELECT label FROM projects p WHERE p.project_id = usage.project_id)), ''),
                        MAX(model), MAX(ts_ms), SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*)
                 FROM usage WHERE ts_ms >= ?1 GROUP BY agent, session_id
                 ORDER BY MAX(ts_ms) DESC LIMIT ?2"
            ),
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params![from_ms, limit as i64], |r| {
            Ok(SessionRow {
                agent: r.get(0)?,
                session_id: r.get(1)?,
                project: r.get(2)?,
                model: r.get(3)?,
                ts_ms: r.get(4)?,
                tokens: r.get(5)?,
                cost_micros: r.get(6)?,
                calls: r.get(7)?,
            })
        });
        rows.map(|it| it.flatten().collect()).unwrap_or_default()
    }
}
