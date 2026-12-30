//! Aggregated report used by both the CLI and the desktop app. Everything here
//! is bounded: fixed periods, top-N lists, recent sessions.

use crate::Store;
use chrono::{Datelike, Days, Local, Months, NaiveDate, TimeZone};
use rusqlite::types::Value;
use rusqlite::{Row as SqlRow, params_from_iter};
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

/// Tokens and cost of turns that used a skill, counted once per turn and skill.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkillRow {
    pub name: String,
    pub calls: u64,
    pub turns: u64,
    pub tokens: u64,
    pub cost_micros: i64,
    pub unpriced_turns: u64,
    pub last_used_ms: i64,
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

pub const SESSION_PAGE_SIZE: usize = 14;

#[derive(Debug, Clone, Default)]
pub struct SessionPage {
    pub rows: Vec<SessionRow>,
    pub total: usize,
    pub costs: Vec<Vec<SessionCost>>,
}

#[derive(Debug, Clone)]
pub struct SessionCost {
    pub model: String,
    pub tokens: u64,
    pub calls: u64,
    pub cost_micros: i64,
    pub unpriced: u64,
}

/// Active report filters. `device` is a device id (`None` = every device).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    pub device: Option<String>,
    pub agent: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    #[serde(default)]
    pub period: Option<Period>,
    pub days: u32,
    pub device: Option<String>,
    pub agent: Option<String>,
}

/// Calendar windows are relative to the viewer's local date. Zero is the current window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Period {
    Day(u16),
    Week(u16),
    Month(u16),
    Year(u16),
}

impl Period {
    pub fn offset(self) -> u16 {
        match self {
            Self::Day(n) | Self::Week(n) | Self::Month(n) | Self::Year(n) => n,
        }
    }

    pub fn with_offset(self, n: u16) -> Self {
        match self {
            Self::Day(_) => Self::Day(n),
            Self::Week(_) => Self::Week(n),
            Self::Month(_) => Self::Month(n),
            Self::Year(_) => Self::Year(n),
        }
    }

    fn start(self, today: NaiveDate, back: u32) -> NaiveDate {
        match self {
            Self::Day(_) => today - Days::new(back.into()),
            Self::Week(_) => {
                today - Days::new(u64::from(back * 7 + today.weekday().num_days_from_monday()))
            }
            Self::Month(_) => today.with_day(1).unwrap() - Months::new(back),
            Self::Year(_) => NaiveDate::from_ymd_opt(today.year() - back as i32, 1, 1).unwrap(),
        }
    }

    pub fn dates(self, today: NaiveDate) -> (NaiveDate, NaiveDate) {
        let back = u32::from(self.offset());
        let first = self.start(today, back);
        let last = if back == 0 {
            today
        } else {
            self.start(today, back - 1) - Days::new(1)
        };
        (first, last)
    }
}

struct Window {
    first: NaiveDate,
    last: NaiveDate,
    days: u32,
    from_ms: i64,
    to_ms: i64,
    prev_from: i64,
}

impl Query {
    pub fn calendar(period: Period) -> Self {
        Self {
            period: Some(period),
            ..Self::default()
        }
    }

    fn window(&self, now: chrono::DateTime<Local>) -> Result<Window, String> {
        let today = now.date_naive();
        let (first, last, previous) = if let Some(period) = self.period {
            let (first, last) = period.dates(today);
            (
                first,
                last,
                period.start(today, u32::from(period.offset()) + 1),
            )
        } else {
            let days = self.days.clamp(1, 3650);
            let first = today - Days::new(u64::from(days - 1));
            (first, today, first - Days::new(days.into()))
        };
        Ok(Window {
            first,
            last,
            days: (last - first).num_days() as u32 + 1,
            from_ms: start_of_day(first)?,
            to_ms: if last == today {
                now.timestamp_millis() + 1
            } else {
                start_of_day(last + Days::new(1))?
            },
            prev_from: start_of_day(previous)?,
        })
    }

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
    #[serde(default)]
    pub skills: Vec<SkillRow>,
    #[serde(skip)]
    pub period: Option<Period>,
    #[serde(skip)]
    pub hourly: Vec<DayPoint>,
    pub daily: Vec<DayPoint>,
    pub sessions: Vec<SessionRow>,
    #[serde(default)]
    pub session_count: usize,
    pub facets: Facets,
}

impl Report {
    /// True when this snapshot answers `query` (used to drop stale worker replies).
    pub fn matches(&self, query: &Query) -> bool {
        self.period == query.period
            && (query.period.is_some() || self.days == query.days)
            && self.filter.device == query.device
            && self.filter.agent == query.agent
    }
}

// Group synced records in the viewer's time zone, regardless of their origin.
const LOCAL_DAY: &str = "date(ts_ms / 1000.0, 'unixepoch', 'localtime')";

pub(crate) fn start_of_day(date: NaiveDate) -> Result<i64, String> {
    let midnight = date.and_hms_opt(0, 0, 0).unwrap();
    // Some time zones skip midnight during a clock change.
    (0..1440)
        .find_map(|minute| {
            let time = midnight + chrono::Duration::minutes(minute);
            Local.from_local_datetime(&time).earliest()
        })
        .map(|dt| dt.timestamp_millis())
        .ok_or_else(|| format!("No local time on {date}"))
}

pub(crate) const TOKEN_SUM: &str = "(input + output + cache_read + cache_write)";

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
    // The unary plus keeps SQLite from walking usage_ts with random row lookups;
    // a sequential table scan is far cheaper for report-wide ranges.
    let mut sql = format!("+{} >= ? AND +{} < ?", col("ts_ms"), col("ts_ms"));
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

/// Materializes the filtered usage rows once so the planner scans the table
/// instead of picking a secondary index for grouping or window ordering.
fn usage_cte(filter: &Filter, from_ms: i64, to_ms: i64, out: &mut Vec<Value>) -> String {
    let where_sql = scope("", filter, from_ms, to_ms, out);
    format!("WITH u AS MATERIALIZED (SELECT * FROM usage WHERE {where_sql})")
}

/// Copies the filtered range into a temp table shared by every panel query.
fn create_scope(store: &Store, filter: &Filter, from_ms: i64, to_ms: i64) -> Result<(), String> {
    let mut values = Vec::new();
    let where_sql = scope("", filter, from_ms, to_ms, &mut values);
    let conn = store.conn();
    conn.execute_batch("DROP TABLE IF EXISTS temp.wt_scope")
        .map_err(|e| e.to_string())?;
    conn.execute(
        &format!("CREATE TEMP TABLE wt_scope AS SELECT * FROM usage WHERE {where_sql}"),
        params_from_iter(values.iter()),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn drop_scope(store: &Store) {
    let _ = store
        .conn()
        .execute_batch("DROP TABLE IF EXISTS temp.wt_scope");
}

const TOTALS_COLUMNS: &str = "COALESCE(SUM((input + output + cache_read + cache_write)),0),
    COALESCE(SUM(cost_micros),0), COUNT(*), COALESCE(SUM(input),0), COALESCE(SUM(output),0),
    COALESCE(SUM(cache_read),0), COALESCE(SUM(cache_write),0), COALESCE(SUM(reasoning),0),
    COUNT(DISTINCT date(ts_ms / 1000.0, 'unixepoch', 'localtime')),
    COALESCE(SUM(CASE WHEN cost_source='unpriced' THEN 1 ELSE 0 END),0)";

fn read_totals(store: &Store, sql: &str, values: &[Value]) -> Result<Totals, String> {
    store
        .conn()
        .query_row(sql, params_from_iter(values.iter()), |r| {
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
        })
        .map_err(|e| e.to_string())
}

fn totals_scope(store: &Store) -> Result<Totals, String> {
    read_totals(
        store,
        &format!("SELECT {TOTALS_COLUMNS} FROM wt_scope"),
        &[],
    )
}

fn totals_range(
    store: &Store,
    filter: &Filter,
    from_ms: i64,
    to_ms: i64,
) -> Result<Totals, String> {
    let mut values = Vec::new();
    let cte = usage_cte(filter, from_ms, to_ms, &mut values);
    read_totals(
        store,
        &format!("{cte} SELECT {TOTALS_COLUMNS} FROM u"),
        &values,
    )
}

fn query_rows<T>(
    store: &Store,
    sql: &str,
    values: &[Value],
    map: impl FnMut(&SqlRow<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, String> {
    let mut stmt = store.conn().prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params_from_iter(values), map)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

fn breakdown(store: &Store, select: &str, total_tokens: u64) -> Result<Vec<Row>, String> {
    let sql = format!(
        "SELECT {select}, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*) FROM wt_scope u GROUP BY 1 ORDER BY 2 DESC LIMIT 12"
    );
    let rows = query_rows(store, &sql, &[], |r| {
        Ok(Row {
            name: r.get(0)?,
            tokens: r.get(1)?,
            cost_micros: r.get(2)?,
            calls: r.get(3)?,
            share: 0.0,
        })
    });
    Ok(rows?
        .into_iter()
        .map(|mut row| {
            row.share = if total_tokens > 0 {
                row.tokens as f64 / total_tokens as f64
            } else {
                0.0
            };
            row
        })
        .collect())
}

#[derive(Clone, Default)]
pub struct ProfileStats {
    pub totals: Totals,
    pub peak: u64,
    pub longest: u32,
    pub current: u32,
    pub span_ms: u64,
    /// A full year ending on the last selected day for shorter periods.
    pub history: Vec<DayPoint>,
    pub daily: Vec<DayPoint>,
    pub hourly: Vec<DayPoint>,
    pub agents: Vec<Row>,
    pub models: Vec<Row>,
    pub projects: Vec<Row>,
    pub tools: Vec<(String, u64)>,
    pub skills: Vec<(String, u64)>,
    pub unnamed_skills: u64,
}

fn calendar_days(first: NaiveDate, days: u32, rows: Vec<DayPoint>) -> Vec<DayPoint> {
    let mut active = rows
        .into_iter()
        .map(|d| (d.day.clone(), d))
        .collect::<std::collections::HashMap<_, _>>();
    (0..days)
        .map(|offset| {
            let day = (first + Days::new(u64::from(offset))).to_string();
            active.remove(&day).unwrap_or_else(|| DayPoint {
                day,
                ..Default::default()
            })
        })
        .collect()
}

fn streaks(active: &[DayPoint], today: NaiveDate) -> Result<(u32, u32), String> {
    let mut longest = 0;
    let mut current = 0;
    let mut last = None;
    for point in active {
        let day = point.day.parse::<NaiveDate>().map_err(|e| e.to_string())?;
        current = if last == day.pred_opt() {
            current + 1
        } else {
            1
        };
        longest = longest.max(current);
        last = Some(day);
    }
    if last != Some(today) && last != today.pred_opt() {
        current = 0;
    }
    Ok((longest, current))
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
        let filter = Filter {
            device: query.device.clone(),
            agent: query.agent.clone(),
        };
        let now = Local::now();
        let Window {
            first,
            last,
            days,
            from_ms,
            to_ms,
            prev_from,
        } = query.window(now)?;
        // Keep all panels on one SQLite snapshot even during a concurrent scan.
        let snapshot = self
            .conn()
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<Report, String> {
            create_scope(self, &filter, from_ms, to_ms)?;
            let t = totals_scope(self)?;
            let prev = totals_range(self, &filter, prev_from, from_ms)?;
            let [agents, models, projects] = self.rankings(t.tokens)?;
            let devices = self.devices_breakdown(t.tokens)?;
            let tools = self.top_tools(12)?;
            let skills = self.skills_scope()?;
            let daily = calendar_days(first, days, self.active_days_scope()?);
            let hourly = if matches!(query.period, Some(Period::Day(_))) {
                self.hourly()?
            } else {
                Vec::new()
            };
            let sessions = self.session_rows(from_ms, to_ms, "", 0, false)?;
            let facets = self.facets(from_ms, to_ms)?;
            snapshot.commit().map_err(|e| e.to_string())?;
            Ok(Report {
                generated_at_ms: now.timestamp_millis(),
                days,
                from_day: first.to_string(),
                to_day: last.to_string(),
                filter: filter.clone(),
                totals: t,
                prev,
                agents,
                models,
                projects,
                devices,
                tools,
                skills,
                period: query.period,
                hourly,
                daily,
                session_count: sessions.total,
                sessions: sessions.rows,
                facets,
            })
        })();
        drop_scope(self);
        result
    }

    fn devices_breakdown(&self, total_tokens: u64) -> Result<Vec<DeviceRow>, String> {
        let sql = format!(
            "SELECT u.device_id, COALESCE(d.name, 'Unknown device'), COALESCE(d.platform, ''),
                    COALESCE(d.is_local, 0), SUM({}), SUM(u.cost_micros), COUNT(*), MAX(u.ts_ms)
             FROM wt_scope u LEFT JOIN devices d ON d.device_id = u.device_id
             GROUP BY u.device_id ORDER BY 5 DESC LIMIT 16",
            "(u.input + u.output + u.cache_read + u.cache_write)"
        );
        let rows = query_rows(self, &sql, &[], |r| {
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
        Ok(rows?
            .into_iter()
            .map(|mut row| {
                row.share = if total_tokens > 0 {
                    row.tokens as f64 / total_tokens as f64
                } else {
                    0.0
                };
                row
            })
            .collect())
    }

    fn facets(&self, from_ms: i64, to_ms: i64) -> Result<Facets, String> {
        let mut values = Vec::new();
        let cte = usage_cte(&Filter::default(), from_ms, to_ms, &mut values);
        let agents = query_rows(
            self,
            &format!(
                "{cte} SELECT agent FROM u
                     GROUP BY agent ORDER BY SUM({TOKEN_SUM}) DESC LIMIT 12"
            ),
            &values,
            |r| r.get(0),
        )?;
        let devices = query_rows(
            self,
            "SELECT device_id, name, platform, is_local, last_seen_ms FROM devices
             ORDER BY is_local DESC, last_seen_ms DESC LIMIT 16",
            &[],
            |r| {
                Ok(DeviceInfo {
                    device_id: r.get(0)?,
                    name: r.get(1)?,
                    platform: r.get(2)?,
                    is_local: r.get::<_, i64>(3)? != 0,
                    last_seen_ms: r.get(4)?,
                })
            },
        )?;
        Ok(Facets { agents, devices })
    }

    fn top_tools(&self, limit: usize) -> Result<Vec<ToolRow>, String> {
        let values = [Value::Integer(limit as i64)];
        let sql =
            "SELECT t.kind, t.name, t.server, SUM(t.count) AS calls, COUNT(DISTINCT u.id) AS turns,
                    SUM(u.cost_micros) AS cost
             FROM wt_scope u JOIN turn_tools t ON t.usage_id = u.id
             GROUP BY t.kind, COALESCE(t.server, ''), t.name
             ORDER BY cost DESC, calls DESC LIMIT ?";
        query_rows(self, sql, &values, |r| {
            Ok(ToolRow {
                kind: r.get(0)?,
                name: r.get(1)?,
                server: r.get(2)?,
                calls: r.get(3)?,
                turns: r.get(4)?,
                cost_micros: r.get(5)?,
            })
        })
    }

    fn skills_scope(&self) -> Result<Vec<SkillRow>, String> {
        let sql = format!(
            "WITH invocations AS (
                SELECT u.id, CASE WHEN t.kind = 'tool' OR lower(trim(t.name)) IN ('', 'unknown')
                    THEN '' ELSE trim(t.name) END AS skill, SUM(t.count) AS calls,
                    {TOKEN_SUM} AS tokens, u.cost_micros, u.cost_source, u.ts_ms
                FROM wt_scope u JOIN turn_tools t ON t.usage_id = u.id
                WHERE t.kind = 'skill' OR (t.kind = 'tool' AND lower(t.name) = 'skill')
                GROUP BY u.id, skill
            )
            SELECT skill, SUM(calls), COUNT(*), SUM(tokens), SUM(cost_micros),
                   SUM(cost_source = 'unpriced'), MAX(ts_ms)
            FROM invocations GROUP BY skill ORDER BY 2 DESC, 1"
        );
        query_rows(self, &sql, &[], |r| {
            Ok(SkillRow {
                name: r.get(0)?,
                calls: r.get(1)?,
                turns: r.get(2)?,
                tokens: r.get(3)?,
                cost_micros: r.get(4)?,
                unpriced_turns: r.get(5)?,
                last_used_ms: r.get(6)?,
            })
        })
    }

    fn hourly(&self) -> Result<Vec<DayPoint>, String> {
        let sql = format!(
            "SELECT CAST(strftime('%H', ts_ms / 1000.0, 'unixepoch', 'localtime') AS INTEGER),
            SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*) FROM wt_scope GROUP BY 1"
        );
        let mut points: Vec<_> = (0..24)
            .map(|hour| DayPoint {
                day: format!("{hour:02}:00"),
                ..Default::default()
            })
            .collect();
        for (hour, tokens, cost_micros, calls) in query_rows(self, &sql, &[], |r| {
            Ok((r.get::<_, usize>(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })? {
            let point = &mut points[hour];
            point.tokens = tokens;
            point.cost_micros = cost_micros;
            point.calls = calls;
        }
        Ok(points)
    }

    fn active_days_scope(&self) -> Result<Vec<DayPoint>, String> {
        self.active_days("wt_scope", &[])
    }

    fn active_days(&self, source: &str, values: &[Value]) -> Result<Vec<DayPoint>, String> {
        let sql = format!(
            "SELECT {LOCAL_DAY}, SUM({TOKEN_SUM}), SUM(cost_micros), COUNT(*)
             FROM {source} GROUP BY 1 ORDER BY 1"
        );
        query_rows(self, &sql, values, |r| {
            Ok(DayPoint {
                day: r.get(0)?,
                tokens: r.get(1)?,
                cost_micros: r.get(2)?,
                calls: r.get(3)?,
            })
        })
    }

    fn rankings(&self, tokens: u64) -> Result<[Vec<Row>; 3], String> {
        let rank = |field: &str| breakdown(self, field, tokens);
        Ok([
            rank("agent")?,
            rank("model")?,
            rank(
                "COALESCE((SELECT label FROM projects p WHERE p.project_id = u.project_id), 'no project')",
            )?,
        ])
    }

    pub fn profile(&self, device: Option<String>) -> Result<ProfileStats, String> {
        self.profile_period(device, None)
    }

    pub fn profile_period(
        &self,
        device: Option<String>,
        period: Option<Period>,
    ) -> Result<ProfileStats, String> {
        let now = Local::now();
        let window = Query {
            period,
            days: 365,
            ..Query::default()
        }
        .window(now)?;
        let from_ms = if period.is_some() {
            window.from_ms
        } else {
            i64::MIN
        };
        let filter = Filter {
            device,
            agent: None,
        };
        let snapshot = self
            .conn()
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<ProfileStats, String> {
            create_scope(self, &filter, from_ms, window.to_ms)?;
            let totals = totals_scope(self)?;
            let [agents, models, projects] = self.rankings(totals.tokens)?;
            let active = self.active_days_scope()?;
            let (longest, current) = streaks(&active, window.last)?;
            let peak = active.iter().map(|d| d.tokens).max().unwrap_or_default();
            let daily = calendar_days(window.first, window.days, active);
            let history = if window.days < 365 {
                let first = window.last - Days::new(364);
                let mut values = Vec::new();
                let where_sql = scope(
                    "",
                    &filter,
                    start_of_day(first)?,
                    window.from_ms,
                    &mut values,
                );
                let mut earlier = self.active_days(&format!("usage WHERE {where_sql}"), &values)?;
                earlier.extend(daily.iter().cloned());
                calendar_days(first, 365, earlier)
            } else {
                Vec::new()
            };
            let span = self
                .conn()
                .query_row(
                    "SELECT COALESCE(MAX(span), 0) FROM (
             SELECT MAX(ts_ms) - MIN(ts_ms) AS span FROM wt_scope
             GROUP BY device_id, agent, session_id)",
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            let top = |kind: &str| {
                query_rows(
                    self,
                    &format!(
                        "SELECT t.name, SUM(t.count) FROM turn_tools t JOIN wt_scope u ON u.id = t.usage_id
             WHERE {kind}
             GROUP BY t.name ORDER BY 2 DESC, 1 LIMIT 5"
                    ),
                    &[],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            };
            let tools =
                top("t.kind != 'skill' AND NOT (t.kind = 'tool' AND lower(t.name) = 'skill')")?;
            let rows = self.skills_scope()?;
            let unnamed_skills = rows
                .iter()
                .filter(|r| r.name.is_empty())
                .map(|r| r.calls)
                .sum();
            let skills = rows
                .into_iter()
                .filter(|r| !r.name.is_empty())
                .take(5)
                .map(|r| (r.name, r.calls))
                .collect();
            let hourly = if matches!(period, Some(Period::Day(_))) {
                self.hourly()?
            } else {
                Vec::new()
            };
            snapshot.commit().map_err(|e| e.to_string())?;
            Ok(ProfileStats {
                totals,
                peak,
                longest,
                current,
                span_ms: span,
                history,
                hourly,
                daily,
                agents,
                models,
                projects,
                tools,
                skills,
                unnamed_skills,
            })
        })();
        drop_scope(self);
        result
    }

    pub fn sessions_page(
        &self,
        query: &Query,
        search: &str,
        page: usize,
    ) -> Result<SessionPage, String> {
        let Window { from_ms, to_ms, .. } = query.window(Local::now())?;
        let filter = Filter {
            device: query.device.clone(),
            agent: query.agent.clone(),
        };
        let snapshot = self
            .conn()
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<SessionPage, String> {
            create_scope(self, &filter, from_ms, to_ms)?;
            let page = self.session_rows(from_ms, to_ms, search.trim(), page, true)?;
            snapshot.commit().map_err(|e| e.to_string())?;
            Ok(page)
        })();
        drop_scope(self);
        result
    }

    fn session_rows(
        &self,
        from_ms: i64,
        to_ms: i64,
        search: &str,
        page: usize,
        details: bool,
    ) -> Result<SessionPage, String> {
        let limit: Value = (SESSION_PAGE_SIZE as i64).into();
        let offset: Value = i64::try_from(page.saturating_mul(SESSION_PAGE_SIZE))
            .unwrap_or(i64::MAX)
            .into();
        // The single MAX aggregate picks project/model from the latest turn,
        // avoiding a ROW_NUMBER window over every turn in the range.
        let (filter_sql, values) = if search.is_empty() {
            (String::new(), vec![limit, offset])
        } else {
            (
                ", matched AS (
                    SELECT DISTINCT agent, session_id, device_id FROM turns
                    WHERE instr(lower(agent || ' ' || session_id || ' ' || device || ' ' ||
                        project || ' ' || model), lower(?)) > 0
                 )"
                .to_string(),
                vec![search.to_string().into(), limit, offset],
            )
        };
        let join_sql = if search.is_empty() {
            ""
        } else {
            "JOIN matched m ON m.agent = g.agent
                AND m.session_id = g.session_id AND m.device_id = g.device_id"
        };
        let sql = format!(
            "WITH turns AS (
                SELECT u.agent AS agent, u.session_id AS session_id, u.device_id AS device_id,
                       COALESCE(d.name, 'Unknown') AS device, COALESCE(p.label, '') AS project,
                       u.model AS model, u.ts_ms AS ts_ms, {TOKEN_SUM} AS tokens,
                       u.cost_micros AS cost, u.id AS id
                FROM wt_scope u LEFT JOIN devices d ON d.device_id = u.device_id
                LEFT JOIN projects p ON p.project_id = u.project_id
             ), grouped AS (
                SELECT agent, session_id, device_id, device, project, model,
                       CAST(substr(MAX(printf('%015d', ts_ms) || id), 1, 15) AS INTEGER) AS last_used,
                       SUM(tokens) AS tokens, SUM(cost) AS cost, COUNT(*) AS calls
                FROM turns GROUP BY agent, session_id, device_id
             ){filter_sql}
             SELECT g.agent, g.session_id, g.device, g.project, g.model, g.last_used,
                    g.tokens, g.cost, g.calls, COUNT(*) OVER (), g.device_id
             FROM grouped g {join_sql}
             ORDER BY g.last_used DESC, g.agent, g.device_id, g.session_id LIMIT ? OFFSET ?"
        );
        let rows = query_rows(self, &sql, &values, |r| {
            Ok((
                SessionRow {
                    agent: r.get(0)?,
                    session_id: r.get(1)?,
                    device: r.get(2)?,
                    project: r.get(3)?,
                    model: r.get(4)?,
                    ts_ms: r.get(5)?,
                    tokens: r.get(6)?,
                    cost_micros: r.get(7)?,
                    calls: r.get(8)?,
                },
                r.get::<_, usize>(9)?,
                r.get::<_, String>(10)?,
            ))
        })?;
        let mut result = SessionPage::default();
        for (row, total, device_id) in rows {
            result.total = total;
            if details {
                let costs = query_rows(self, &format!(
                    "SELECT model, SUM({TOKEN_SUM}), COUNT(*), SUM(cost_micros), SUM(cost_source = 'unpriced')
                     FROM usage WHERE agent = ? AND session_id = ? AND device_id = ? AND ts_ms >= ? AND ts_ms < ?
                     GROUP BY model ORDER BY 4 DESC, model"
                ), &[row.agent.clone().into(),row.session_id.clone().into(),device_id.into(),from_ms.into(),to_ms.into()], |r| {
                    Ok(SessionCost { model:r.get(0)?,tokens:r.get(1)?,calls:r.get(2)?,cost_micros:r.get(3)?,unpriced:r.get(4)? })
                })?;
                result.costs.push(costs);
            }
            result.rows.push(row);
        }
        Ok(result)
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
    fn sessions_search_pages_and_costs_use_the_whole_session() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = crate::now_ms();
        let mut records = (0..20)
            .map(|i| {
                rec(
                    &format!("id{i}"),
                    "codex",
                    "demo",
                    "z-first",
                    now - 2000 - i,
                )
            })
            .collect::<Vec<_>>();
        let mut later = rec("latest", "codex", "demo", "a-latest", now - 1000);
        later.session_id = records[0].session_id.clone();
        records.push(later);
        store
            .apply_records("codex", &records, &Pricing::bundled())
            .unwrap();
        let query = Query::days(7);
        let report = store.report_query(&query).unwrap();
        assert_eq!(report.session_count, 20);
        assert_eq!(report.sessions.len(), SESSION_PAGE_SIZE);
        assert_eq!(report.sessions[0].model, "a-latest");
        let first = store.sessions_page(&query, "FIRST", 0).unwrap();
        assert_eq!(first.total, 20);
        assert_eq!(first.rows[0].calls, 2);
        assert_eq!(first.costs[0].len(), 2);
        assert_eq!(
            first.costs[0]
                .iter()
                .map(|row| row.cost_micros)
                .sum::<i64>(),
            first.rows[0].cost_micros
        );
        assert_eq!(
            store.sessions_page(&query, "demo", 1).unwrap().rows.len(),
            6
        );
        assert_eq!(store.sessions_page(&query, "%", 0).unwrap().total, 0);
        assert_eq!(
            store
                .sessions_page(
                    &Query {
                        agent: Some("pi".into()),
                        ..query
                    },
                    "",
                    0
                )
                .unwrap()
                .total,
            0
        );
    }

    #[test]
    fn new_prices_fill_only_missing_costs() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = crate::now_ms();
        let mut missing = rec("missing", "codex", "demo", "gpt-6.2-sol", now);
        missing.reported_cost_micros = None;
        let reported = rec("reported", "codex", "demo", "gpt-6.2-sol", now);
        let mut old = Pricing::bundled();
        old.models.clear();
        store
            .apply_records("codex", &[missing, reported], &old)
            .unwrap();
        let prices = Pricing::bundled();
        assert_eq!(store.update_prices(&prices, true).unwrap(), 1);
        assert_eq!(store.update_prices(&prices, true).unwrap(), 0);
        let report = store.report(1).unwrap();
        assert_eq!(report.totals.unpriced_calls, 0);
        assert_eq!(report.totals.cost_micros, 5_000);
    }

    #[test]
    fn skill_totals_count_each_turn_once_in_the_selected_window() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let day = Local::now().date_naive();
        let mut a = rec("a", "codex", "project", "model", start_of_day(day).unwrap());
        let skill = wt_core::ToolUse::classify("Skill", Some("docs"));
        a.tools = vec![
            skill.clone(),
            skill,
            wt_core::ToolUse::classify("Skill", Some("review")),
        ];
        let b = rec(
            "b",
            "codex",
            "project",
            "model",
            start_of_day(day - Days::new(15)).unwrap(),
        );
        store
            .apply_records("codex", &[a, b], &Pricing::bundled())
            .unwrap();
        let report = store.report(7).unwrap();
        assert_eq!(report.daily.len(), 7);
        assert_eq!(report.daily.iter().map(|d| d.calls).sum::<u64>(), 1);
        assert_eq!(report.skills[0].name, "docs");
        assert_eq!(
            (
                report.skills[0].calls,
                report.skills[0].turns,
                report.skills[0].tokens,
                report.skills[0].cost_micros
            ),
            (2, 1, 1100, 2000)
        );
        assert_eq!(report.skills[1].tokens, 1100);
        let mut q = Query::days(7);
        q.agent = Some("other".into());
        assert!(store.report_query(&q).unwrap().skills.is_empty());
    }

    #[test]
    fn profile_covers_lifetime_but_limits_the_chart_and_scopes_devices() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let today = Local::now().date_naive();
        let at = |days| start_of_day(today - Days::new(days)).unwrap();
        let mut records = [
            rec("a", "codex", "demo", "model", at(400)),
            rec("b", "codex", "demo", "model", at(399)),
            rec("c", "codex", "demo", "model", at(398)),
            rec("d", "codex", "demo", "model", at(1)),
            rec("e", "codex", "demo", "model", at(1) + 60000),
        ];
        records[4].session_id = records[3].session_id.clone();
        store
            .apply_records("codex", &records, &Pricing::bundled())
            .unwrap();
        store
            .conn()
            .execute("UPDATE usage SET device_id = 'other' WHERE id = 'a'", [])
            .unwrap();
        let stats = store.profile(None).unwrap();
        assert_eq!(stats.totals.tokens, 5500);
        assert_eq!(stats.daily.len(), 365);
        assert_eq!(stats.daily.iter().map(|d| d.calls).sum::<u64>(), 2);
        assert_eq!(
            (stats.longest, stats.current, stats.peak, stats.span_ms),
            (3, 1, 2200, 60000)
        );
        let scoped = store.profile(Some("other".into())).unwrap();
        assert_eq!(
            (
                scoped.totals.calls,
                scoped.longest,
                scoped.current,
                scoped.span_ms
            ),
            (1, 1, 0, 0)
        );
    }

    #[test]
    fn calendar_periods_cross_years_and_include_leap_day() {
        let date = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
        let today = date(2024, 3, 1);
        assert_eq!(Period::Week(0).dates(today), (date(2024, 2, 26), today));
        assert_eq!(
            Period::Month(1).dates(today),
            (date(2024, 2, 1), date(2024, 2, 29))
        );
        assert_eq!(
            Period::Year(1).dates(today),
            (date(2023, 1, 1), date(2023, 12, 31))
        );
        assert_eq!(
            Period::Week(1).dates(date(2026, 1, 5)),
            (date(2025, 12, 29), date(2026, 1, 4))
        );
    }

    #[test]
    fn historical_day_scopes_totals_hours_sessions_and_profile() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let today = Local::now().date_naive();
        let start = start_of_day(today - Days::new(1)).unwrap();
        let records = [
            rec("before", "codex", "demo", "model", start - 1),
            rec("during", "codex", "demo", "model", start),
            rec(
                "after",
                "codex",
                "demo",
                "model",
                start_of_day(today).unwrap(),
            ),
        ];
        store
            .apply_records("codex", &records, &Pricing::bundled())
            .unwrap();
        let query = Query::calendar(Period::Day(1));
        let report = store.report_query(&query).unwrap();
        assert_eq!(report.prev.calls, 1);
        assert_eq!(report.totals.calls, 1);
        assert_eq!(report.hourly.len(), 24);
        assert_eq!(
            report.hourly.iter().map(|d| d.tokens).sum::<u64>(),
            report.totals.tokens
        );
        assert_eq!(
            store.sessions_page(&query, "", 0).unwrap().rows[0].session_id,
            "ses-during"
        );
        let profile = store.profile_period(None, query.period).unwrap();
        assert_eq!(profile.daily.len(), 1);
        assert_eq!(profile.history.len(), 365);
        assert_eq!(profile.history.last().unwrap().day, report.to_day);
        assert_eq!(profile.history.iter().map(|d| d.calls).sum::<u64>(), 2);
        assert_eq!(profile.totals.tokens, report.totals.tokens);
    }

    #[test]
    fn calendar_windows_match_daily_buckets_across_devices() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let first = Local::now().date_naive() - Days::new(1);
        let boundary = start_of_day(first).unwrap();
        let records = [
            rec("previous", "codex", "demo", "model", boundary - 1),
            rec("current", "codex", "demo", "model", boundary),
        ];
        store
            .apply_records("codex", &records, &Pricing::bundled())
            .unwrap();
        store
            .conn()
            .execute("UPDATE usage SET day = '2000-01-01'", [])
            .unwrap();
        let report = store.report(2).unwrap();
        assert_eq!(report.prev.calls, 1);
        assert_eq!(report.totals.calls, 1);
        assert_eq!(report.totals.active_days, 1);
        assert_eq!(report.daily[0].tokens, report.totals.tokens);
        assert_eq!(report.daily[0].day, report.from_day);
    }

    #[test]
    fn breakdowns_group_by_each_distinct_value() {
        let dir = std::env::temp_dir().join(format!("wt-report-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("report.db");
        let _ = std::fs::remove_file(&db);
        let mut store = Store::open(&db).unwrap();
        let now = crate::now_ms();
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
