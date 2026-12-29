//! Local identity and a private usage view. Only the preview card is captured for export.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use rune::FileDialogOptions;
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
    projects: Vec<String>,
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

    fn identity(&self, projects: Vec<String>) -> Result<Identity, String> {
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
            && (!link.starts_with("https://")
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
        || !(bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff]))
    {
        return Err("Choose a PNG or JPEG up to 5 MB.".into());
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

fn save(path: &Path, id: &Identity) -> Result<(), String> {
    let bytes = serde_json::to_vec(id).map_err(|e| e.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::create_dir_all(path.parent().ok_or("Missing profile directory")?)
        .and_then(|_| std::fs::write(&temp, bytes))
        .and_then(|_| std::fs::rename(temp, path))
        .map_err(|e| format!("Could not save profile. {e}"))
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Chart {
    #[default]
    Daily,
    Weekly,
    Cumulative,
}

#[derive(Default)]
pub(super) struct Profile {
    pub device: Option<String>,
    pub stats: Option<Result<Box<ProfileStats>, String>>,
    identity: Identity,
    avatar: Option<Image>,
    draft: Option<Draft>,
    chart: Chart,
    preview: bool,
    hide_records: bool,
    hide_activity: bool,
    hide_bio: bool,
    message: String,
}

impl Profile {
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
            Ok(id) => {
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

    fn apply(&mut self) -> Result<(), String> {
        let Some(draft) = &self.draft else {
            return Ok(());
        };
        let id = draft.identity(self.identity.projects.clone())?;
        save(&settings_path(), &id)?;
        self.identity = id;
        self.avatar = draft.avatar.clone();
        self.draft = None;
        Ok(())
    }

    fn pin(&mut self, name: &str) -> Result<(), String> {
        let mut id = self.identity.clone();
        if id.projects.iter().any(|v| v == name) {
            id.projects.retain(|v| v != name);
        } else if id.projects.len() < 3 {
            id.projects.push(name.to_string());
        } else {
            return Err("Unpin a project to make room for another.".into());
        }
        save(&settings_path(), &id)?;
        self.identity = id;
        Ok(())
    }
}

fn choose_photo(_: &mut App, tx: &mut Tx) {
    let options = FileDialogOptions::new().filter("Profile photo", &["png", "jpg", "jpeg"]);
    tx.open_file(options, |s: &mut App, result, _| {
        let profile = &mut s.profile;
        let Some(draft) = &mut profile.draft else {
            return;
        };
        match result
            .map_err(|e| e.to_string())
            .and_then(|path| path.map(|path| read_photo(&path, &s.marks)).transpose())
        {
            Ok(Some((image, photo))) => {
                draft.avatar = Some(image);
                draft.photo = photo;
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
                .child(photo(s, draft.avatar.as_ref(), p))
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
    let name = if id.nickname.is_empty() {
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
    if !id.username.is_empty() {
        details = details.child(
            text(format!("@{}", id.username))
                .font(st_name())
                .color(p.primary_hi)
                .wrap(),
        );
    }
    if !id.bio.is_empty() && !(profile.preview && profile.hide_bio) {
        details = details.child(text(&id.bio).font(st_name()).color(p.text_secondary).wrap());
    }
    row()
        .w_full()
        .items_center()
        .gap(16.0)
        .child(photo(s, profile.avatar.as_ref(), p))
        .child(details)
        .child(
            col()
                .items_end()
                .gap(3.0)
                .child(section_label("LIFETIME TOKENS", p))
                .child(
                    text(fmt_tokens(stats.totals.tokens))
                        .font(st_hero())
                        .color(p.text)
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
            format!("{} days", stats.longest),
            "Most consecutive days with recorded calls".into(),
        ),
        (
            "Current streak",
            format!("{} days", stats.current),
            "Consecutive days ending today or yesterday".into(),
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

fn chart_view(days: &[DayPoint], chart: Chart, p: &Pal) -> El {
    let offset = days
        .first()
        .and_then(|d| d.day.parse::<NaiveDate>().ok())
        .map_or(0, |d| d.weekday().num_days_from_monday() as usize);
    let mut months = row()
        .w_full()
        .gap(3.0)
        .pl(if chart == Chart::Daily { 34.0 } else { 0.0 });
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
    let plot = if chart == Chart::Daily {
        heatmap(&weeks, offset, p)
    } else {
        weekly(&weeks, chart == Chart::Cumulative, p)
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

fn weekly(weeks: &[&[DayPoint]], cumulative: bool, p: &Pal) -> El {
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

fn activity(stats: &ProfileStats, chart: Chart, p: &Pal) -> El {
    let days = &stats.daily;
    let total = days.iter().map(|d| d.tokens).sum::<u64>();
    let active = days.iter().filter(|d| d.calls > 0).count();
    let mut controls = row().items_center().gap(4.0);
    for (name, mode) in [
        ("Daily", Chart::Daily),
        ("Weekly", Chart::Weekly),
        ("Cumulative", Chart::Cumulative),
    ] {
        controls = controls.child(filter_chip(
            format!("profile-{name}"),
            name.into(),
            chart == mode,
            p.primary,
            move |s, _| s.profile.chart = mode,
            p,
        ));
    }
    let range = days
        .first()
        .zip(days.last())
        .map(|(a, b)| friendly_range(&a.day, &b.day))
        .unwrap_or_default();
    card("profile-activity", p.primary, p)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .flex_wrap()
                .child(card_header("Token activity", &range, p).grow(1.0))
                .child(controls),
        )
        .child(chart_view(days, chart, p))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(10.0)
                .child(
                    text(format!(
                        "{} tokens  ·  {active} active days",
                        fmt_int(total)
                    ))
                    .font(st_caption())
                    .color(p.text_secondary),
                )
                .child(el().grow(1.0))
                .child(text("Last 365 days").font(st_caption()).color(p.text_muted)),
        )
}

fn export(_: &mut App, tx: &mut Tx) {
    tx.capture_subtree("profile-share", |s: &mut App, result, tx| {
        let png = match result.and_then(|pixels| pixels.to_png().map_err(|e| e.to_string())) {
            Ok(png) => png,
            Err(e) => {
                s.profile.message = e;
                return;
            }
        };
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
    let mut options = row().gap(6.0).items_center().flex_wrap();
    if !profile.identity.bio.is_empty() {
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
    let mut image = col()
        .key("profile-share")
        .w_full()
        .padding(26.0)
        .gap(20.0)
        .fill(p.card)
        .linear_gradient(PI, [(0.0, p.card), (1.0, p.bg)])
        .child(header(s, stats, p));
    if !profile.hide_records {
        image = image.child(records(stats, p));
    }
    if !profile.hide_activity {
        image = image
            .child(hairline(p))
            .child(section_label("TOKEN ACTIVITY   ·   LAST 365 DAYS", p))
            .child(chart_view(&stats.daily, profile.chart, p));
    }
    image = image.child(
        row()
            .items_center()
            .gap(8.0)
            .child(logo_el(s, 20.0, p))
            .child(text("Widetok").font(st_name()).color(p.text_secondary)),
    );
    col()
        .w_full()
        .gap(16.0)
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
                .child(primary("profile-export", "Save PNG", export, p)),
        )
        .child(image)
}

fn showcase(profile: &Profile, stats: &ProfileStats, p: &Pal) -> El {
    let id = &profile.identity;
    let mut body = card("profile-showcase", p.primary, p)
        .child(text("Showcase").font(st_card_title()).color(p.text));
    if !id.link.is_empty() {
        let link = id.link.clone();
        body = body.child(
            text(&id.link)
                .font(st_name())
                .color(p.primary_hi)
                .wrap()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.profile.message = tx
                        .open_url(&link)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                }),
        );
    }
    let mut pins = row().gap(6.0).items_center().flex_wrap();
    for name in &id.projects {
        let project = name.clone();
        pins = pins.child(filter_chip(
            format!("unpin-{name}"),
            format!("{name}   ×"),
            true,
            p.primary,
            move |s, _| s.profile.message = s.profile.pin(&project).err().unwrap_or_default(),
            p,
        ));
    }
    if id.projects.is_empty() && id.link.is_empty() {
        body = body.child(empty_note(
            "Pin a project below or add a link in Edit profile.",
            p,
        ));
    }
    if !id.projects.is_empty() {
        body = body.child(pins);
    }
    if id.projects.len() < 3 {
        let mut projects = stats
            .projects
            .iter()
            .filter(|r| r.name != "no project" && !id.projects.contains(&r.name))
            .take(5)
            .peekable();
        if projects.peek().is_some() {
            let mut candidates = row().gap(6.0).items_center().flex_wrap();
            for project in projects {
                let name = project.name.clone();
                candidates = candidates.child(filter_chip(
                    format!("pin-{name}"),
                    format!("+ {name}"),
                    false,
                    p.primary,
                    move |s, _| s.profile.message = s.profile.pin(&name).err().unwrap_or_default(),
                    p,
                ));
            }
            body = body.child(candidates);
        }
    }
    body
}

fn insights(title: &'static str, rows: impl Iterator<Item = (String, String)>, p: &Pal) -> El {
    let mut body = card(title, p.primary, p)
        .grow(1.0)
        .min_w(0.0)
        .gap(10.0)
        .child(text(title).font(st_card_title()).color(p.text));
    let mut rows = rows.take(5).peekable();
    if rows.peek().is_none() {
        body = body.child(empty_note("No recorded activity", p));
    }
    for (label, value) in rows {
        body = body.child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    text(&label)
                        .grow(1.0)
                        .min_w(0.0)
                        .font(st_name())
                        .color(p.text_secondary)
                        .single_line()
                        .help_when_truncated(label),
                )
                .child(text(value).font(st_num()).color(p.text).single_line()),
        );
    }
    body
}

fn select_device(s: &mut App, device: Option<String>) {
    if s.profile.device != device {
        s.profile.device = device;
        s.profile.stats = None;
        s.load_profile();
    }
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
                device_label(d, true),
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
        } else {
            loading::block(p, 130.0, 40.0).key("profile-preview-pending")
        })
}

fn dashboard(s: &App, stats: &ProfileStats, p: &Pal, narrow: bool) -> El {
    let profile = &s.profile;
    let agents = insights(
        "Top agents",
        stats
            .agents
            .iter()
            .map(|r| (agent_name(&r.name), fmt_tokens(r.tokens))),
        p,
    );
    let models = insights(
        "Top models",
        stats
            .models
            .iter()
            .map(|r| (r.name.clone(), fmt_tokens(r.tokens))),
        p,
    );
    let tools = insights(
        "Top tools",
        stats.tools.iter().map(|(k, n)| (k.clone(), fmt_int(*n))),
        p,
    );
    let skills = insights(
        "Top skills",
        stats.skills.iter().map(|(k, n)| (k.clone(), fmt_int(*n))),
        p,
    );
    let lists = if narrow {
        col()
            .gap(14.0)
            .child(row().gap(14.0).items_stretch().child(agents).child(models))
            .child(row().gap(14.0).items_stretch().child(tools).child(skills))
    } else {
        row()
            .w_full()
            .items_stretch()
            .gap(14.0)
            .child(agents)
            .child(models)
            .child(tools)
            .child(skills)
    };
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
        .child(showcase(profile, stats, p))
        .child(lists)
}

pub(super) fn view(s: &App, p: &Pal, narrow: bool) -> El {
    let profile = &s.profile;
    let body = match (&profile.draft, &profile.stats) {
        (Some(draft), _) => editor(s, draft, p),
        (_, Some(Ok(stats))) if profile.preview => preview(s, stats, p),
        (_, Some(Ok(stats))) => dashboard(s, stats, p, narrow),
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
        let identity = draft.identity(vec!["Project".into()]).unwrap();
        save(&path, &identity).unwrap();
        let profile = Profile::read(&path, &marks);
        assert_eq!(profile.identity.nickname, "Sample");
        assert_eq!(profile.identity.username, "sample");
        assert!(profile.avatar.is_some());
        let mut edit = Draft::edit(&profile);
        edit.photo.clear();
        edit.username = TextEdit::new("another");
        let identity = edit.identity(profile.identity.projects).unwrap();
        save(&path, &identity).unwrap();
        let updated = Profile::read(&path, &marks);
        assert_eq!(updated.identity.username, "another");
        assert!(updated.avatar.is_none());
        assert_eq!(updated.identity.projects, ["Project"]);
        std::fs::remove_file(path).unwrap();
    }
}
