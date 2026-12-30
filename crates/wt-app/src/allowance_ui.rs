use super::*;
use sync_ui::{sync_field, sync_ghost_button, sync_primary_button};
use wt_store::allowance::LimitWindow;

const AGENTS: [&str; 6] = ["codex", "claude-code", "opencode", "zcode", "omp", "pi"];

impl App {
    pub(super) fn select_plan(&mut self, agent: &str) {
        self.allowance_agent = agent.to_string();
        self.allowance_error = None;
        let plan = self
            .allowances
            .counters
            .iter()
            .find(|c| c.agent == agent)
            .and_then(|c| c.plan.as_ref());
        self.allowance_day = TextEdit::new(plan.map_or(1, |p| p.reset_day).to_string());
        self.allowance_cap = TextEdit::new(
            plan.and_then(|p| p.cap)
                .map(|cap| cap.to_string())
                .unwrap_or_default(),
        );
    }

    pub(super) fn save_plan(&mut self, remove: bool) {
        let agent = self.allowance_agent.clone();
        self.allowance_error = None;
        let plan = if remove {
            None
        } else {
            let Ok(reset_day @ 1..=31) = self.allowance_day.text.trim().parse::<u32>() else {
                self.allowance_error = Some("Enter a renewal day from 1 to 31.".into());
                return;
            };
            let cap = self.allowance_cap.text.trim().replace(',', "");
            let cap = if cap.is_empty() {
                None
            } else {
                let Ok(n @ 1..) = cap.parse::<u64>() else {
                    self.allowance_error =
                        Some("Enter a positive whole number of tokens, or leave it blank.".into());
                    return;
                };
                Some(n)
            };
            Some(Plan {
                agent: agent.clone(),
                reset_day,
                cap,
            })
        };
        if self.jobs.send(Job::SavePlan { agent, plan }).is_err() {
            self.allowance_error = Some("The background worker stopped.".into());
        }
    }
}

fn window_card(window: &LimitWindow, p: &Pal) -> El {
    let name = match window.minutes {
        300 => "5-hour allowance".to_string(),
        10080 => "Weekly allowance".to_string(),
        n if n.is_multiple_of(60) => format!("{}-hour allowance", n / 60),
        n => format!("{n}-minute allowance"),
    };
    let now = Local::now();
    let reset = window
        .reset_ms
        .and_then(DateTime::from_timestamp_millis)
        .map(|dt| dt.with_timezone(&Local));
    let expired = reset.is_some_and(|dt| dt <= now);
    let status = if expired {
        "Waiting for an updated reading".to_string()
    } else {
        format!("{:.1}% left", (100.0 - window.used_percent).max(0.0))
    };
    let reset = match reset {
        Some(dt) if expired => format!("Reset {}", dt.format("%b %-d, %H:%M")),
        Some(dt) => format!("Resets {}", dt.format("%a, %b %-d at %H:%M")),
        None => "Reset time unavailable".into(),
    };
    let tint = if expired {
        p.text_muted
    } else if window.used_percent >= 90.0 {
        p.warning
    } else {
        p.primary_hi
    };
    let mut tile = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(9.0)
        .padding(16.0)
        .radius(13.0)
        .fill(p.bg.alpha(0.65))
        .child(text(name).font(st_name()).color(p.text_secondary).wrap())
        .child(
            text(status)
                .font(if expired { st_name() } else { st_big() })
                .color(tint)
                .wrap(),
        );
    if !expired {
        tile = tile.child(flex_bar(
            (1.0 - window.used_percent / 100.0).clamp(0.0, 1.0),
            tint,
            p,
            7.0,
        ));
    }
    tile.child(
        text(reset)
            .font(st_caption())
            .color(p.text_secondary)
            .wrap(),
    )
}

pub(super) fn view(s: &App, p: &Pal) -> El {
    let mut account = card("codex-allowance", p.primary, p);
    if let Some(data) = &s.allowances.codex {
        let title = match data.plan.as_str() {
            "plus" => "ChatGPT Plus".to_string(),
            "pro" => "ChatGPT Pro".to_string(),
            "business" => "ChatGPT Business".to_string(),
            "" => "Codex".into(),
            plan => format!("Codex · {plan}"),
        };
        let mut windows = row().w_full().gap(12.0);
        for window in &data.windows {
            windows = windows.child(window_card(window, p));
        }
        account = account.child(card_header(&title, &format!("Last reported by Codex · {}", fmt_when(data.observed_ms)), p))
            .child(windows)
            .child(text("The provider reports percentages and reset times. Your plan can share usage across ChatGPT and Codex.")
                .font(st_caption()).color(p.text_muted).wrap());
    } else {
        account = account.child(card_header("ChatGPT and Codex", "Use Codex with your ChatGPT account to see its reported limits here. Check Settings → Usage in ChatGPT for current limits.", p));
    }
    let mut counters = card("manual-allowances", p.violet, p)
        .child(card_header("Monthly counters", "Active harnesses appear automatically. Calendar totals include cached tokens across devices. Set a renewal day and optional limit to track a different cycle.",p));
    for counter in &s.allowances.counters {
        let remaining = counter
            .plan
            .as_ref()
            .and_then(|plan| plan.cap)
            .map(|cap| {
                format!(
                    " · {} left of {}",
                    fmt_tokens(cap.saturating_sub(counter.used)),
                    fmt_tokens(cap)
                )
            })
            .unwrap_or_default();
        counters = counters.child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .flex_wrap()
                .child(
                    text(agent_name(&counter.agent))
                        .font(st_name())
                        .color(p.text)
                        .w(105.0),
                )
                .child(
                    text(format!(
                        "{} tokens used{remaining}",
                        fmt_tokens(counter.used)
                    ))
                    .font(st_caption())
                    .color(p.text_secondary)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
                )
                .child(
                    text(if counter.plan.is_some() {
                        format!("Renews {}", counter.resets.format("%b %-d"))
                    } else {
                        format!(
                            "Calendar month · Resets {}",
                            counter.resets.format("%b %-d")
                        )
                    })
                    .font(st_caption())
                    .color(p.text_secondary)
                    .single_line(),
                ),
        );
    }
    let mut agents = row().w_full().gap(5.0).flex_wrap();
    for agent in AGENTS {
        agents = agents.child(filter_chip(
            format!("allowance-{agent}"),
            agent_name(agent),
            s.allowance_agent == agent,
            agent_tint(agent, p),
            move |s, _| s.select_plan(agent),
            p,
        ));
    }
    let mut actions = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(
            text("Renewal day")
                .font(st_caption())
                .color(p.text_secondary)
                .single_line(),
        )
        .child(sync_field(
            "allowance-day",
            "Renewal day",
            "Day of month (1–31)",
            &s.allowance_day,
            p,
            |s| &mut s.allowance_day,
        ))
        .child(
            text("Monthly tokens")
                .font(st_caption())
                .color(p.text_secondary)
                .single_line(),
        )
        .child(sync_field(
            "allowance-cap",
            "Monthly tokens",
            "Optional",
            &s.allowance_cap,
            p,
            |s| &mut s.allowance_cap,
        ))
        .child(sync_primary_button(
            "allowance-save",
            "Save",
            |s, _| s.save_plan(false),
            p,
        ));
    if s.allowances
        .counters
        .iter()
        .any(|c| c.agent == s.allowance_agent && c.plan.is_some())
    {
        actions = actions.child(sync_ghost_button(
            "allowance-remove",
            "Use calendar month",
            p.negative,
            |s, _| s.save_plan(true),
            p,
        ));
    }
    let mut page = col()
        .key("tab-allowances")
        .w_full()
        .gap(16.0)
        .child(account)
        .child(counters.child(agents).child(actions));
    if let Some(error) = &s.allowance_error {
        page = page.child(
            text(error.clone())
                .font(st_caption())
                .color(p.negative)
                .wrap(),
        );
    }
    page
}
