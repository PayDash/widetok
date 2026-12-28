//! Aggregated report used by both the CLI and the desktop app. Everything here
//! is bounded: fixed periods, top-N lists, recent sessions.

use crate::{Store, now_ms};
use chrono::{Duration, Local};
use rusqlite::params_from_iter;
use rusqlite::types::Value;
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
    pub device: String,
    pub project: String,
    pub model: String,
    pub ts_ms: i64,
    pub tokens: u64,
    pub cost_micros: i64,
    pub calls: u64,
}

/// Active report filters. `device` is a device id (`None` = every device).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    pub device: Option<String>,
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub days: u32,
    pub device: Option<String>,
    pub agent: Option<String>,
}

impl Query {
    pub fn days(days: u32) -> Self {
        Query {
            days,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub is_local: bool,
    pub last_seen_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceRow {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub is_local: bool,
    pub tokens: u64,
    pub cost_micros: i64,
    pub calls: u64,
    pub share: f64,
    pub last_ts_ms: i64,
}

/// Choices for the filter bar, computed over the period ignoring the filters.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Facets {
    pub agents: Vec<String>,
    pub devices: Vec<DeviceInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub generated_at_ms: i64,
    pub days: u32,
    pub from_day: String,
    pub to_day: String,
    pub filter: Filter,
    pub totals: Totals,
    pub prev: Totals,
    pub agents: Vec<Row>,
    pub models: Vec<Row>,
    pub projects: Vec<Row>,
    pub devices: Vec<DeviceRow>,
    pub tools: Vec<ToolRow>,
    pub daily: Vec<DayPoint>,
    pub sessions: Vec<SessionRow>,
    pub facets: Facets,
}

impl Report {
    /// True when this snapshot answers `query` (used to drop stale worker replies).
    pub fn matches(&self, query: &Query) -> bool {
        self.days == query.days
            && self.filter.device == query.device
            && self.filter.agent == query.agent
    }
}

const TOKEN_SUM: &str = "(input + output + cache_read + cache_write)";

/// Builds the scoped WHERE clause in one placeholder order; values are appended
/// to `out` in the same order they appear in the returned SQL.
fn scope(alias: &str, filter: &Filter, from_ms: i64, to_ms: i64, out: &mut Vec<Value>) -> String {
    let col = |name: &str| {
        if alias.is_empty() {
            name.to_string()
        } else {
            format!("{alias}.{name}")
        }
    };
    out.push(from_ms.into());
    out.push(to_ms.into());
    let mut sql = format!("{} >= ? AND {} < ?", col("ts_ms"), col("ts_ms"));
    if let Some(device) = &filter.device {
        sql.push_str(&format!(" AND {} = ?", col("device_id")));
        out.push(Value::Text(device.clone()));
    }
    if let Some(agent) = &filter.agent {
        sql.push_str(&format!(" AND {} = ?", col("agent")));
        out.push(Value::Text(agent.clone()));
    }
    sql
}

fn totals(store: &Store, filter: &Filter, from_ms: i64, to_ms: i64) -> Result<Totals, String> {
    let mut values = Vec::new();
    let where_sql = scope("", filter, from_ms, to_ms, &mut values);
    store
        .conn()
        .query_row(
            &format!(
                "SELECT COALESCE(SUM({TOKEN_SUM}),0), COALESCE(SUM(cost_micros),0), COUNT(*),
                        COALESCE(SUM(input),0), COALESCE(SUM(output),0), COALESCE(SUM(cache_read),0),
                        COALESCE(SUM(cache_write),0), COALESCE(SUM(reasoning),0), COUNT(DISTINCT day),
                        COALESCE(SUM(CASE WHEN cost_source='unpriced' THEN 1 ELSE 0 END),0)
                 FROM usage WHERE {where_sql}"
            ),
            params_from_iter(values.iter()),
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

fn breakdown(
    store: &Store,
    select: &str,
    filter: &Filter,
    from_ms: i64,
    to_ms: i64,
    total_tokens: u64,
) -> Vec<Row> {
    let mut values = Vec::new();
    let where_sql = scope("usage", filter, from_ms, to_ms, &mut values);
    let sql = format!("{select} FROM usage WHERE {where_sql} GROUP BY 1 ORDER BY 2 DESC LIMIT 12");
    let Ok(mut stmt) = store.conn().prepare(&sql) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params_from_iter(values.iter()), |r| {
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
        self.report_query(&Query::days(days))
    }

    /// Filtered report: optional device id and/or agent, applied to every panel
    /// and to the previous-window comparison.
    pub fn report_query(&self, query: &Query) -> Result<Report, String> {
        let days = query.days.clamp(1, 3650);
        let filter = Filter {
            device: query.device.clone(),
            agent: query.agent.clone(),
        };
        let now = now_ms();
        let from_ms = now - i64::from(days) * 86_400_000;
        let prev_from = from_ms - i64::from(days) * 86_400_000;
        let t = totals(self, &filter, from_ms, now + 1)?;
        let prev = totals(self, &filter, prev_from, from_ms)?;

        let agents = breakdown(
            self,
            &format!("SELECT agent, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*)"),
            &filter,
            from_ms,
            now + 1,
            t.tokens,
        );
        let models = breakdown(
            self,
            &format!("SELECT model, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*)"),
            &filter,
            from_ms,
            now + 1,
            t.tokens,
        );
        let projects = breakdown(
            self,
            &format!(
                "SELECT COALESCE((SELECT label FROM projects p WHERE p.project_id = usage.project_id), 'no project'),
                        SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*)"
            ),
            &filter,
            from_ms,
            now + 1,
            t.tokens,
        );

        let devices = self.devices_breakdown(&filter, from_ms, now + 1, t.tokens);
        let tools = self.top_tools(&filter, from_ms, now + 1, 12);
        let daily = self.daily(days, &filter, from_ms, now + 1);
        let sessions = self.recent_sessions(&filter, from_ms, now + 1, 14);
        let facets = self.facets(from_ms, now + 1);

        let to_day = Local::now().format("%Y-%m-%d").to_string();
        let from_day = (Local::now() - Duration::days(i64::from(days) - 1))
            .format("%Y-%m-%d")
            .to_string();

        Ok(Report {
            generated_at_ms: now,
            days,
            from_day,
            to_day,
            filter,
            totals: t,
            prev,
            agents,
            models,
            projects,
            devices,
            tools,
            daily,
            sessions,
            facets,
        })
    }

    fn devices_breakdown(
        &self,
        filter: &Filter,
        from_ms: i64,
        to_ms: i64,
        total_tokens: u64,
    ) -> Vec<DeviceRow> {
        let mut values = Vec::new();
        let where_sql = scope("u", filter, from_ms, to_ms, &mut values);
        let sql = format!(
            "SELECT u.device_id, COALESCE(d.name, 'Unknown device'), COALESCE(d.platform, ''),
                    COALESCE(d.is_local, 0), SUM({}), SUM(u.cost_micros), COUNT(*), MAX(u.ts_ms)
             FROM usage u LEFT JOIN devices d ON d.device_id = u.device_id
             WHERE {where_sql}
             GROUP BY u.device_id ORDER BY 5 DESC LIMIT 16",
            "(u.input + u.output + u.cache_read + u.cache_write)"
        );
        let Ok(mut stmt) = self.conn().prepare(&sql) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params_from_iter(values.iter()), |r| {
            Ok(DeviceRow {
                device_id: r.get(0)?,
                name: r.get(1)?,
                platform: r.get(2)?,
                is_local: r.get::<_, i64>(3)? != 0,
                tokens: r.get(4)?,
                cost_micros: r.get(5)?,
                calls: r.get(6)?,
                share: 0.0,
                last_ts_ms: r.get(7)?,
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

    fn facets(&self, from_ms: i64, to_ms: i64) -> Facets {
        let agents = self
            .conn()
            .prepare(&format!(
                "SELECT agent FROM usage WHERE ts_ms >= ?1 AND ts_ms < ?2
                     GROUP BY agent ORDER BY SUM({TOKEN_SUM}) DESC LIMIT 12"
            ))
            .ok()
            .and_then(|mut stmt| {
                let rows = stmt
                    .query_map([from_ms, to_ms], |r| r.get::<_, String>(0))
                    .ok()?;
                Some(rows.flatten().collect::<Vec<_>>())
            })
            .unwrap_or_default();
        let devices = self
            .conn()
            .prepare(
                "SELECT device_id, name, platform, is_local, last_seen_ms FROM devices
                 ORDER BY is_local DESC, last_seen_ms DESC LIMIT 16",
            )
            .ok()
            .and_then(|mut stmt| {
                let rows = stmt
                    .query_map([], |r| {
                        Ok(DeviceInfo {
                            device_id: r.get(0)?,
                            name: r.get(1)?,
                            platform: r.get(2)?,
                            is_local: r.get::<_, i64>(3)? != 0,
                            last_seen_ms: r.get(4)?,
                        })
                    })
                    .ok()?;
                Some(rows.flatten().collect::<Vec<_>>())
            })
            .unwrap_or_default();
        Facets { agents, devices }
    }

    fn top_tools(&self, filter: &Filter, from_ms: i64, to_ms: i64, limit: usize) -> Vec<ToolRow> {
        let mut values = Vec::new();
        let where_sql = scope("u", filter, from_ms, to_ms, &mut values);
        values.push(Value::Integer(limit as i64));
        let sql = format!(
            "SELECT t.kind, t.name, t.server, SUM(t.count) AS calls, COUNT(DISTINCT u.id) AS turns,
                    SUM(u.cost_micros) AS cost
             FROM turn_tools t JOIN usage u ON u.id = t.usage_id
             WHERE {where_sql}
             GROUP BY t.kind, COALESCE(t.server, ''), t.name
             ORDER BY cost DESC, calls DESC LIMIT ?"
        );
        let Ok(mut stmt) = self.conn().prepare(&sql) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params_from_iter(values.iter()), |r| {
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

    fn daily(&self, days: u32, filter: &Filter, from_ms: i64, to_ms: i64) -> Vec<DayPoint> {
        let mut by_day: std::collections::HashMap<String, (u64, i64, u64)> =
            std::collections::HashMap::new();
        let mut values = Vec::new();
        let where_sql = scope("", filter, from_ms, to_ms, &mut values);
        let sql = format!(
            "SELECT day, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*) FROM usage
             WHERE {where_sql} GROUP BY day ORDER BY day"
        );
        if let Ok(mut stmt) = self.conn().prepare(&sql)
            && let Ok(rows) = stmt.query_map(params_from_iter(values.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, u64>(3)?,
                ))
            })
        {
            for (day, tokens, cost_micros, calls) in rows.flatten() {
                by_day.insert(day, (tokens, cost_micros, calls));
            }
        }
        (0..days)
            .rev()
            .map(|back| {
                let day = (Local::now() - Duration::days(i64::from(back)))
                    .format("%Y-%m-%d")
                    .to_string();
                let (tokens, cost_micros, calls) = by_day.get(&day).copied().unwrap_or_default();
                DayPoint {
                    day,
                    tokens,
                    cost_micros,
                    calls,
                }
            })
            .collect()
    }

    fn recent_sessions(
        &self,
        filter: &Filter,
        from_ms: i64,
        to_ms: i64,
        limit: usize,
    ) -> Vec<SessionRow> {
        let mut values = Vec::new();
        let where_sql = scope("usage", filter, from_ms, to_ms, &mut values);
        values.push(Value::Integer(limit as i64));
        let sql = format!(
            "SELECT usage.agent, usage.session_id,
                    COALESCE((SELECT name FROM devices d WHERE d.device_id = usage.device_id), 'Unknown'),
                    COALESCE(MAX((SELECT label FROM projects p WHERE p.project_id = usage.project_id)), ''),
                    MAX(model), MAX(ts_ms), SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*)
             FROM usage WHERE {where_sql}
             GROUP BY usage.agent, usage.session_id, usage.device_id
             ORDER BY MAX(ts_ms) DESC LIMIT ?"
        );
        let Ok(mut stmt) = self.conn().prepare(&sql) else {
            return Vec::new();
        };
        let rows = stmt.query_map(params_from_iter(values.iter()), |r| {
            Ok(SessionRow {
                agent: r.get(0)?,
                session_id: r.get(1)?,
                device: r.get(2)?,
                project: r.get(3)?,
                model: r.get(4)?,
                ts_ms: r.get(5)?,
                tokens: r.get(6)?,
                cost_micros: r.get(7)?,
                calls: r.get(8)?,
            })
        });
        rows.map(|it| it.flatten().collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wt_core::{Pricing, UsageRecord};

    fn rec(id: &str, agent: &'static str, project: &str, model: &str, ts_ms: i64) -> UsageRecord {
        UsageRecord {
            id: id.to_string(),
            agent,
            session_id: format!("ses-{id}"),
            turn_key: format!("turn-{id}"),
            ts_ms,
            project_path: Some(project.to_string()),
            model_raw: model.to_string(),
            input: 1_000,
            output: 100,
            cache_read: 0,
            cache_write: 0,
            reasoning: 0,
            reported_cost_micros: Some(2_000),
            tools: Vec::new(),
        }
    }

    #[test]
    fn breakdowns_group_by_each_distinct_value() {
        let dir = std::env::temp_dir().join(format!("wt-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("report.db");
        let _ = std::fs::remove_file(&db);
        let mut store = Store::open(&db).unwrap();
        let now = now_ms();
        let pricing = Pricing::bundled();
        let codex = [rec("r1", "codex", "C:/work/Alpha", "gpt-a", now - 1_000)];
        let opencode = [
            rec("r2", "opencode", "C:/work/Beta", "glm-b", now - 2_000),
            rec("r3", "opencode", "C:/work/Beta", "glm-b", now - 3_000),
        ];
        assert_eq!(store.apply_records("codex", &codex, &pricing).unwrap(), 1);
        assert_eq!(
            store
                .apply_records("opencode", &opencode, &pricing)
                .unwrap(),
            2
        );
        let report = store.report_query(&Query::days(30)).unwrap();
        assert_eq!(report.agents.len(), 2);
        assert_eq!(report.models.len(), 2);
        assert_eq!(report.projects.len(), 2);
        let labels: Vec<&str> = report.projects.iter().map(|p| p.name.as_str()).collect();
        assert!(labels.contains(&"Beta"), "{labels:?}");
        assert!(labels.contains(&"Alpha"), "{labels:?}");
        let beta = report.projects.iter().find(|p| p.name == "Beta").unwrap();
        assert_eq!(beta.calls, 2);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
