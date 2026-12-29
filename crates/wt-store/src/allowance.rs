//! Account limits from local Codex events and optional user-defined token counters.
use crate::{
    Store,
    report::{TOKEN_SUM, start_of_day},
};
use chrono::{Datelike, Local, Months, NaiveDate};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
pub use wt_parsers::codex::{CodexAllowance, LimitWindow};

#[derive(Debug, Clone, Default)]
pub struct Allowances {
    pub codex: Option<CodexAllowance>,
    pub counters: Vec<Counter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub agent: String,
    pub reset_day: u32,
    pub cap: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Counter {
    pub agent: String,
    pub plan: Option<Plan>,
    pub used: u64,
    pub resets: NaiveDate,
}

impl Plan {
    fn window(&self, today: NaiveDate) -> Result<(NaiveDate, NaiveDate), String> {
        if !(1..=31).contains(&self.reset_day) || self.cap == Some(0) {
            return Err("Use a reset day from 1 to 31 and a positive token limit.".into());
        }
        let month = today.with_day(1).unwrap();
        let renewal = |first: NaiveDate| {
            let last = (first + Months::new(1)).pred_opt().unwrap();
            first.with_day(self.reset_day.min(last.day())).unwrap()
        };
        let start = if renewal(month) > today {
            month - Months::new(1)
        } else {
            month
        };
        Ok((renewal(start), renewal(start + Months::new(1))))
    }
}

impl Store {
    pub fn save_plan(&self, agent: &str, plan: Option<&Plan>) -> Result<(), String> {
        if !wt_parsers::all().iter().any(|parser| parser.id() == agent) {
            return Err("Unknown agent.".into());
        }
        let key = format!("allowance:{agent}");
        if let Some(plan) = plan {
            if plan.agent != agent {
                return Err("The plan agent does not match.".into());
            }
            plan.window(Local::now().date_naive())?;
            let value = serde_json::to_string(plan).map_err(|e| e.to_string())?;
            self.conn()
                .execute(
                    "INSERT INTO meta(key, value) VALUES (?1, ?2)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![key, value],
                )
                .map_err(|e| e.to_string())?;
        } else {
            self.conn()
                .execute("DELETE FROM meta WHERE key=?1", [key])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn allowances(&self) -> Result<Allowances, String> {
        Ok(Allowances {
            codex: wt_parsers::codex::latest_allowance(),
            counters: self.monthly_counters(Local::now())?,
        })
    }

    fn monthly_counters(&self, now: chrono::DateTime<Local>) -> Result<Vec<Counter>, String> {
        let mut counters = Vec::new();
        let today = now.date_naive();
        let month = today.with_day(1).unwrap();
        for parser in wt_parsers::all() {
            let agent = parser.id();
            let key = format!("allowance:{agent}");
            let raw = self
                .conn()
                .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .map_err(|e| e.to_string())?;
            let plan: Option<Plan> = raw
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|e| e.to_string())?;
            let (start, resets) = match &plan {
                Some(plan) => plan.window(today)?,
                None => (month, month + Months::new(1)),
            };
            let used = self
                .conn()
                .query_row(
                    &format!(
                        "SELECT COALESCE(SUM({TOKEN_SUM}), 0) FROM usage
                          WHERE agent=?1 AND ts_ms>=?2 AND ts_ms<=?3
                          HAVING COUNT(*) > 0 OR ?4"
                    ),
                    params![
                        agent,
                        start_of_day(start)?,
                        now.timestamp_millis(),
                        plan.is_some()
                    ],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if let Some(used) = used {
                counters.push(Counter {
                    agent: agent.into(),
                    plan,
                    used,
                    resets,
                });
            }
        }
        Ok(counters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monthly_reset_clamps_to_last_day_and_recovers_next_month() {
        let plan = Plan {
            agent: "pi".into(),
            reset_day: 31,
            cap: Some(100),
        };
        let date = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        assert_eq!(
            plan.window(date(2, 27)).unwrap(),
            (date(1, 31), date(2, 28))
        );
        assert_eq!(
            plan.window(date(2, 28)).unwrap(),
            (date(2, 28), date(3, 31))
        );
    }

    #[test]
    fn automatic_counters_follow_calendar_month_and_restore_after_override() {
        use chrono::TimeZone;
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let now = Local.with_ymd_and_hms(2026, 3, 10, 12, 0, 0).unwrap();
        let first = start_of_day(now.date_naive().with_day(1).unwrap()).unwrap();
        let records =
            [first - 1, first, now.timestamp_millis() + 1].map(|ts_ms| wt_core::UsageRecord {
                id: ts_ms.to_string(),
                agent: "pi",
                session_id: "test".into(),
                turn_key: ts_ms.to_string(),
                ts_ms,
                project_path: None,
                model_raw: "test".into(),
                input: 10,
                output: 5,
                cache_read: 2,
                cache_write: 3,
                reasoning: 0,
                reported_cost_micros: None,
                tools: vec![],
            });
        store
            .apply_records("pi", &records, &wt_core::Pricing::bundled())
            .unwrap();
        let counters = store.monthly_counters(now).unwrap();
        assert_eq!(counters.len(), 1);
        assert_eq!(counters[0].used, 20);
        assert_eq!(
            counters[0].resets,
            NaiveDate::from_ymd_opt(2026, 4, 1).unwrap()
        );
        assert!(counters[0].plan.is_none());
        let plan = Plan {
            agent: "pi".into(),
            reset_day: 15,
            cap: Some(100),
        };
        store.save_plan("pi", Some(&plan)).unwrap();
        assert_eq!(store.monthly_counters(now).unwrap()[0].used, 40);
        store.save_plan("pi", None).unwrap();
        assert_eq!(store.monthly_counters(now).unwrap()[0].used, 20);
    }

    #[test]
    fn manual_plan_persists_and_can_be_removed() {
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let plan = Plan {
            agent: "pi".into(),
            reset_day: 1,
            cap: None,
        };
        store.save_plan("pi", Some(&plan)).unwrap();
        assert!(
            store
                .save_plan(
                    "pi",
                    Some(&Plan {
                        reset_day: 0,
                        ..plan
                    })
                )
                .is_err()
        );
        let value: String = store
            .conn()
            .query_row("SELECT value FROM meta WHERE key='allowance:pi'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(serde_json::from_str::<Plan>(&value).unwrap().reset_day, 1);
        store.save_plan("pi", None).unwrap();
        assert_eq!(
            store
                .conn()
                .query_row(
                    "SELECT COUNT(*) FROM meta WHERE key='allowance:pi'",
                    [],
                    |r| r.get::<_, u32>(0)
                )
                .unwrap(),
            0
        );
    }
}
