use super::*;

pub(super) fn view(r: &Report, s: &App, p: &Pal) -> El {
    let results = s.session_results.as_ref();
    let rows = results.map(|p| p.rows.as_slice()).unwrap_or(&r.sessions);
    let count = results.map(|p| p.total).unwrap_or(r.session_count);
    let pages = count.div_ceil(SESSION_PAGE_SIZE).max(1);
    let search = sync_ui::sync_field(
        "session-search",
        "Search sessions",
        "Search by project, model, harness, device or session ID",
        &s.session_search,
        p,
        |s| &mut s.session_search,
    )
    .on_input_change(|s: &mut App, _| s.load_sessions(0));
    let mut controls = row().w_full().gap(10.0).items_center().child(search);
    if s.session_page > 0 {
        controls = controls.child(sync_ui::sync_ghost_button(
            "sessions-prev",
            "Previous",
            p.text,
            |s, _| s.load_sessions(s.session_page - 1),
            p,
        ));
    }
    if pages > 1 {
        controls = controls.child(
            text(format!("{} / {pages}", s.session_page + 1))
                .color(p.text_secondary)
                .font(st_caption())
                .single_line(),
        );
    }
    if s.session_page + 1 < pages {
        controls = controls.child(sync_ui::sync_ghost_button(
            "sessions-next",
            "Next",
            p.text,
            |s, _| s.load_sessions(s.session_page + 1),
            p,
        ));
    }
    let mut table = card("sessions-table", p.primary, p).gap(0.0).child(
        row()
            .w_full()
            .h(30.0)
            .gap(10.0)
            .items_center()
            .px(6.0)
            .child(th("HARNESS", Some(120.0), false, false, p))
            .child(th("PROJECT", None, true, false, p))
            .child(th("MODEL", Some(145.0), false, false, p))
            .child(th("WHEN", Some(118.0), false, false, p))
            .child(th("TOKENS", Some(78.0), false, true, p))
            .child(th("COST", Some(82.0), false, true, p))
            .child(th("CALLS", Some(52.0), false, true, p)),
    );
    if rows.is_empty() {
        table = table
            .child(el().h(8.0))
            .child(empty_note("No matching sessions.", p));
    }
    for (i, ses) in rows.iter().enumerate() {
        let key = format!("{}:{}:{}", ses.agent, ses.device, ses.session_id);
        let expanded = s.session_detail.as_ref() == Some(&key);
        let tint = agent_tint(&ses.agent, p);
        let name = agent_name(&ses.agent);
        let mut chip = row()
            .h(26.0)
            .pl(5.0)
            .pr(8.0)
            .gap(6.0)
            .items_center()
            .radius(8.0)
            .fill(tint.alpha(0.10))
            .border(1.0, tint.alpha(0.22));
        chip = match s.marks.agent(&ses.agent) {
            Some(im) => chip.child(img_el(im, 16.0)),
            None => chip.child(el().size(6.0, 6.0).radius(3.0).fill(tint)),
        };
        chip = chip.child(
            text(name)
                .font(TextStyle::new(11.5, 600.0))
                .color(tint)
                .single_line(),
        );
        let model = if ses.model.is_empty() {
            "unknown".to_string()
        } else {
            ses.model.clone()
        };
        let model_mark = s.marks.get(marks::model_mark(&ses.model));
        let mut model_chip = row()
            .h(24.0)
            .px(7.0)
            .gap(5.0)
            .items_center()
            .radius(7.0)
            .fill(p.bg.alpha(0.6))
            .border(1.0, p.border_soft);
        if let Some(im) = model_mark {
            model_chip = model_chip.child(img_el(im, 13.0));
        }
        table = table.child(
            row()
                .key(format!("session-{i}"))
                .role("button")
                .label("Toggle session costs")
                .cursor(Cursor::Pointer)
                .hover_fill(p.raised)
                .on_press(move |s: &mut App, _: &mut Tx| {
                    s.session_detail = if s.session_detail.as_ref() == Some(&key) {
                        None
                    } else {
                        Some(key.clone())
                    };
                })
                .w_full()
                .h(48.0)
                .gap(10.0)
                .items_center()
                .px(6.0)
                .radius(8.0)
                .child(row().w(120.0).child(chip))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(if ses.project.is_empty() {
                                "No project".to_string()
                            } else {
                                ses.project.clone()
                            })
                            .font(st_name())
                            .color(p.text)
                            .truncate(),
                        )
                        .child(
                            text(ses.device.clone())
                                .font(TextStyle::new(10.5, 400.0))
                                .color(p.text_muted)
                                .truncate(),
                        ),
                )
                .child(
                    row().w(145.0).child(
                        model_chip.child(
                            text(model)
                                .font(st_mono(10.5, 500.0))
                                .color(p.text_secondary)
                                .truncate(),
                        ),
                    ),
                )
                .child(
                    text(fmt_when(ses.ts_ms))
                        .font(st_caption())
                        .color(p.text_secondary)
                        .w(118.0)
                        .single_line(),
                )
                .child(
                    text(fmt_tokens(ses.tokens))
                        .font(st_num())
                        .color(p.text_secondary)
                        .w(78.0)
                        .align(Align::End)
                        .single_line(),
                )
                .child(
                    text(fmt_usd(ses.cost_micros))
                        .font(st_num())
                        .color(if ses.cost_micros > 0 {
                            p.text
                        } else {
                            p.text_muted
                        })
                        .w(82.0)
                        .align(Align::End)
                        .single_line(),
                )
                .child(
                    text(fmt_int(ses.calls))
                        .font(st_num())
                        .color(p.text_muted)
                        .w(52.0)
                        .align(Align::End)
                        .single_line(),
                ),
        );
        if expanded && let Some(costs) = results.and_then(|page| page.costs.get(i)) {
            let mut detail = col()
                .key(format!("session-costs-{i}"))
                .padding(12.0)
                .gap(8.0)
                .radius(10.0)
                .fill(p.bg.alpha(0.6))
                .child(
                    text(format!("Session {}", ses.session_id))
                        .font(st_mono(11.0, 500.0))
                        .color(p.text_muted)
                        .wrap()
                        .selectable(true),
                );
            for cost in costs {
                let note = if cost.unpriced > 0 {
                    format!(" · {} unpriced", cost.unpriced)
                } else {
                    String::new()
                };
                detail = detail.child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .items_center()
                        .child(
                            text(cost.model.clone())
                                .font(st_name())
                                .color(p.text)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} calls · {} tokens{note}",
                                cost.calls,
                                fmt_tokens(cost.tokens)
                            ))
                            .font(st_caption())
                            .color(p.text_secondary)
                            .single_line(),
                        )
                        .child(
                            text(fmt_usd(cost.cost_micros))
                                .font(st_num())
                                .color(p.text)
                                .single_line(),
                        ),
                );
            }
            table = table.child(detail);
        }
    }
    col()
        .key("tab-sessions")
        .w_full()
        .gap(16.0)
        .child(tab_hero(
            "Sessions",
            "Select a session to see cost by model",
            &ic::SESSIONS,
            p.primary,
            &fmt_int(count as u64),
            "matching sessions",
            p,
        ))
        .child(controls)
        .child(table)
}
