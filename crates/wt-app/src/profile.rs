//! Local identity and a private usage view. Only the preview card is captured for export.
mod showcase;

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use rune::{ClipboardContent, ClipboardImage, FileDialogOptions, SubtreeCaptureOptions};
use serde::{Deserialize, Serialize};
use sync_ui::{sync_field, sync_ghost_button as ghost, sync_primary_button as primary};
use wt_store::report::ProfileStats;

const MAX_PHOTO: u64 = 5 * 1024 * 1024;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct Identity {
    nickname: String,
    username: String,
    bio: String,
    avatar: String,
    projects: Vec<showcase::Project>,
    link: String,
}

#[derive(Default)]
struct Draft {
    nickname: TextEdit,
    username: TextEdit,
    bio: TextEdit,
    link: TextEdit,
    avatar: Option<Image>,
    photo: String,
}

impl Draft {
    fn edit(profile: &Profile) -> Self {
        let id = &profile.identity;
        Self {
            nickname: TextEdit::new(&id.nickname),
            username: TextEdit::new(&id.username),
            bio: TextEdit::new(&id.bio),
            link: TextEdit::new(&id.link),
            avatar: profile.avatar.clone(),
            photo: id.avatar.clone(),
        }
    }

    fn identity(&self, projects: Vec<showcase::Project>) -> Result<Identity, String> {
        let nickname = self.nickname.text.trim();
        let username = self.username.text.trim().trim_start_matches('@');
        let bio = self.bio.text.trim();
        let link = self.link.text.trim();
        if nickname.chars().count() > 40
            || username.chars().count() > 32
            || bio.chars().count() > 160
        {
            return Err("Use up to 40 characters for your nickname, 32 for your username and 160 for your bio.".into());
        }
        if username.chars().any(|c| c.is_whitespace() || c == '@') {
            return Err("Use a username without spaces or @ signs.".into());
        }
        if !link.is_empty()
            && (link.len() > 2048
                || !link.starts_with("https://")
                || link.len() <= 8
                || link.chars().any(char::is_whitespace))
        {
            return Err("Enter a full HTTPS link or leave the link blank.".into());
        }
        Ok(Identity {
            nickname: nickname.into(),
            username: username.into(),
            bio: bio.into(),
            link: link.into(),
            avatar: self.photo.clone(),
            projects,
        })
    }
}

fn read_photo(path: &Path, marks: &Marks) -> Result<(Image, String), String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_PHOTO + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PHOTO
        || !(bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || bytes.starts_with(&[0xff, 0xd8, 0xff])
            || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")))
    {
        return Err("Choose a PNG, JPEG or WebP up to 5 MB.".into());
    }
    let photo = STANDARD.encode(&bytes);
    let image = marks
        .avatar(bytes.into())
        .map_err(|_| "Could not read this photo.".to_string())?;
    Ok((image, photo))
}

fn settings_path() -> std::path::PathBuf {
    wt_store::data_dir().join("profile.json")
}

fn save(path: &Path, id: &Identity, fields: &[&str]) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().ok_or("Missing profile directory")?)
        .map_err(|e| e.to_string())?;
    sync::profile::save_fields(path, id, fields).map_err(|e| format!("Could not save profile. {e}"))
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Chart {
    #[default]
    Heatmap,
    Daily,
    Weekly,
    Cumulative,
}

#[derive(Default)]
pub(super) struct Profile {
    pub device: Option<String>,
    pub lifetime: bool,
    pub pending_identity: bool,
    pub loading_since: Option<Instant>,
    pub recent: Vec<(Option<String>, Box<ProfileStats>)>,
    pub stats: Option<Result<Box<ProfileStats>, String>>,
    identity: Identity,
    avatar: Option<Image>,
    draft: Option<Draft>,
    project: Option<showcase::Draft>,
    chart: Chart,
    pub(super) preview: bool,
    hide_records: bool,
    hide_activity: bool,
    hide_bio: bool,
    hide_identity: bool,
    message: String,
}

impl Profile {
    pub fn reset_period(&mut self, lifetime: bool) {
        self.lifetime = lifetime;
        self.recent.clear();
        self.stats = None;
        self.loading_since = None;
        self.preview = false;
        self.chart = Chart::Heatmap;
    }

    pub fn load(marks: &Marks) -> Self {
        Self::read(&settings_path(), marks)
    }

    fn read(path: &Path, marks: &Marks) -> Self {
        let mut profile = Self::default();
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return profile,
            Err(e) => {
                profile.message = e.to_string();
                return profile;
            }
        };
        match serde_json::from_slice::<Identity>(&bytes) {
            Ok(mut id) => {
                for project in &mut id.projects {
                    project.load_image(marks);
                }
                if !id.avatar.is_empty() {
                    profile.avatar = STANDARD
                        .decode(&id.avatar)
                        .ok()
                        .and_then(|bytes| marks.avatar(bytes.into()).ok());
                    if profile.avatar.is_none() {
                        profile.message = "Choose a new profile photo.".into();
                    }
                }
                profile.identity = id;
            }
            Err(e) => profile.message = format!("Could not read profile. {e}"),
        }
        profile
    }

    pub fn refresh_identity(&mut self, marks: &Marks) -> bool {
        if !self.pending_identity || self.draft.is_some() || self.project.is_some() {
            return false;
        }
        self.pending_identity = false;
        let latest = Self::load(marks);
        self.identity = latest.identity;
        self.avatar = latest.avatar;
        self.message = latest.message;
        true
    }

    fn apply(&mut self) -> Result<(), String> {
        let Some(draft) = &self.draft else {
            return Ok(());
        };
        let id = draft.identity(self.identity.projects.clone())?;
        let mut fields = Vec::new();
        if id.nickname != self.identity.nickname {
            fields.push("nickname");
        }
        if id.username != self.identity.username {
            fields.push("username");
        }
        if id.bio != self.identity.bio {
            fields.push("bio");
        }
        if id.link != self.identity.link {
            fields.push("link");
        }
        if id.avatar != self.identity.avatar {
            fields.push("avatar");
        }
        save(&settings_path(), &id, &fields)?;
        self.identity = id;
        self.avatar = draft.avatar.clone();
        self.draft = None;
        Ok(())
    }
}

fn choose_photo(_: &mut App, tx: &mut Tx) {
    let options = FileDialogOptions::new().filter("Images", &["png", "jpg", "jpeg", "webp"]);
    tx.open_file(options, |s: &mut App, result, _| {
        let profile = &mut s.profile;
        match result
            .map_err(|e| e.to_string())
            .and_then(|path| path.map(|path| read_photo(&path, &s.marks)).transpose())
        {
            Ok(Some((image, photo))) => {
                if let Some(draft) = &mut profile.draft {
                    draft.avatar = Some(image);
                    draft.photo = photo;
                } else if let Some(project) = &mut profile.project {
                    project.image = Some(image);
                    project.photo = photo;
                }
                profile.message.clear();
            }
            Ok(None) => (),
            Err(e) => profile.message = e,
        }
    });
}

fn photo(s: &App, image: Option<&Image>, p: &Pal) -> El {
    let size = 82.0;
    let frame = row()
        .size(size, size)
        .radius(size / 2.0)
        .center()
        .fill(p.surface)
        .border(1.0, p.border_hi);
    match image {
        Some(img) => frame.pixels_fit(img.pixels(), SurfaceFit::Fill),
        None => frame.child(logo_el(s, 46.0, p)),
    }
}

fn editor(s: &App, draft: &Draft, p: &Pal) -> El {
    let field = |key: &'static str,
                 label: &str,
                 placeholder: &str,
                 value: &TextEdit,
                 set: fn(&mut App) -> &mut TextEdit| {
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(6.0)
            .child(text(label).font(st_name()).color(p.text_secondary))
            .child(sync_field(key, label, placeholder, value, p, set))
    };
    card("profile-editor", p.primary, p)
        .child(card_header("Edit profile", "Saved on this device", p))
        .child(
            row()
                .items_center()
                .gap(12.0)
                .child(
                    photo(s, draft.avatar.as_ref(), p)
                        .cursor(Cursor::Pointer)
                        .on_press(choose_photo),
                )
                .child(ghost(
                    "profile-photo",
                    "Choose photo",
                    p.text,
                    choose_photo,
                    p,
                ))
                .child(if draft.avatar.is_some() {
                    ghost(
                        "profile-remove",
                        "Remove",
                        p.text_secondary,
                        |s, _| {
                            if let Some(draft) = &mut s.profile.draft {
                                draft.avatar = None;
                                draft.photo.clear();
                            }
                        },
                        p,
                    )
                } else {
                    el()
                }),
        )
        .child(
            row()
                .gap(14.0)
                .child(field(
                    "profile-nickname",
                    "Nickname",
                    "Display name",
                    &draft.nickname,
                    |s| &mut s.profile.draft.as_mut().unwrap().nickname,
                ))
                .child(field(
                    "profile-username",
                    "Username",
                    "@username",
                    &draft.username,
                    |s| &mut s.profile.draft.as_mut().unwrap().username,
                )),
        )
        .child(field(
            "profile-bio",
            "Bio",
            "A short introduction",
            &draft.bio,
            |s| &mut s.profile.draft.as_mut().unwrap().bio,
        ))
        .child(field(
            "profile-link",
            "Showcase link",
            "https://",
            &draft.link,
            |s| &mut s.profile.draft.as_mut().unwrap().link,
        ))
        .child(
            row()
                .gap(10.0)
                .child(primary(
                    "profile-save",
                    "Save changes",
                    |s, _| {
                        s.profile.message = s.profile.apply().err().unwrap_or_default();
                    },
                    p,
                ))
                .child(ghost(
                    "profile-cancel",
                    "Cancel",
                    p.text,
                    |s, _| {
                        s.profile.draft = None;
                        s.profile.message.clear();
                    },
                    p,
                )),
        )
}

fn header(s: &App, stats: &ProfileStats, p: &Pal) -> El {
    let profile = &s.profile;
    let id = &profile.identity;
    let anonymous = profile.preview && profile.hide_identity;
    let name = if anonymous {
        "Token usage"
    } else if id.nickname.is_empty() {
        "Your profile"
    } else {
        &id.nickname
    };
    let mut details = col().grow(1.0).min_w(0.0).gap(4.0).child(
        text(name)
            .font(TextStyle::new(26.0, 700.0).tracking(-0.7))
            .color(p.text)
            .wrap(),
    );
    if !anonymous {
        details = details.key("profile-identity");
    }
    if !anonymous && !id.username.is_empty() {
        details = details.child(
            text(format!("@{}", id.username))
                .font(st_name())
                .color(p.primary_hi)
                .wrap(),
        );
    }
    if !anonymous && !id.bio.is_empty() && !(profile.preview && profile.hide_bio) {
        details = details.child(text(&id.bio).font(st_name()).color(p.text_secondary).wrap());
    }
    row()
        .w_full()
        .items_center()
        .gap(16.0)
        .child(if anonymous {
            el()
        } else {
            photo(s, profile.avatar.as_ref(), p).key("profile-avatar")
        })
        .child(details)
        .child(
            col()
                .items_end()
                .gap(3.0)
                .child(section_label(
                    if profile.lifetime {
                        "LIFETIME TOKENS"
                    } else {
                        "TOTAL TOKENS"
                    },
                    p,
                ))
                .child(
                    text(fmt_tokens(stats.totals.tokens))
                        .font(st_hero())
                        .text_gradient(Gradient::linear(
                            PI,
                            [(0.0, p.text), (0.65, p.text), (1.0, p.primary_hi)],
                        ))
                        .single_line(),
                )
                .child(
                    text(fmt_int(stats.totals.tokens))
                        .font(st_mono(12.0, 500.0))
                        .color(p.text_secondary)
                        .single_line(),
                ),
        )
}

fn records(stats: &ProfileStats, p: &Pal) -> El {
    let minutes = stats.span_ms / 60000;
    let span = if stats.span_ms == 0 {
        "—".to_string()
    } else if minutes == 0 {
        "< 1m".to_string()
    } else if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    };
    let mut strip = row().w_full().gap(8.0);
    for (label, value, note) in [
        (
            "Peak day",
            fmt_tokens(stats.peak),
            format!("{} tokens in one local day", fmt_int(stats.peak)),
        ),
        (
            "Longest streak",
            day_count(stats.longest),
            "Most consecutive days with recorded calls".into(),
        ),
        (
            "Current streak",
            day_count(stats.current),
            "Consecutive days ending on the last day of the period or the day before".into(),
        ),
        (
            "Session span",
            span,
            "Longest time from first to last call in one session".into(),
        ),
    ] {
        strip = strip.child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .padding(12.0)
                .radius(12.0)
                .fill(p.bg.alpha(0.55))
                .help(note)
                .child(
                    text(label)
                        .font(st_caption())
                        .color(p.text_secondary)
                        .single_line(),
                )
                .child(
                    text(value)
                        .font(TextStyle::new(21.0, 650.0).tracking(-0.5))
                        .color(p.text)
                        .single_line(),
                ),
        );
    }
    strip
}

fn chart_days(stats: &ProfileStats, chart: Chart) -> &[DayPoint] {
    if chart == Chart::Heatmap && !stats.history.is_empty() {
        &stats.history
    } else {
        &stats.daily
    }
}

fn chart_view(stats: &ProfileStats, chart: Chart, p: &Pal) -> El {
    let days = chart_days(stats, chart);
    if chart != Chart::Heatmap && !stats.hourly.is_empty() {
        let hours: Vec<_> = stats.hourly.chunks(1).collect();
        return bars(&hours, chart == Chart::Cumulative, p);
    }
    if chart == Chart::Daily || (days.len() <= 7 && chart == Chart::Cumulative) {
        let points: Vec<_> = days.chunks(1).collect();
        return bars(&points, chart == Chart::Cumulative, p);
    }
    let offset = days
        .first()
        .and_then(|d| d.day.parse::<NaiveDate>().ok())
        .map_or(0, |d| d.weekday().num_days_from_monday() as usize);
    let mut months = row()
        .w_full()
        .gap(3.0)
        .pl(if chart == Chart::Heatmap { 34.0 } else { 0.0 });
    let mut weeks = Vec::new();
    let mut start = 0;
    while start < days.len() {
        let end = (start + 7 - (start + offset) % 7).min(days.len());
        let week = &days[start..end];
        let month = week
            .iter()
            .filter_map(|d| d.day.parse::<NaiveDate>().ok())
            .find(|d| d.day() == 1)
            .map(|d| d.format("%b").to_string());
        months = months.child(
            row().grow(1.0).min_w(0.0).child(
                text(month.unwrap_or_default())
                    .font(st_caption())
                    .color(p.text_muted)
                    .single_line(),
            ),
        );
        weeks.push(week);
        start = end;
    }
    let plot = if chart == Chart::Heatmap {
        heatmap(&weeks, offset, p)
    } else {
        bars(&weeks, chart == Chart::Cumulative, p)
    };
    col().gap(6.0).child(months).child(plot)
}

fn heatmap(weeks: &[&[DayPoint]], offset: usize, p: &Pal) -> El {
    let peak = weeks
        .iter()
        .flat_map(|week| week.iter())
        .map(|d| d.tokens)
        .max()
        .unwrap_or(0)
        .max(1);
    let mut grid = row().w_full().gap(3.0);
    let mut labels = col().gap(3.0);
    for name in ["Mon", "", "Wed", "", "Fri", "", "Sun"] {
        labels = labels.child(
            text(name)
                .h(14.0)
                .font(TextStyle::new(10.0, 500.0))
                .color(p.text_muted)
                .single_line(),
        );
    }
    grid = grid.child(labels.mr(5.0));
    for (index, week) in weeks.iter().enumerate() {
        let mut column = col().grow(1.0).min_w(0.0).gap(3.0);
        for weekday in 0usize..7 {
            let skip = if index == 0 { offset } else { 0 };
            let mut tile = el().w_full().h(14.0).radius(3.0);
            if let Some(d) = weekday.checked_sub(skip).and_then(|i| week.get(i)) {
                let intensity = (d.tokens as f32 / peak as f32).sqrt();
                let fill = if d.tokens == 0 {
                    p.track
                } else {
                    p.primary_hi.alpha(0.24 + intensity * 0.76)
                };
                tile = tile
                    .key(format!("profile-day-{}", d.day))
                    .fill(fill)
                    .hover_border(p.text)
                    .help(format!(
                        "{}  ·  {} tokens  ·  {} calls",
                        d.day,
                        fmt_int(d.tokens),
                        fmt_int(d.calls)
                    ))
                    .help_above()
                    .help_delay(0.1);
            }
            column = column.child(tile);
        }
        grid = grid.child(column);
    }
    grid
}

fn bars(weeks: &[&[DayPoint]], cumulative: bool, p: &Pal) -> El {
    let mut total = 0;
    let points = weeks
        .iter()
        .map(|week| (week, week.iter().map(|d| d.tokens).sum::<u64>()))
        .collect::<Vec<_>>();
    let peak = if cumulative {
        points.iter().map(|(_, value)| value).sum()
    } else {
        points
            .iter()
            .map(|(_, value)| *value)
            .max()
            .unwrap_or_default()
    };
    let mut bars = row().w_full().h(116.0).gap(3.0).items_end();
    for (week, value) in points {
        total += value;
        let tokens = if cumulative { total } else { value };
        let h = 3.0 + 113.0 * tokens as f32 / peak.max(1) as f32;
        let label = if cumulative {
            format!("Through {}", week[week.len() - 1].day)
        } else if week.len() == 1 {
            week[0].day.clone()
        } else {
            format!("{} – {}", week[0].day, week[week.len() - 1].day)
        };
        bars = bars.child(
            el().grow(1.0)
                .min_w(0.0)
                .h(h)
                .radius(3.0)
                .fill(if tokens == 0 { p.track } else { p.primary_hi })
                .hover_border(p.text)
                .help(format!("{label}  ·  {} tokens", fmt_int(tokens)))
                .help_above(),
        );
    }
    bars
}

fn chart_controls(stats: &ProfileStats, chart: Chart, p: &Pal) -> El {
    let mut controls = row().items_center().gap(4.0);
    for (name, mode) in [
        ("Heatmap", Chart::Heatmap),
        (
            if stats.hourly.is_empty() {
                "Daily"
            } else {
                "Hourly"
            },
            Chart::Daily,
        ),
        ("Weekly", Chart::Weekly),
        ("Cumulative", Chart::Cumulative),
    ] {
        if (mode == Chart::Weekly && stats.daily.len() <= 7)
            || (mode == Chart::Daily && stats.daily.len() > 62)
        {
            continue;
        }
        controls = controls.child(filter_chip(
            format!("profile-{name}"),
            name.into(),
            chart == mode,
            p.primary,
            move |s, _| s.profile.chart = mode,
            p,
        ));
    }
    controls
}

fn chart_range(days: &[DayPoint]) -> String {
    days.first()
        .zip(days.last())
        .map(|(a, b)| friendly_range(&a.day, &b.day))
        .unwrap_or_default()
}

fn activity_summary(days: &[DayPoint]) -> String {
    let total = days.iter().map(|d| d.tokens).sum::<u64>();
    let active = days.iter().filter(|d| d.calls > 0).count();
    format!(
        "{} tokens  ·  {active} active {}",
        fmt_int(total),
        if active == 1 { "day" } else { "days" }
    )
}

fn activity(stats: &ProfileStats, chart: Chart, p: &Pal) -> El {
    let days = chart_days(stats, chart);

    let range = chart_range(days);
    card("profile-activity", p.primary, p)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .flex_wrap()
                .child(
                    card_header(
                        if chart == Chart::Heatmap {
                            "Activity heatmap"
                        } else {
                            "Token activity"
                        },
                        &range,
                        p,
                    )
                    .grow(1.0),
                )
                .child(chart_controls(stats, chart, p)),
        )
        .child(chart_view(stats, chart, p))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .child(
                    text(activity_summary(days))
                        .font(st_caption())
                        .color(p.text_secondary),
                )
                .child(el().grow(1.0))
                .child(
                    text(day_count(days.len() as u32))
                        .font(st_caption())
                        .color(p.text_muted),
                ),
        )
}

fn export(tx: &mut Tx, copy: bool) {
    let options = SubtreeCaptureOptions::new().scale(2.0);
    tx.capture_subtree_with("profile-share", options, move |s: &mut App, result, tx| {
        let png = match result.and_then(|pixels| pixels.to_png().map_err(|e| e.to_string())) {
            Ok(png) => png,
            Err(e) => {
                s.profile.message = e;
                return;
            }
        };
        if copy {
            let Some(image) = ClipboardImage::from_png(png) else {
                s.profile.message = "Could not prepare the image for copying.".into();
                return;
            };
            tx.copy_rich_then(
                ClipboardContent::default().with_image(image),
                |s: &mut App, result, _| {
                    s.profile.message = match result {
                        Ok(()) => "Profile image copied.".into(),
                        Err(e) => e.to_string(),
                    };
                },
            );
            return;
        }
        let mut options = FileDialogOptions::new().filter("PNG image", &["png"]);
        options.file_name = Some("Widetok profile.png".into());
        tx.save_file(options, move |s: &mut App, result, _| {
            s.profile.message = match result {
                Ok(Some(path)) => match std::fs::write(path, png) {
                    Ok(()) => "Profile image saved.".into(),
                    Err(e) => e.to_string(),
                },
                Ok(None) => String::new(),
                Err(e) => e.to_string(),
            };
        });
    });
}

fn preview(s: &App, stats: &ProfileStats, p: &Pal) -> El {
    let profile = &s.profile;
    let mut options = row().gap(6.0).items_center().flex_wrap().child(filter_chip(
        "share-identity".into(),
        "Identity".into(),
        !profile.hide_identity,
        p.primary,
        |s, _| s.profile.hide_identity = !s.profile.hide_identity,
        p,
    ));
    if !profile.hide_identity && !profile.identity.bio.is_empty() {
        options = options.child(filter_chip(
            "share-bio".into(),
            "Bio".into(),
            !profile.hide_bio,
            p.primary,
            |s, _| s.profile.hide_bio = !s.profile.hide_bio,
            p,
        ));
    }
    options = options
        .child(filter_chip(
            "share-records".into(),
            "Records".into(),
            !profile.hide_records,
            p.primary,
            |s, _| s.profile.hide_records = !s.profile.hide_records,
            p,
        ))
        .child(filter_chip(
            "share-activity".into(),
            "Activity".into(),
            !profile.hide_activity,
            p.primary,
            |s, _| s.profile.hide_activity = !s.profile.hide_activity,
            p,
        ));
    let period = if profile.lifetime {
        "Lifetime".into()
    } else {
        chart_range(&stats.daily)
    };
    let mut image = col()
        .key("profile-share")
        .w_full()
        .max_w(920.0)
        .padding(22.0)
        .gap(14.0)
        .fill(p.bg)
        .linear_gradient(PI, [(0.0, p.card), (1.0, p.bg)])
        .radial_gradient(
            [0.0, 0.0],
            540.0,
            [
                (0.0, p.primary.alpha(0.24)),
                (0.6, p.primary.alpha(0.06)),
                (1.0, p.primary.alpha(0.0)),
            ],
        )
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(logo_el(s, 22.0, p))
                        .child(
                            text("Widetok")
                                .font(TextStyle::new(14.0, 650.0))
                                .color(p.text),
                        ),
                )
                .child(text(period).font(st_name()).color(p.text_secondary)),
        )
        .child(header(s, stats, p));
    if !profile.hide_records {
        image = image.child(records(stats, p));
    }
    if !profile.hide_activity {
        let days = chart_days(stats, profile.chart);
        let is_heatmap = profile.chart == Chart::Heatmap;
        image = image
            .child(hairline(p))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(12.0)
                    .child(section_label(
                        if is_heatmap {
                            "ACTIVITY HEATMAP"
                        } else {
                            "TOKEN ACTIVITY"
                        },
                        p,
                    ))
                    .child(el().grow(1.0))
                    .child(if is_heatmap {
                        text(activity_summary(days))
                            .font(st_caption())
                            .color(p.text_secondary)
                    } else {
                        el()
                    })
                    .child(if is_heatmap || profile.lifetime {
                        text(chart_range(days))
                            .font(st_caption())
                            .color(p.text_secondary)
                    } else {
                        el()
                    }),
            )
            .child(chart_view(stats, profile.chart, p));
    }
    col()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .flex_wrap()
                .child(ghost(
                    "profile-back",
                    "Back",
                    p.text,
                    |s, _| {
                        s.profile.preview = false;
                        s.profile.message.clear();
                    },
                    p,
                ))
                .child(options)
                .child(el().grow(1.0))
                .child(ghost(
                    "profile-copy",
                    "Copy image",
                    p.text,
                    |_, tx| export(tx, true),
                    p,
                ))
                .child(primary(
                    "profile-export",
                    "Save PNG",
                    |_, tx| export(tx, false),
                    p,
                )),
        )
        .child(if profile.hide_activity {
            el()
        } else {
            chart_controls(stats, profile.chart, p)
        })
        .child(image)
}

fn insights(
    title: &'static str,
    tint: Color,
    rows: impl Iterator<Item = (El, String, String, f64)>,
    p: &Pal,
) -> El {
    let mut body = card(title, tint, p)
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .child(text(title).font(st_card_title()).color(p.text));
    let mut rows = rows.take(5).peekable();
    if rows.peek().is_none() {
        return body.child(empty_note("No recorded activity", p));
    }
    for (mark, label, value, share) in rows {
        body = body.child(
            row().w_full().items_center().gap(11.0).child(mark).child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(6.0)
                    .child(
                        row()
                            .w_full()
                            .items_center()
                            .gap(8.0)
                            .child(
                                text(&label)
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .font(st_name())
                                    .color(p.text)
                                    .truncate()
                                    .help_when_truncated(label),
                            )
                            .child(
                                text(value)
                                    .font(st_num())
                                    .color(p.text_secondary)
                                    .single_line(),
                            ),
                    )
                    .child(flex_bar(share, tint, p, 4.0)),
            ),
        );
    }
    body
}

fn call_insights(
    title: &'static str,
    rows: &[(String, u64)],
    icon: &'static Icon,
    tint: Color,
    p: &Pal,
) -> El {
    let peak = rows.iter().map(|(_, n)| *n).max().unwrap_or(0).max(1);
    insights(
        title,
        tint,
        rows.iter().map(|(name, calls)| {
            (
                icon_tile(icon, tint, 30.0),
                name.clone(),
                fmt_int(*calls),
                *calls as f64 / peak as f64,
            )
        }),
        p,
    )
}

fn select_device(s: &mut App, device: Option<String>) {
    let end = s
        .profile_period()
        .map(|period| period.dates(Local::now().date_naive()).1.to_string())
        .unwrap_or_else(today_key);
    let profile = &mut s.profile;
    if profile.device == device {
        return;
    }
    let previous = std::mem::replace(&mut profile.device, device);
    let fresh = |stats: &ProfileStats| stats.daily.last().is_some_and(|day| day.day == end);
    if profile.loading_since.is_none()
        && let Some(Ok(stats)) = &profile.stats
        && fresh(stats)
    {
        if profile.recent.len() >= 4 {
            profile.recent.remove(0);
        }
        profile.recent.push((previous, stats.clone()));
    }
    if let Some(i) = profile
        .recent
        .iter()
        .position(|(d, stats)| d == &profile.device && fresh(stats))
    {
        profile.stats = Some(Ok(profile.recent.remove(i).1));
        profile.loading_since = None;
    } else {
        profile.loading_since = profile.stats.is_some().then(Instant::now);
    }
    s.load_profile();
}

fn toolbar(s: &App, p: &Pal) -> El {
    let profile = &s.profile;
    let mut devices = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .items_center()
        .flex_wrap()
        .child(filter_chip(
            "profile-all".into(),
            "All devices".into(),
            profile.device.is_none(),
            p.primary,
            |s, _| select_device(s, None),
            p,
        ));
    if let Some(report) = &s.report {
        for d in &report.facets.devices {
            let id = d.device_id.clone();
            devices = devices.child(filter_chip(
                format!("profile-device-{id}"),
                d.name.clone(),
                profile.device.as_ref() == Some(&id),
                p.primary,
                move |s, _| select_device(s, Some(id.clone())),
                p,
            ));
        }
    }
    row()
        .key("profile-toolbar")
        .w_full()
        .items_center()
        .gap(10.0)
        .child(devices)
        .child(filter_chip(
            "profile-lifetime".into(),
            "Lifetime".into(),
            profile.lifetime,
            p.primary,
            |s, _| {
                s.profile.reset_period(!s.profile.lifetime);
                s.load_profile();
            },
            p,
        ))
        .child(ghost(
            "profile-edit",
            "Edit profile",
            p.text,
            |s, _| {
                s.profile.draft = Some(Draft::edit(&s.profile));
                s.profile.message.clear();
            },
            p,
        ))
        .child(if matches!(profile.stats, Some(Ok(_))) {
            primary(
                "profile-preview",
                "Preview & share",
                |s, _| {
                    s.profile.preview = true;
                    s.profile.message.clear();
                },
                p,
            )
            .disabled(profile.loading_since.is_some())
        } else {
            loading::block(p, 130.0, 40.0).key("profile-preview-pending")
        })
}

fn dashboard(s: &App, stats: &ProfileStats, p: &Pal) -> El {
    let profile = &s.profile;
    let token_row = |entry: Entry| {
        let mark = mark_tile(s.marks.get(entry.mark_id), &entry.name, entry.tint, 30.0, p);
        (mark, entry.name, fmt_tokens(entry.tokens), entry.share)
    };
    let agents = insights(
        "Top harnesses",
        p.violet,
        stats.agents.iter().map(|r| token_row(agent_entry(r, p))),
        p,
    );
    let models = insights(
        "Top models",
        p.primary,
        stats.models.iter().map(|r| token_row(model_entry(r, p))),
        p,
    );
    let tools = call_insights("Top tools", &stats.tools, &ic::TOOLS, p.warning, p);
    let skills = call_insights("Top skills", &stats.skills, &ic::SKILL, p.cyan, p);
    let skills = skills.child(filter_chip(
        "profile-skills".into(),
        "View skills".into(),
        false,
        p.primary,
        |s, _| s.select_tab(Tab::Skills),
        p,
    ));
    let skills = if stats.unnamed_skills > 0 {
        skills.child(
            text(format!("{} unnamed calls", fmt_int(stats.unnamed_skills)))
                .font(st_caption())
                .color(p.text_muted)
                .help("The source did not include a skill name for these calls."),
        )
    } else {
        skills
    };
    let lists = col()
        .gap(14.0)
        .child(row().gap(14.0).items_stretch().child(agents).child(models))
        .child(row().gap(14.0).items_stretch().child(tools).child(skills));
    col()
        .w_full()
        .gap(16.0)
        .child(toolbar(s, p))
        .child(
            card("profile-overview", p.primary, p)
                .gap(20.0)
                .child(header(s, stats, p))
                .child(records(stats, p)),
        )
        .child(activity(stats, profile.chart, p))
        .child(showcase::view(profile, stats, p).disabled(profile.loading_since.is_some()))
        .child(lists)
}

pub(super) fn view(s: &App, p: &Pal, narrow: bool) -> El {
    let profile = &s.profile;
    let body = match (&profile.draft, &profile.stats) {
        (Some(draft), _) => editor(s, draft, p),
        _ if profile.project.is_some() => {
            showcase::editor(profile.project.as_ref().unwrap(), s.sync.is_some(), p)
        }
        (_, Some(Ok(stats))) if profile.preview => preview(s, stats, p),
        (_, Some(Ok(stats))) => dashboard(s, stats, p),
        (_, Some(Err(e))) => col().gap(16.0).child(toolbar(s, p)).child(empty_note(e, p)),
        _ => col()
            .gap(16.0)
            .child(toolbar(s, p))
            .child(loading::view(Tab::Profile, p, narrow)),
    };
    let mut page = col().key("tab-profile").w_full().gap(12.0);
    if !profile.message.is_empty() {
        page = page.child(
            text(&profile.message)
                .key("profile-status")
                .font(st_name())
                .color(p.text_secondary)
                .wrap(),
        );
    }
    page.child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_round_trip_and_photo_removal() {
        let path = std::env::temp_dir().join(format!("wt-profile-test-{}", std::process::id()));
        let marks = Marks::load(noop_waker());
        let photo = app_icon_png().unwrap();
        let draft = Draft {
            nickname: TextEdit::new(" Sample "),
            username: TextEdit::new("@sample"),
            bio: TextEdit::new("Example"),
            link: TextEdit::new("https://example.com"),
            photo: STANDARD.encode(photo),
            ..Default::default()
        };
        let identity = draft
            .identity(vec![showcase::Project::named("Project")])
            .unwrap();
        save(
            &path,
            &identity,
            &["nickname", "username", "bio", "link", "avatar", "projects"],
        )
        .unwrap();
        let profile = Profile::read(&path, &marks);
        assert_eq!(profile.identity.nickname, "Sample");
        assert_eq!(profile.identity.username, "sample");
        assert!(profile.avatar.is_some());
        let mut edit = Draft::edit(&profile);
        edit.photo.clear();
        edit.username = TextEdit::new("another");
        let identity = edit.identity(profile.identity.projects).unwrap();
        save(
            &path,
            &identity,
            &["nickname", "username", "bio", "link", "avatar", "projects"],
        )
        .unwrap();
        let updated = Profile::read(&path, &marks);
        assert_eq!(updated.identity.username, "another");
        assert!(updated.avatar.is_none());
        assert_eq!(updated.identity.projects[0].name, "Project");
        std::fs::remove_file(path).unwrap();
    }
}
