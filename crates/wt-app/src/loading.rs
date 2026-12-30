//! Keep the selected filters visible and reserve the dashboard layout while the worker loads data.
use super::*;
use std::time::Instant;

// Keep the last frame in place until slow queries actually need a placeholder.
const GRACE: Duration = Duration::from_millis(180);

pub(super) fn expire(start: &mut Option<Instant>, tx: &mut Tx) -> bool {
    let Some(time) = start else { return false };
    if let Some(remaining) = GRACE.checked_sub(time.elapsed()) {
        tx.wake_after(remaining);
        false
    } else {
        *start = None;
        true
    }
}

pub(super) fn block(p: &Pal, width: f32, height: f32) -> El {
    el().size(width, height)
        .radius(6.0)
        .fill(p.border_hi.alpha(0.8))
}

fn hero(p: &Pal, tab: Tab) -> El {
    let profile = tab == Tab::Profile;
    let size = if profile { 82.0 } else { 44.0 };
    let title = row()
        .w_full()
        .items_center()
        .gap(16.0)
        .child(block(p, size, size).radius(if profile { 41.0 } else { 12.0 }));
    let left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(9.0)
        .child(block(p, 120.0, 12.0))
        .child(block(p, 168.0, 24.0));
    let right = col()
        .gap(9.0)
        .items_end()
        .child(block(p, 108.0, 12.0))
        .child(block(p, 140.0, if profile { 42.0 } else { 24.0 }));
    let mut panel = card("loading-hero", p.primary, p).child(title.child(left).child(right));
    if profile {
        panel = panel.gap(20.0).child(tiles(p, 4, true));
    }
    panel
}

fn tiles(p: &Pal, count: usize, inset: bool) -> El {
    let mut line = row().gap(12.0).w_full();
    for _ in 0..count {
        let mut tile = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(10.0)
            .radius(12.0)
            .padding(12.0)
            .fill(if inset { p.bg.alpha(0.5) } else { p.card })
            .child(block(p, 80.0, 12.0))
            .child(block(p, 92.0, 22.0));
        if !inset {
            tile = tile.child(block(p, 68.0, 10.0));
        }
        line = line.child(tile);
    }
    line
}

fn chart(p: &Pal, profile: bool) -> El {
    let mut plot = row().gap(4.0).w_full().h(120.0).items_end();
    if profile {
        plot = plot.gap(3.0).pl(30.0);
        for _ in 0..53 {
            let mut week = col().grow(1.0).min_w(0.0).gap(3.0);
            for _ in 0..7 {
                week = week.child(
                    el().w_full()
                        .h(14.0)
                        .radius(3.0)
                        .fill(p.border_hi.alpha(0.8)),
                );
            }
            plot = plot.child(week);
        }
    } else {
        for height in [
            44.0, 82.0, 57.0, 74.0, 108.0, 89.0, 56.0, 95.0, 63.0, 80.0, 112.0, 75.0,
        ] {
            plot = plot.child(
                el().grow(1.0)
                    .min_w(0.0)
                    .h(height)
                    .radius(5.0)
                    .fill(p.border_hi.alpha(0.8)),
            );
        }
    }
    let panel = card("loading-chart", p.primary, p);
    if profile {
        panel
            .child(block(p, 132.0, 16.0))
            .child(block(p, 194.0, 11.0))
            .child(plot)
            .child(block(p, 156.0, 11.0))
    } else {
        panel.child(
            row()
                .w_full()
                .items_center()
                .gap(24.0)
                .child(
                    col()
                        .grow(1.0)
                        .gap(10.0)
                        .child(block(p, 96.0, 12.0))
                        .child(block(p, 144.0, 40.0))
                        .child(block(p, 176.0, 12.0)),
                )
                .child(plot.grow(1.4).min_w(0.0)),
        )
    }
}

fn table(p: &Pal, sessions: bool) -> El {
    let mut table = card("loading-table", p.primary, p).gap(18.0);
    for _ in 0..8 {
        let mut line = row().w_full().gap(12.0).items_center();
        if !sessions {
            line = line.child(block(p, 24.0, 24.0));
        }
        line = line
            .child(block(p, 130.0, 14.0))
            .child(el().grow(1.0).min_w(0.0))
            .child(block(p, 68.0, 12.0))
            .child(block(p, 72.0, 12.0));
        if sessions {
            line = line.child(block(p, 80.0, 12.0));
        }
        table = table.child(line);
    }
    table
}

pub(super) fn view(tab: Tab, p: &Pal, narrow: bool) -> El {
    let mut page = col()
        .key("state-loading")
        .role("status")
        .label("Loading usage")
        .gap(16.0)
        .w_full()
        .looping(LoopSpec::opacity(1.3, 0.0, 0.72, 1.0));
    if tab == Tab::Sessions {
        return page
            .child(block(p, 0.0, 40.0).w_full())
            .child(table(p, true));
    }
    if tab == Tab::Overview {
        page = page.child(chart(p, false));
        page = if narrow {
            page.child(tiles(p, 2, false)).child(tiles(p, 2, false))
        } else {
            page.child(tiles(p, 4, false))
        };
    } else {
        page = page.child(hero(p, tab));
    }
    if tab == Tab::Profile {
        page.child(chart(p, true))
    } else {
        page.child(table(p, false))
    }
}
