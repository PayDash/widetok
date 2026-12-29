use super::*;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, from = "SavedProject")]
pub(super) struct Project {
    pub name: String,
    source: String,
    bio: String,
    repo: String,
    photo: String,
    #[serde(skip)]
    image: Option<Image>,
}

// Older profiles stored just the original project label.
#[derive(Deserialize)]
#[serde(untagged)]
enum SavedProject {
    Label(String),
    Details {
        name: String,
        #[serde(default)]
        source: String,
        #[serde(default)]
        bio: String,
        #[serde(default)]
        repo: String,
        #[serde(default)]
        photo: String,
    },
}

impl From<SavedProject> for Project {
    fn from(saved: SavedProject) -> Self {
        match saved {
            SavedProject::Label(label) => Self::named(&label),
            SavedProject::Details {
                name,
                source,
                bio,
                repo,
                photo,
            } => Self {
                name,
                source,
                bio,
                repo,
                photo,
                image: None,
            },
        }
    }
}

impl Project {
    pub fn named(label: &str) -> Self {
        Self {
            source: label.to_string(),
            name: label.to_string(),
            ..Default::default()
        }
    }

    pub fn load_image(&mut self, marks: &Marks) {
        if !self.photo.is_empty() {
            self.image = STANDARD
                .decode(&self.photo)
                .ok()
                .and_then(|bytes| marks.avatar(bytes.into()).ok());
        }
    }
}

#[derive(Default)]
pub(super) struct Draft {
    index: Option<usize>,
    source: String,
    name: TextEdit,
    bio: TextEdit,
    repo: TextEdit,
    pub photo: String,
    pub image: Option<Image>,
}

impl Draft {
    fn edit(index: Option<usize>, project: &Project) -> Self {
        Self {
            index,
            source: project.source.clone(),
            name: TextEdit::new(&project.name),
            bio: TextEdit::new(&project.bio),
            repo: TextEdit::new(&project.repo),
            photo: project.photo.clone(),
            image: project.image.clone(),
        }
    }

    fn project(&self) -> Result<Project, String> {
        let name = self.name.text.trim();
        let bio = self.bio.text.trim();
        if name.is_empty() {
            return Err("Enter a project name.".into());
        }
        if name.chars().count() > 80 || bio.chars().count() > 240 {
            return Err("Use up to 80 characters for the name and 240 for the bio.".into());
        }
        let repo = self.repo.text.trim().trim_end_matches('/');
        let repo = if repo.is_empty() {
            String::new()
        } else {
            let path = repo.strip_prefix("https://github.com/").unwrap_or(repo);
            let valid = |part: &str| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            };
            if !path
                .split_once('/')
                .is_some_and(|(owner, repo)| valid(owner) && valid(repo))
            {
                return Err("Enter a GitHub repository like owner/repo or leave it blank.".into());
            }
            format!("https://github.com/{path}")
        };
        Ok(Project {
            name: name.into(),
            source: self.source.clone(),
            bio: bio.into(),
            repo,
            photo: self.photo.clone(),
            image: self.image.clone(),
        })
    }
}

fn finish(profile: &mut Profile, remove: bool) -> Result<(), String> {
    finish_at(profile, remove, &settings_path())
}

fn finish_at(profile: &mut Profile, remove: bool, path: &Path) -> Result<(), String> {
    let Some(draft) = profile.project.as_ref() else {
        return Ok(());
    };
    let mut id = profile.identity.clone();
    match draft.index {
        Some(i) if remove => {
            id.projects.remove(i);
        }
        Some(i) => id.projects[i] = draft.project()?,
        None if id.projects.len() < 3 => id.projects.push(draft.project()?),
        None => return Err("Remove a project to make room for another.".into()),
    }
    save(path, &id, &["projects"])?;
    profile.identity = id;
    profile.project = None;
    Ok(())
}

fn thumbnail(image: Option<&Image>, p: &Pal) -> El {
    let tile = el().w_full().h(180.0).radius(12.0).fill(p.bg_soft);
    if let Some(img) = image {
        tile.pixels_fit(img.pixels(), SurfaceFit::Fit)
    } else {
        tile.center()
            .child(svg_icon(&ic::PROJECTS, 30.0).color(p.text_muted))
    }
}

pub(super) fn editor(draft: &Draft, synced: bool, p: &Pal) -> El {
    let mut actions = row()
        .gap(10.0)
        .child(primary(
            "project-save",
            "Save project",
            |s, _| {
                s.profile.message = finish(&mut s.profile, false).err().unwrap_or_default();
            },
            p,
        ))
        .child(ghost(
            "project-cancel",
            "Cancel",
            p.text,
            |s, _| {
                s.profile.project = None;
                s.profile.message.clear();
            },
            p,
        ));
    if draft.index.is_some() {
        actions = actions.child(el().grow(1.0)).child(ghost(
            "project-remove",
            "Remove from showcase",
            p.negative,
            |s, _| {
                s.profile.message = finish(&mut s.profile, true).err().unwrap_or_default();
            },
            p,
        ));
    }
    let mut controls = row().gap(10.0).child(ghost(
        "project-photo",
        "Choose picture",
        p.text,
        choose_photo,
        p,
    ));
    if draft.image.is_some() {
        controls = controls.child(ghost(
            "project-photo-remove",
            "Remove",
            p.text_secondary,
            |s, _| {
                if let Some(draft) = &mut s.profile.project {
                    draft.image = None;
                    draft.photo.clear();
                }
            },
            p,
        ));
    }
    let field = |key: &'static str,
                 label: &str,
                 placeholder: &str,
                 value: &TextEdit,
                 set: fn(&mut App) -> &mut TextEdit| {
        col()
            .w_full()
            .gap(6.0)
            .child(text(label).font(st_name()).color(p.text_secondary))
            .child(sync_field(key, label, placeholder, value, p, set))
    };
    card("project-editor", p.primary, p)
        .child(card_header(
            if draft.index.is_some() {
                "Edit project"
            } else {
                "Add project"
            },
            if synced {
                "Syncs with your paired devices"
            } else {
                "Saved on this device"
            },
            p,
        ))
        .child(
            row()
                .gap(20.0)
                .items_start()
                .child(
                    col()
                        .w(246.0)
                        .gap(12.0)
                        .child(
                            thumbnail(draft.image.as_ref(), p)
                                .cursor(Cursor::Pointer)
                                .on_press(choose_photo),
                        )
                        .child(controls),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(12.0)
                        .child(field(
                            "project-name",
                            "Project name",
                            "Name",
                            &draft.name,
                            |s| &mut s.profile.project.as_mut().unwrap().name,
                        ))
                        .child(field(
                            "project-bio",
                            "Project bio",
                            "What does it do?",
                            &draft.bio,
                            |s| &mut s.profile.project.as_mut().unwrap().bio,
                        ))
                        .child(field(
                            "project-repo",
                            "GitHub repository",
                            "https://github.com/owner/repo",
                            &draft.repo,
                            |s| &mut s.profile.project.as_mut().unwrap().repo,
                        )),
                ),
        )
        .child(actions)
}

fn item(project: &Project, index: usize, single: bool, p: &Pal) -> El {
    let mut details = col().grow(1.0).min_w(0.0).gap(10.0).child(
        row()
            .items_center()
            .gap(8.0)
            .child(
                text(&project.name)
                    .font(st_card_title())
                    .color(p.text)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
            .child(filter_chip(
                format!("edit-project-{index}"),
                "Edit".into(),
                false,
                p.primary,
                move |s, _| {
                    s.profile.project = Some(Draft::edit(
                        Some(index),
                        &s.profile.identity.projects[index],
                    ));
                    s.profile.message.clear();
                },
                p,
            )),
    );
    if !project.bio.is_empty() {
        details = details.child(
            text(&project.bio)
                .font(st_name())
                .color(p.text_secondary)
                .wrap(),
        );
    }
    if !project.repo.is_empty() {
        let url = project.repo.clone();
        details = details.child(
            text(url.trim_start_matches("https://"))
                .font(st_caption())
                .color(p.primary_hi)
                .wrap()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.profile.message = tx
                        .open_url(&url)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                }),
        );
    }
    let image = thumbnail(project.image.as_ref(), p);
    let tile = if single {
        row().items_center().gap(18.0).child(image.w(320.0))
    } else {
        col().gap(10.0).child(image)
    };
    tile.key(format!("project-{index}"))
        .grow(1.0)
        .min_w(0.0)
        .padding(12.0)
        .radius(14.0)
        .fill(p.bg.alpha(0.6))
        .border(1.0, p.border_soft)
        .child(details)
}

pub(super) fn view(profile: &Profile, stats: &ProfileStats, p: &Pal) -> El {
    let id = &profile.identity;
    let mut header = row()
        .w_full()
        .items_center()
        .child(text("Showcase").font(st_card_title()).color(p.text))
        .child(el().grow(1.0));
    if id.projects.len() < 3 {
        header = header.child(filter_chip(
            "project-add".into(),
            "+ Add project".into(),
            true,
            p.primary,
            |s, _| {
                s.profile.project = Some(Draft::default());
                s.profile.message.clear();
            },
            p,
        ));
    }
    let mut body = card("profile-showcase", p.primary, p).child(header);
    if !id.link.is_empty() {
        let url = id.link.clone();
        body = body.child(
            text(&id.link)
                .font(st_name())
                .color(p.primary_hi)
                .wrap()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.profile.message = tx
                        .open_url(&url)
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                }),
        );
    }
    if !id.projects.is_empty() {
        let mut tiles = row().w_full().gap(14.0).items_stretch();
        for (index, project) in id.projects.iter().enumerate() {
            tiles = tiles.child(item(project, index, id.projects.len() == 1, p));
        }
        body = body.child(tiles);
    }
    if id.projects.len() < 3 {
        let candidates = stats
            .projects
            .iter()
            .filter(|r| {
                r.name != "no project"
                    && !id.projects.iter().any(|project| project.source == r.name)
            })
            .take(5);
        let mut options = row().gap(6.0).items_center().flex_wrap();
        for entry in candidates {
            let name = entry.name.clone();
            options = options.child(filter_chip(
                format!("pin-{name}"),
                format!("+ {name}"),
                false,
                p.primary,
                move |s, _| {
                    s.profile.project = Some(Draft::edit(None, &Project::named(&name)));
                    s.profile.message.clear();
                },
                p,
            ));
        }
        body = body.child(options);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_pin_can_be_renamed_and_edited_without_losing_its_source() {
        let path = std::env::temp_dir().join(format!("wt-project-test-{}", std::process::id()));
        let marks = Marks::load(noop_waker());
        std::fs::write(&path, r#"{"projects":["Old project"]}"#).unwrap();
        let mut profile = Profile::read(&path, &marks);
        let mut draft = Draft::edit(Some(0), &profile.identity.projects[0]);
        draft.name = TextEdit::new("New name");
        draft.bio = TextEdit::new("An example project");
        draft.repo = TextEdit::new("owner/repo");
        draft.photo = STANDARD.encode(app_icon_png().unwrap());
        profile.project = Some(draft);
        finish_at(&mut profile, false, &path).unwrap();
        let mut profile = Profile::read(&path, &marks);
        let project = &profile.identity.projects[0];
        assert_eq!(project.source, "Old project");
        assert_eq!(project.name, "New name");
        assert_eq!(project.bio, "An example project");
        assert_eq!(project.repo, "https://github.com/owner/repo");
        assert!(project.image.is_some());
        let mut draft = Draft::edit(Some(0), project);
        draft.repo = TextEdit::new("");
        draft.photo.clear();
        draft.image = None;
        profile.project = Some(draft);
        finish_at(&mut profile, false, &path).unwrap();
        let mut profile = Profile::read(&path, &marks);
        assert!(profile.identity.projects[0].repo.is_empty());
        assert!(profile.identity.projects[0].image.is_none());
        profile.project = Some(Draft::edit(Some(0), &profile.identity.projects[0]));
        finish_at(&mut profile, true, &path).unwrap();
        assert!(Profile::read(&path, &marks).identity.projects.is_empty());
        std::fs::remove_file(path).unwrap();
    }
}
