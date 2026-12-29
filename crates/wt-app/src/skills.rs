use super::*;
use wt_store::report::SkillRow;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Calls,
    Tokens,
    Cost,
}

impl Sort {
    fn value(self, row: &SkillRow) -> u64 {
        match self {
            Self::Calls => row.calls,
            Self::Tokens => row.tokens,
            Self::Cost => row.cost_micros.max(0) as u64,
        }
    }
}

fn number(value: String, width: f32, p: &Pal, active: bool) -> El {
    text(value)
        .font(st_num())
        .color(if active {
            p.primary_hi
        } else {
            p.text_secondary
        })
        .w(width)
        .align(Align::End)
        .single_line()
}

pub(super) fn view(r: &Report, s: &App, p: &Pal) -> El {
    let mut rows = r
        .skills
        .iter()
        .filter(|row| !row.name.is_empty())
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| std::cmp::Reverse(s.skill_sort.value(row)));
    let calls = rows.iter().map(|r| r.calls).sum();
    let unnamed = r
        .skills
        .iter()
        .filter(|r| r.name.is_empty())
        .map(|r| r.calls)
        .sum::<u64>();
    let mut controls = row().items_center().gap(6.0);
    for (sort, title) in [
        (Sort::Calls, "Calls"),
        (Sort::Tokens, "Tokens"),
        (Sort::Cost, "Cost"),
    ] {
        controls = controls.child(filter_chip(
            format!("skill-{title}"),
            title.into(),
            sort == s.skill_sort,
            p.primary,
            move |s, _| s.skill_sort = sort,
            p,
        ));
    }
    let mut table = card("skills-table", p.primary, p).gap(10.0)
        .child(row().w_full().gap(10.0).items_center()
            .child(text("Rank by").font(st_name()).color(p.text_secondary))
            .child(controls))
        .child(empty_note("Tokens and costs cover the whole turn. A turn using several skills counts once for each, so totals can overlap.", p));
    if unnamed > 0 {
        table = table.child(empty_note(
            &format!("{} calls had no recorded skill name.", fmt_int(unnamed)),
            p,
        ));
    }
    if rows.is_empty() {
        table = table.child(empty_note("No named skills in this period.", p));
    } else {
        table = table.child(
            row()
                .w_full()
                .gap(10.0)
                .child(th("SKILL", None, true, false, p))
                .child(th("CALLS", Some(60.0), false, true, p))
                .child(th("TURNS", Some(60.0), false, true, p))
                .child(th("TOKENS", Some(82.0), false, true, p))
                .child(th("PER TURN", Some(82.0), false, true, p))
                .child(th("COST", Some(92.0), false, true, p)),
        );
        let max = s.skill_sort.value(rows[0]).max(1) as f64;
        for (index, skill) in rows.iter().enumerate() {
            let cost = if skill.unpriced_turns == skill.turns {
                "—".into()
            } else {
                fmt_usd(skill.cost_micros)
            };
            let note = format!(
                "{} tokens · Last used {} · {} unpriced turns",
                fmt_int(skill.tokens),
                fmt_when(skill.last_used_ms),
                skill.unpriced_turns
            );
            table = table.child(
                col()
                    .key(format!("skill-row-{index}"))
                    .gap(6.0)
                    .py(4.0)
                    .help(note)
                    .child(
                        row()
                            .w_full()
                            .gap(10.0)
                            .items_center()
                            .child(
                                text(&skill.name)
                                    .font(st_name())
                                    .color(p.text)
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .truncate()
                                    .help_when_truncated(&skill.name),
                            )
                            .child(number(
                                fmt_int(skill.calls),
                                60.0,
                                p,
                                s.skill_sort == Sort::Calls,
                            ))
                            .child(number(fmt_int(skill.turns), 60.0, p, false))
                            .child(number(
                                fmt_tokens(skill.tokens),
                                82.0,
                                p,
                                s.skill_sort == Sort::Tokens,
                            ))
                            .child(number(
                                fmt_tokens(skill.tokens / skill.turns.max(1)),
                                82.0,
                                p,
                                false,
                            ))
                            .child(number(cost, 92.0, p, s.skill_sort == Sort::Cost)),
                    )
                    .child(flex_bar(
                        s.skill_sort.value(skill) as f64 / max,
                        p.primary,
                        p,
                        4.0,
                    )),
            );
        }
    }
    col()
        .key("tab-skills")
        .w_full()
        .gap(16.0)
        .child(tab_hero(
            "Skills",
            &format!(
                "{} named skills · {}",
                rows.len(),
                friendly_range(&r.from_day, &r.to_day)
            ),
            &ic::SKILL,
            p.primary,
            &fmt_int(calls),
            "named calls",
            p,
        ))
        .child(table)
}
