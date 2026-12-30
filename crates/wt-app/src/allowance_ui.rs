use super::*;
use wt_store::allowance::LimitWindow;

fn subscription_prices(plan: &str) -> Option<(String, String)> {
    // Codex reports the plan, not the invoice. Only use unambiguous USD list prices.
    let cents: u64 = match plan {
        "free" => 0,
        "plus" => 2_000,
        "pro_100" => 10_000,
        "pro_200" => 20_000,
        "pro_500" => 50_000,
        _ => return None,
    };
    Some(price_labels(cents))
}

fn price_labels(cents: u64) -> (String, String) {
    let monthly = if cents.is_multiple_of(100) {
        format!("${}", fmt_int(cents / 100))
    } else {
        fmt_usd((cents * 10_000) as i64)
    };
    let yearly = format!("${}", fmt_int((cents * 12).div_ceil(100)));
    (monthly, yearly)
}

fn price_tile(key: &'static str, title: &str, value: String, p: &Pal) -> El {
    col()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .child(text(title).font(st_name()).color(p.text_secondary))
        .child(text(value).font(st_big()).color(p.text).single_line())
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
    if let Some(data) = &s.allowance {
        let title = match data.plan.as_str() {
            "plus" => "ChatGPT Plus".to_string(),
            "free" => "ChatGPT Free".to_string(),
            "pro" | "pro_100" | "pro_200" | "pro_500" => "ChatGPT Pro".to_string(),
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
    let prices = s
        .allowance
        .as_ref()
        .and_then(|data| subscription_prices(&data.plan));
    let (monthly, yearly) = prices.unwrap_or_else(|| ("—".into(), "—".into()));
    let subscription = card("subscription-prices", p.violet, p).child(
        row()
            .w_full()
            .gap(12.0)
            .child(price_tile(
                "subscription-monthly",
                "Monthly subscription · USD",
                monthly,
                p,
            ))
            .child(price_tile(
                "subscription-yearly",
                "Yearly total · USD",
                yearly,
                p,
            )),
    );
    col()
        .key("tab-allowances")
        .w_full()
        .gap(16.0)
        .child(account)
        .child(subscription)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_use_identifiable_plans_only() {
        assert_eq!(
            subscription_prices("plus"),
            Some(("$20".into(), "$240".into()))
        );
        assert_eq!(subscription_prices("pro"), None);
        assert_eq!(subscription_prices("business"), None);
        assert_eq!(price_labels(1999), ("$19.99".into(), "$240".into()));
    }
}
