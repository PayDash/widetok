//! Sync profile fields in encrypted, immutable vault frames. A field carries its
//! own revision so editing a picture on one computer preserves a bio on another.
use super::*;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;

const KEYS: [&str; 6] = ["nickname", "username", "bio", "link", "avatar", "projects"];
const MAX_IMAGE: usize = 5 * 1024 * 1024;
const MAX_PROFILE: u64 = 28 * 1024 * 1024;
static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Revision {
    time: i64,
    device: String,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    fields: BTreeMap<String, Revision>,
    hashes: BTreeMap<String, String>,
    sent: BTreeMap<String, Revision>,
    requested: bool,
    #[serde(default)]
    file_stamp: Option<(i64, u64)>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Update {
    request: bool,
    fields: BTreeMap<String, (Revision, Value)>,
}

fn read(path: &Path) -> Result<Map<String, Value>, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(e.to_string()),
    };
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_PROFILE {
        return Err("Profile is too large to sync.".into());
    }
    serde_json::from_reader(file).map_err(|e| format!("Read profile: {e}"))
}

fn write(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PROFILE {
        return Err("Profile is too large to save.".into());
    }
    let tmp = path.with_extension(format!("{}.tmp", hex_encode(&random_bytes(8)?)));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    if let Err(e) = result.and_then(|_| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(tmp);
        return Err(e.to_string());
    }
    Ok(())
}

/// Save only the edited fields, even if an incoming sync changed another field
/// while the editor was open.
pub fn save_fields(path: &Path, value: &impl Serialize, fields: &[&str]) -> Result<(), String> {
    let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if fields.is_empty() {
        return Ok(());
    }
    let mut current = read(path)?;
    let mut updated = serde_json::to_value(value).map_err(|e| e.to_string())?;
    for &key in fields {
        if let Some(v) = updated.get_mut(key) {
            current.insert(key.to_string(), v.take());
        }
    }
    write(path, &current)
}

fn digest(value: &Value) -> String {
    wt_core::record_id(&[&value.to_string()])
}

fn empty(key: &str) -> Value {
    if key == "projects" {
        Value::Array(Vec::new())
    } else {
        Value::String(String::new())
    }
}

fn file_stamp(path: &Path) -> Option<(i64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified =
        chrono::DateTime::<chrono::Utc>::from(meta.modified().ok()?).timestamp_nanos_opt()?;
    Some((modified, meta.len()))
}

fn load_state(store: &Store) -> Result<State, String> {
    crate::meta_get(store.conn(), "profile_sync")
        .map(|raw| serde_json::from_str::<State>(&raw))
        .transpose()
        .map_err(|e| e.to_string())
        .map(Option::unwrap_or_default)
}

fn state(store: &Store, path: &Path, data: &Map<String, Value>, mut state: State) -> State {
    state.file_stamp = file_stamp(path);
    let modified = state
        .file_stamp
        .map(|(time, _)| time / 1_000_000)
        .unwrap_or_else(now_ms);
    for key in KEYS {
        let default = empty(key);
        let value = data.get(key).unwrap_or(&default);
        if value == &default && !state.fields.contains_key(key) {
            continue;
        }
        let hash = digest(value);
        if state.hashes.get(key) != Some(&hash) {
            let time = state
                .fields
                .get(key)
                .map_or(modified, |r| modified.max(r.time.saturating_add(1)));
            state.fields.insert(
                key.into(),
                Revision {
                    time,
                    device: store.device_id().to_string(),
                },
            );
            state.hashes.insert(key.into(), hash);
        }
    }
    state
}

fn store_state(store: &Store, state: &State) -> Result<(), String> {
    let raw = serde_json::to_string(state).map_err(|e| e.to_string())?;
    store
        .conn()
        .execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES ('profile_sync',?1)",
            [raw],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn export(
    store: &Store,
    cfg: &SyncConfig,
    out: &mut SyncOutcome,
    name: &str,
    platform: &str,
) -> Result<(), String> {
    let Some(path) = &store.profile_path else {
        return Ok(());
    };
    let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let stored = load_state(store)?;
    if stored.requested && stored.sent == stored.fields && stored.file_stamp == file_stamp(path) {
        return Ok(());
    }
    let mut data = read(path)?;
    let mut state = state(store, path, &data, stored);
    let mut update = Update {
        request: !state.requested,
        ..Default::default()
    };
    for (key, revision) in &state.fields {
        if state.sent.get(key) == Some(revision) {
            continue;
        }
        let value = data.remove(key).unwrap_or_else(|| empty(key));
        if !valid(key, &value) {
            return Err(format!("Invalid profile field: {key}"));
        }
        update.fields.insert(key.clone(), (revision.clone(), value));
    }
    if update.fields.is_empty() && !update.request {
        return store_state(store, &state);
    }
    // Keep each original image within the existing transport limits.
    let avatar = update.fields.remove("avatar");
    let mut publish = |update: Update| -> Result<(), String> {
        let frame = Frame {
            v: 1,
            device_id: store.device_id().into(),
            device_name: name.into(),
            platform: platform.into(),
            exported_at_ms: now_ms(),
            records: Vec::new(),
            profile: Some(update),
        };
        publish_frame(cfg, &frame)?;
        out.exported_frames += 1;
        Ok(())
    };
    if update.request || !update.fields.is_empty() {
        publish(update)?;
    }
    if let Some(avatar) = avatar {
        publish(Update {
            request: false,
            fields: BTreeMap::from([("avatar".into(), avatar)]),
        })?;
    }
    state.requested = true;
    state.sent = state.fields.clone();
    store_state(store, &state)
}

fn valid_photo(value: &Value) -> bool {
    let Some(photo) = value.as_str() else {
        return false;
    };
    if photo.is_empty() {
        return true;
    }
    if photo.len() > MAX_IMAGE.div_ceil(3) * 4 {
        return false;
    }
    base64::engine::general_purpose::STANDARD
        .decode(photo)
        .is_ok_and(|bytes| {
            bytes.len() <= MAX_IMAGE
                && (bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                    || bytes.starts_with(&[0xff, 0xd8, 0xff])
                    || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")))
        })
}

fn valid(key: &str, value: &Value) -> bool {
    match key {
        "avatar" => valid_photo(value),
        "projects" => value.as_array().is_some_and(|list| {
            list.len() <= 3
                && list.iter().all(|project| {
                    if let Some(label) = project.as_str() {
                        return label.len() <= 512;
                    }
                    let Some(obj) = project.as_object() else {
                        return false;
                    };
                    obj.get("name").and_then(Value::as_str).is_some()
                        && obj.iter().all(|(key, field)| match key.as_str() {
                            "photo" => valid_photo(field),
                            "name" | "source" | "bio" => {
                                field.as_str().is_some_and(|s| s.len() <= 1024)
                            }
                            "repo" => field.as_str().is_some_and(|s| {
                                s.is_empty()
                                    || (s.starts_with("https://github.com/") && s.len() <= 512)
                            }),
                            _ => false,
                        })
                })
        }),
        "nickname" | "username" | "bio" => value.as_str().is_some_and(|s| s.len() <= 1024),
        "link" => value
            .as_str()
            .is_some_and(|s| s.is_empty() || (s.starts_with("https://") && s.len() <= 2048)),
        _ => false,
    }
}

pub(super) fn import(store: &Store, update: &Update) -> Result<bool, String> {
    let Some(path) = &store.profile_path else {
        return Ok(false);
    };
    let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut data = read(path)?;
    let mut state = state(store, path, &data, load_state(store)?);
    let mut changed = false;
    for (key, (revision, value)) in &update.fields {
        if !valid(key, value) {
            return Err("Invalid profile field in sync frame.".into());
        }
        if state.fields.get(key).is_some_and(|old| old >= revision) {
            continue;
        }
        if data.get(key) != Some(value) {
            data.insert(key.clone(), value.clone());
            changed = true;
        }
        state.hashes.insert(key.clone(), digest(value));
        state.fields.insert(key.clone(), revision.clone());
        state.sent.insert(key.clone(), revision.clone());
    }
    if changed {
        write(path, &data)?;
        state.file_stamp = file_stamp(path);
    }
    // Older clients may have acknowledged a profile frame before supporting it.
    // Answer a newly upgraded peer once, without making it request another reply.
    if update.request {
        state.sent.clear();
    }
    store_state(store, &state)?;
    Ok(changed)
}
