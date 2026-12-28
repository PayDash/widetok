//! End-to-end encrypted multi-device sync. Frames live in a shared cloud folder
//! (Google Drive, OneDrive, iCloud Drive, Dropbox, Syncthing...), in a vault
//! hosted directly by one device over the LAN / Tailscale, or in a private
//! Telegram channel through a user-owned bot (a pinned manifest document lists
//! the encrypted frames stored as documents).
//!
//! Every device keeps a random 256-bit vault key that never enters the vault
//! folder; the folder only holds `vault.json` (public vault id) and immutable
//! encrypted frames under `shards/<device_id>/<frame_id>.wtf`. Frame layout:
//! `"WTK1" | version:u8 | frame_id:[u8;16] | nonce:[u8;24] | len:u32le | ciphertext`,
//! where the plaintext is zstd(JSON batch) sealed with XChaCha20-Poly1305 and
//! AAD `vault_id|device_id|frame_id`. The pairing code carries vault id + key,
//! plus the host's reachable URLs for direct sync.

use crate::{Store, hex_encode, now_ms, random_bytes, report::DeviceInfo};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const VAULT_FILE: &str = "vault.json";
const SYNC_FILE: &str = "sync.json";
const MAGIC: &[u8; 4] = b"WTK1";
const CODE_PREFIX: &[u8; 4] = b"WTV1";
const DIRECT_CODE_PREFIX: &[u8; 4] = b"WTV2";
const TELEGRAM_CODE_PREFIX: &[u8; 4] = b"WTV3";
const TELEGRAM_API: &str = "https://api.telegram.org";
const TG_MANIFEST_FORMAT: &str = "widetok-telegram-manifest";
const TG_MANIFEST_CAPTION: &str = "Widetok sync manifest";
const TG_TIMEOUT: Duration = Duration::from_secs(30);
const TG_MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const FRAME_VERSION: u8 = 1;
const HEADER_LEN: usize = 4 + 1 + 16 + 24 + 4;
const BATCH: usize = 500;
const MAX_FRAME_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FRAME_JSON: u64 = 64 * 1024 * 1024;
/// Ignore absurd vault histories rather than spin forever. Upgrade if a vault
/// legitimately exceeds this many frames per device.
const MAX_FILES_PER_DEVICE: usize = 20_000;
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(900);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncRole {
    /// Shared cloud folder: both sides read and write the same folder.
    #[default]
    Folder,
    /// Direct sync: this device serves its vault folder over HTTP.
    Host,
    /// Direct sync: this device pushes to and pulls from the host.
    Client,
    /// Telegram sync: encrypted frames are documents in a private channel.
    Telegram,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncConfig {
    /// Vault folder. For direct sync this is a private directory in the app data dir.
    pub folder: PathBuf,
    pub vault_id: String,
    /// Base64url (no padding) of the 32-byte vault key.
    pub key: String,
    #[serde(default)]
    pub role: SyncRole,
    /// TCP port the host listens on. Zero for clients and folder mode.
    #[serde(default)]
    pub port: u16,
    /// Host URLs a client tries in order (`http://ip:port`). Empty for hosts/folders.
    #[serde(default)]
    pub hub_urls: Vec<String>,
    /// Telegram bot token from @BotFather. Only set for Telegram sync.
    #[serde(default)]
    pub telegram_token: String,
    /// Telegram channel/chat id (for example `-100...` or `@channel`).
    #[serde(default)]
    pub telegram_chat: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TelegramCreds {
    token: String,
    chat: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedCode {
    vault_id: String,
    key: String,
    hub_urls: Vec<String>,
    telegram: Option<TelegramCreds>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncOutcome {
    pub exported_frames: usize,
    pub exported_records: usize,
    pub imported_frames: usize,
    pub imported_records: usize,
    pub devices: usize,
    pub errors: Vec<String>,
}

impl SyncOutcome {
    pub fn one_line(&self) -> String {
        let mut s = format!(
            "+{} sent, +{} received",
            self.exported_records, self.imported_records
        );
        if self.devices > 0 {
            s.push_str(&format!(" · {} remote device(s)", self.devices));
        }
        s
    }
}

#[derive(Serialize, Deserialize)]
struct VaultMeta {
    format: String,
    version: u32,
    vault_id: String,
}

#[derive(Serialize, Deserialize)]
struct Frame {
    v: u8,
    device_id: String,
    device_name: String,
    platform: String,
    exported_at_ms: i64,
    records: Vec<SyncRecord>,
}

#[derive(Serialize, Deserialize)]
pub struct SyncRecord {
    pub id: String,
    pub agent: String,
    pub session_id: String,
    pub turn_key: String,
    pub ts_ms: i64,
    pub day: String,
    pub tz_off_min: i64,
    pub project_id: Option<String>,
    pub project_label: Option<String>,
    pub model_raw: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    pub cost_micros: i64,
    pub cost_source: String,
    pub tools: Vec<SyncTool>,
}

#[derive(Serialize, Deserialize)]
pub struct SyncTool {
    pub kind: String,
    pub name: String,
    pub server: Option<String>,
    pub count: u64,
}

// ---------------------------------------------------------------------------
// Local config and pairing codes
// ---------------------------------------------------------------------------

pub fn config_path() -> PathBuf {
    crate::data_dir().join(SYNC_FILE)
}

pub fn load_config() -> Option<SyncConfig> {
    let raw = std::fs::read_to_string(config_path()).ok()?;
    let cfg: SyncConfig = serde_json::from_str(&raw).ok()?;
    decode_key(&cfg.key).ok()?;
    Some(cfg)
}

pub fn save_config(cfg: &SyncConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create dir: {e}"))?;
    }
    let raw = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, raw).map_err(|e| format!("save sync config: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn clear_config() -> Result<(), String> {
    match std::fs::remove_file(config_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove sync config: {e}")),
    }
}

fn hex_encode_fixed<const N: usize>(bytes: &[u8]) -> String {
    hex_encode(&bytes[..N])
}

fn decode_hex<const N: usize>(s: &str) -> Result<[u8; N], String> {
    if s.len() != N * 2 {
        return Err(format!("expected {} hex chars", N * 2));
    }
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot =
            u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| "invalid hex".to_string())?;
    }
    Ok(out)
}

fn decode_key(key_b64: &str) -> Result<[u8; 32], String> {
    let raw = URL_SAFE_NO_PAD
        .decode(key_b64.trim())
        .map_err(|_| "invalid vault key".to_string())?;
    raw.try_into()
        .map_err(|_| "vault key must be 32 bytes".to_string())
}

fn push_len_str(raw: &mut Vec<u8>, s: &str, max: usize) -> Result<(), String> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > max {
        return Err("value is empty or too long".to_string());
    }
    raw.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    raw.extend_from_slice(bytes);
    Ok(())
}

fn take_len_str<'a>(raw: &'a [u8], at: &mut usize, max: usize) -> Result<&'a str, String> {
    if *at + 2 > raw.len() {
        return Err("That pairing code is cut off.".to_string());
    }
    let len = u16::from_le_bytes([raw[*at], raw[*at + 1]]) as usize;
    *at += 2;
    if len == 0 || len > max || *at + len > raw.len() {
        return Err("That pairing code is not valid.".to_string());
    }
    let s = std::str::from_utf8(&raw[*at..*at + len])
        .map_err(|_| "That pairing code is not valid.".to_string())?;
    *at += len;
    Ok(s)
}

/// Folder mode: base64url("WTV1" || vault_id[16] || key[32]).
/// Direct mode: base64url("WTV2" || vault_id[16] || key[32] || u16 n || n*(u16 len || url)).
/// Telegram mode: base64url("WTV3" || vault_id[16] || key[32] || u16 len || chat || u16 len || token).
pub fn connect_code(cfg: &SyncConfig) -> Result<String, String> {
    let vid = decode_hex::<16>(&cfg.vault_id)?;
    let key = decode_key(&cfg.key)?;
    let mut raw = Vec::with_capacity(64);
    if cfg.role == SyncRole::Host && !cfg.hub_urls.is_empty() {
        raw.extend_from_slice(DIRECT_CODE_PREFIX);
        raw.extend_from_slice(&vid);
        raw.extend_from_slice(&key);
        let count =
            u16::try_from(cfg.hub_urls.len()).map_err(|_| "too many addresses".to_string())?;
        raw.extend_from_slice(&count.to_le_bytes());
        for url in &cfg.hub_urls {
            push_len_str(&mut raw, url, 200)?;
        }
    } else if cfg.role == SyncRole::Telegram
        && !cfg.telegram_token.trim().is_empty()
        && !cfg.telegram_chat.trim().is_empty()
    {
        raw.extend_from_slice(TELEGRAM_CODE_PREFIX);
        raw.extend_from_slice(&vid);
        raw.extend_from_slice(&key);
        push_len_str(&mut raw, cfg.telegram_chat.trim(), 200)?;
        push_len_str(&mut raw, cfg.telegram_token.trim(), 200)?;
    } else {
        raw.extend_from_slice(CODE_PREFIX);
        raw.extend_from_slice(&vid);
        raw.extend_from_slice(&key);
    }
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

fn parse_connect_code(code: &str) -> Result<ParsedCode, String> {
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let raw = URL_SAFE_NO_PAD
        .decode(compact.as_bytes())
        .map_err(|_| "That pairing code is not valid.".to_string())?;
    if raw.len() < 52 {
        return Err("That pairing code is not valid.".to_string());
    }
    let kind = match &raw[..4] {
        p if p == DIRECT_CODE_PREFIX => SyncRole::Client,
        p if p == TELEGRAM_CODE_PREFIX => SyncRole::Telegram,
        p if p == CODE_PREFIX => SyncRole::Folder,
        _ => return Err("That pairing code is not valid.".to_string()),
    };
    let vault_id = hex_encode_fixed::<16>(&raw[4..20]);
    let key = URL_SAFE_NO_PAD.encode(&raw[20..52]);
    let mut hub_urls = Vec::new();
    let mut telegram = None;
    match kind {
        SyncRole::Client => {
            if raw.len() < 54 {
                return Err("That pairing code is not valid.".to_string());
            }
            let count = u16::from_le_bytes([raw[52], raw[53]]) as usize;
            let mut at = 54usize;
            for _ in 0..count.min(8) {
                let url = take_len_str(&raw, &mut at, 200)?;
                if !url.starts_with("http://") {
                    return Err("That pairing code is not valid.".to_string());
                }
                hub_urls.push(url.to_string());
            }
            if at != raw.len() {
                return Err("That pairing code is not valid.".to_string());
            }
            if hub_urls.is_empty() {
                return Err("That pairing code has no host address.".to_string());
            }
        }
        SyncRole::Telegram => {
            let mut at = 52usize;
            let chat = take_len_str(&raw, &mut at, 200)?.to_string();
            let token = take_len_str(&raw, &mut at, 200)?.to_string();
            if at != raw.len() || !token.contains(':') {
                return Err("That pairing code is not valid.".to_string());
            }
            telegram = Some(TelegramCreds { token, chat });
        }
        _ => {
            if raw.len() != 52 {
                return Err("That pairing code is not valid.".to_string());
            }
        }
    }
    Ok(ParsedCode {
        vault_id,
        key,
        hub_urls,
        telegram,
    })
}

// ---------------------------------------------------------------------------
// Vault lifecycle
// ---------------------------------------------------------------------------

fn write_vault_meta(folder: &Path, vault_id: &str) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("create vault folder: {e}"))?;
    let meta = VaultMeta {
        format: "widetok-vault".to_string(),
        version: 1,
        vault_id: vault_id.to_string(),
    };
    let raw = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
    std::fs::write(folder.join(VAULT_FILE), raw).map_err(|e| format!("write vault: {e}"))
}

fn fresh_vault_keys() -> Result<(String, String), String> {
    let vault_id = hex_encode_fixed::<16>(&random_bytes(16)?);
    let key = URL_SAFE_NO_PAD.encode(&random_bytes(32)?);
    Ok((vault_id, key))
}

/// Creates a new vault in a shared cloud folder and returns its local config
/// plus the pairing code for other devices. Fails if the folder already holds a vault.
pub fn create_vault(folder: &Path) -> Result<(SyncConfig, String), String> {
    let folder = expand_home(folder);
    if folder.join(VAULT_FILE).exists() {
        return Err(
            "That folder already holds a Widetok vault. Join it with its pairing code instead."
                .to_string(),
        );
    }
    let (vault_id, key) = fresh_vault_keys()?;
    write_vault_meta(&folder, &vault_id)?;
    let cfg = SyncConfig {
        folder,
        vault_id,
        key,
        role: SyncRole::Folder,
        port: 0,
        hub_urls: Vec::new(),
        telegram_token: String::new(),
        telegram_chat: String::new(),
    };
    let code = connect_code(&cfg)?;
    Ok((cfg, code))
}

/// Joins an existing cloud-folder vault using a pairing code from another device.
pub fn join_vault(folder: &Path, code: &str) -> Result<SyncConfig, String> {
    let folder = expand_home(folder);
    let parsed = parse_connect_code(code)?;
    if !parsed.hub_urls.is_empty() || parsed.telegram.is_some() {
        return Err(
            "That pairing code is for direct sync, not a cloud folder. Use the matching Join option."
                .to_string(),
        );
    }
    verify_vault_meta(&folder, &parsed.vault_id)?;
    Ok(SyncConfig {
        folder,
        vault_id: parsed.vault_id,
        key: parsed.key,
        role: SyncRole::Folder,
        port: 0,
        hub_urls: Vec::new(),
        telegram_token: String::new(),
        telegram_chat: String::new(),
    })
}

fn local_vault_dir(root: &Path, vault_id: &str) -> PathBuf {
    root.join(vault_id)
}

/// Private local directory for direct-sync vaults (never inside a cloud drive).
pub fn direct_vault_dir(vault_id: &str) -> PathBuf {
    local_vault_dir(&crate::data_dir().join("vaults"), vault_id)
}

/// Local IPv4 addresses other devices can reach: Tailscale (100.64.0.0/10) first,
/// then the LAN address, skipping virtual adapters where possible.
fn local_hub_urls(port: u16) -> Vec<String> {
    let mut tailscale = Vec::new();
    let mut lan = Vec::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            let if_addrs::IfAddr::V4(v4) = iface.addr else {
                continue;
            };
            let ip = v4.ip;
            if ip.is_loopback() || ip.is_link_local() {
                continue;
            }
            let oct = ip.octets();
            let url = format!("http://{ip}:{port}");
            if oct[0] == 100 && (64..=127).contains(&oct[1]) {
                tailscale.push(url);
            } else if ip.is_private() {
                lan.push(url);
            }
        }
    }
    if lan.is_empty() && tailscale.is_empty() {
        // No interface list: ask the routing table for the outbound address.
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect("8.8.8.8:80").is_ok()
            && let Ok(addr) = sock.local_addr()
            && let std::net::IpAddr::V4(ip) = addr.ip()
            && !ip.is_loopback()
            && !ip.is_unspecified()
        {
            lan.push(format!("http://{ip}:{port}"));
        }
    }
    tailscale.sort();
    lan.sort();
    tailscale.extend(lan);
    tailscale.dedup();
    tailscale
}

fn pick_free_port() -> Result<u16, String> {
    let listener = TcpListener::bind(("0.0.0.0", 0)).map_err(|e| format!("pick sync port: {e}"))?;
    listener
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("pick sync port: {e}"))
}

/// Starts a direct-sync vault hosted by this computer. The vault data stays in
/// the app data directory; other devices reach it over the LAN or Tailscale.
pub fn create_direct_vault() -> Result<(SyncConfig, String), String> {
    create_direct_vault_in(&crate::data_dir().join("vaults"))
}

fn create_direct_vault_in(root: &Path) -> Result<(SyncConfig, String), String> {
    let (vault_id, key) = fresh_vault_keys()?;
    let folder = local_vault_dir(root, &vault_id);
    write_vault_meta(&folder, &vault_id)?;
    let port = pick_free_port()?;
    let mut hub_urls = local_hub_urls(port);
    if hub_urls.is_empty() {
        hub_urls.push(format!("http://127.0.0.1:{port}"));
    }
    let cfg = SyncConfig {
        folder,
        vault_id,
        key,
        role: SyncRole::Host,
        port,
        hub_urls,
        telegram_token: String::new(),
        telegram_chat: String::new(),
    };
    let code = connect_code(&cfg)?;
    Ok((cfg, code))
}

/// Joins a direct-sync vault hosted by another computer. The pairing code
/// carries the host's LAN/Tailscale URLs.
pub fn join_direct_vault(code: &str) -> Result<SyncConfig, String> {
    join_direct_vault_in(&crate::data_dir().join("vaults"), code)
}

fn join_direct_vault_in(root: &Path, code: &str) -> Result<SyncConfig, String> {
    let parsed = parse_connect_code(code)?;
    if parsed.hub_urls.is_empty() {
        return Err("That pairing code is not for a direct host.".to_string());
    }
    let folder = local_vault_dir(root, &parsed.vault_id);
    write_vault_meta(&folder, &parsed.vault_id)?;
    Ok(SyncConfig {
        folder,
        vault_id: parsed.vault_id,
        key: parsed.key,
        role: SyncRole::Client,
        port: 0,
        hub_urls: parsed.hub_urls,
        telegram_token: String::new(),
        telegram_chat: String::new(),
    })
}

fn normalize_telegram(token: &str, chat: &str) -> Result<(String, String), String> {
    let token = token.trim().to_string();
    let chat = chat.trim().to_string();
    if token.is_empty() || !token.contains(':') {
        return Err(
            "Paste the bot token from @BotFather (it looks like 123456789:AAE...).".to_string(),
        );
    }
    if chat.is_empty() {
        return Err(
            "Enter the Telegram channel: its @username or an id like -1001234567890.".to_string(),
        );
    }
    Ok((token, chat))
}

/// Creates a Telegram-sync vault. `token` is a bot token from @BotFather and
/// `chat` is a channel the bot can post and pin in.
pub fn create_telegram_vault(token: &str, chat: &str) -> Result<(SyncConfig, String), String> {
    let (token, chat) = normalize_telegram(token, chat)?;
    let agent = tg_agent();
    tg_validate(&agent, &token, &chat)?;
    create_telegram_vault_in(&crate::data_dir().join("vaults"), &token, &chat)
}

fn create_telegram_vault_in(
    root: &Path,
    token: &str,
    chat: &str,
) -> Result<(SyncConfig, String), String> {
    let (vault_id, key) = fresh_vault_keys()?;
    let folder = local_vault_dir(root, &vault_id);
    write_vault_meta(&folder, &vault_id)?;
    let cfg = SyncConfig {
        folder,
        vault_id,
        key,
        role: SyncRole::Telegram,
        port: 0,
        hub_urls: Vec::new(),
        telegram_token: token.to_string(),
        telegram_chat: chat.to_string(),
    };
    let code = connect_code(&cfg)?;
    Ok((cfg, code))
}

/// Joins a Telegram-sync vault using the pairing code from another device.
pub fn join_telegram_vault(code: &str) -> Result<SyncConfig, String> {
    join_telegram_vault_in(&crate::data_dir().join("vaults"), code)
}

fn join_telegram_vault_in(root: &Path, code: &str) -> Result<SyncConfig, String> {
    let parsed = parse_connect_code(code)?;
    let Some(creds) = parsed.telegram else {
        return Err("That pairing code is not for Telegram sync.".to_string());
    };
    let folder = local_vault_dir(root, &parsed.vault_id);
    write_vault_meta(&folder, &parsed.vault_id)?;
    Ok(SyncConfig {
        folder,
        vault_id: parsed.vault_id,
        key: parsed.key,
        role: SyncRole::Telegram,
        port: 0,
        hub_urls: Vec::new(),
        telegram_token: creds.token,
        telegram_chat: creds.chat,
    })
}

/// Joins any direct or Telegram vault from its pairing code. Cloud-folder codes
/// still need the shared folder path and `join_vault`.
pub fn join_from_code(code: &str) -> Result<SyncConfig, String> {
    let parsed = parse_connect_code(code)?;
    if parsed.telegram.is_some() {
        join_telegram_vault(code)
    } else if !parsed.hub_urls.is_empty() {
        join_direct_vault(code)
    } else {
        Err(
            "That is a cloud-folder pairing code. Pass the shared folder path to join it."
                .to_string(),
        )
    }
}

fn expand_home(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"');
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        if let Some(home) = home {
            let rest = trimmed[1..].trim_start_matches(['/', '\\']);
            return if rest.is_empty() {
                home
            } else {
                home.join(rest)
            };
        }
    }
    PathBuf::from(trimmed)
}

fn verify_vault_meta(folder: &Path, vault_id: &str) -> Result<(), String> {
    let path = folder.join(VAULT_FILE);
    let raw = std::fs::read_to_string(&path).map_err(|_| {
        format!(
            "No Widetok vault found in {}. Check the cloud drive has synced that folder.",
            folder.display()
        )
    })?;
    let meta: VaultMeta = serde_json::from_str(&raw)
        .map_err(|_| "vault.json is damaged or not a vault.".to_string())?;
    if meta.format != "widetok-vault" || meta.version != 1 {
        return Err("Unsupported vault format. Update Widetok on this device.".to_string());
    }
    if meta.vault_id != vault_id {
        return Err("That pairing code belongs to a different vault than this folder.".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Frames: encrypt / decrypt
// ---------------------------------------------------------------------------

fn aad(vault_id: &str, device_id: &str, frame_id: &str) -> Vec<u8> {
    format!("{vault_id}|{device_id}|{frame_id}").into_bytes()
}

fn encrypt_frame(
    cfg: &SyncConfig,
    frame_id: &[u8; 16],
    device_id: &str,
    compressed: &[u8],
) -> Result<Vec<u8>, String> {
    let key = decode_key(&cfg.key)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let nonce: [u8; 24] = random_bytes(24)?.try_into().expect("24 random bytes");
    let frame_hex = hex_encode(frame_id);
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: compressed,
                aad: &aad(&cfg.vault_id, device_id, &frame_hex),
            },
        )
        .map_err(|_| "encrypt failed".to_string())?;
    let len = u32::try_from(ct.len()).map_err(|_| "frame too large".to_string())?;
    let mut out = Vec::with_capacity(HEADER_LEN + ct.len());
    out.extend_from_slice(MAGIC);
    out.push(FRAME_VERSION);
    out.extend_from_slice(frame_id);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&ct);
    Ok(out)
}

fn decrypt_frame(
    cfg: &SyncConfig,
    frame_id: &[u8; 16],
    device_id: &str,
    blob: &[u8],
) -> Result<Vec<u8>, String> {
    if blob.len() < HEADER_LEN + 16 || blob.len() as u64 > MAX_FRAME_BYTES {
        return Err("bad frame size".to_string());
    }
    if &blob[..4] != MAGIC {
        return Err("bad frame magic".to_string());
    }
    if blob[4] != FRAME_VERSION {
        return Err("unsupported frame version".to_string());
    }
    let frame_hex = hex_encode(frame_id);
    if blob[5..21] != *frame_id {
        return Err("frame id mismatch".to_string());
    }
    let nonce = &blob[21..45];
    let len = u32::from_le_bytes(blob[45..49].try_into().expect("4 bytes")) as usize;
    let ct = &blob[HEADER_LEN..];
    if ct.len() != len {
        return Err("truncated frame".to_string());
    }
    let key = decode_key(&cfg.key)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ct,
                aad: &aad(&cfg.vault_id, device_id, &frame_hex),
            },
        )
        .map_err(|_| "frame failed authentication (wrong key or corrupted)".to_string())
}

fn zstd_decompress_limited(blob: &[u8]) -> Result<Vec<u8>, String> {
    let decoder = zstd::stream::read::Decoder::new(std::io::Cursor::new(blob))
        .map_err(|e| format!("zstd: {e}"))?;
    let mut out = Vec::new();
    decoder
        .take(MAX_FRAME_JSON + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("zstd: {e}"))?;
    if out.len() as u64 > MAX_FRAME_JSON {
        return Err("frame decompresses too large".to_string());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Exchange
// ---------------------------------------------------------------------------

/// Exports this device's unexported records as new frames, exchanges frames with
/// the vault, then imports every other device's frames into the local store.
pub fn sync_store(store: &mut Store, cfg: &SyncConfig) -> Result<SyncOutcome, String> {
    decode_key(&cfg.key)?;
    verify_vault_meta(&cfg.folder, &cfg.vault_id)?;
    let mut out = SyncOutcome::default();
    match cfg.role {
        SyncRole::Folder => {
            export_pending(store, cfg, &mut out)?;
            import_available(store, cfg, &mut out)?;
        }
        SyncRole::Host => {
            ensure_hub(cfg)?;
            export_pending(store, cfg, &mut out)?;
            import_available(store, cfg, &mut out)?;
        }
        SyncRole::Client => {
            export_pending(store, cfg, &mut out)?;
            let hub = reachable_hub(cfg)?;
            let own = store.device_id().to_string();
            upload_local_frames(cfg, &hub, &own)?;
            pull_remote_frames(store, cfg, &hub, &own, &mut out)?;
            import_available(store, cfg, &mut out)?;
        }
        SyncRole::Telegram => sync_telegram(store, cfg, &mut out)?,
    }
    out.devices = store.remote_device_count();
    Ok(out)
}

// ---------------------------------------------------------------------------
// Direct sync: tiny HTTP exchange on the local network / Tailscale
// ---------------------------------------------------------------------------

const HUB_PREFIX: &str = "/wt/v1/";

static HUBS: OnceLock<Mutex<Vec<(u16, PathBuf)>>> = OnceLock::new();

/// Starts the direct-sync HTTP listener for a host config. Idempotent per port+folder.
pub fn ensure_hub(cfg: &SyncConfig) -> Result<(), String> {
    if cfg.role != SyncRole::Host {
        return Ok(());
    }
    let hubs = HUBS.get_or_init(|| Mutex::new(Vec::new()));
    {
        let guard = hubs
            .lock()
            .map_err(|_| "sync hub state poisoned".to_string())?;
        if guard
            .iter()
            .any(|(port, folder)| *port == cfg.port && *folder == cfg.folder)
        {
            return Ok(());
        }
    }
    let listener = TcpListener::bind(("0.0.0.0", cfg.port))
        .map_err(|e| format!("start direct sync on port {}: {e}", cfg.port))?;
    let folder = cfg.folder.clone();
    let vault_id = cfg.vault_id.clone();
    std::thread::Builder::new()
        .name("widetok-sync-hub".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let folder = folder.clone();
                let vault_id = vault_id.clone();
                let _ = std::thread::spawn(move || {
                    let _ = handle_hub_conn(stream, &folder, &vault_id);
                });
            }
        })
        .map_err(|e| format!("start sync hub thread: {e}"))?;
    hubs.lock()
        .map_err(|_| "sync hub state poisoned".to_string())?
        .push((cfg.port, cfg.folder.clone()));
    Ok(())
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn respond(stream: &mut TcpStream, status: u16, reason: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn parse_shard_path(rest: &str) -> Option<(String, String)> {
    let (device, frame) = rest.split_once('/')?;
    decode_hex::<16>(device).ok()?;
    decode_hex::<16>(frame).ok()?;
    if frame.len() != 32 || device.len() != 32 {
        return None;
    }
    Some((device.to_string(), frame.to_string()))
}

fn list_frames(folder: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(shards) = std::fs::read_dir(folder.join("shards")) else {
        return out;
    };
    for dir in shards.flatten() {
        let Some(device) = dir.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if decode_hex::<16>(&device).is_err() || !dir.path().is_dir() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for file in files.flatten() {
            let Some(name) = file.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let Some(frame) = name.strip_suffix(".wtf") else {
                continue;
            };
            if frame.starts_with('.') || decode_hex::<16>(frame).is_err() {
                continue;
            }
            out.push((device.clone(), frame.to_string()));
            if out.len() >= MAX_FILES_PER_DEVICE * 16 {
                return out;
            }
        }
    }
    out.sort();
    out
}

fn write_frame_file(folder: &Path, device: &str, frame: &str, blob: &[u8]) -> Result<(), String> {
    let dir = folder.join("shards").join(device);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create shard dir: {e}"))?;
    let name = format!("{frame}.wtf");
    let path = dir.join(&name);
    if path.exists() {
        return Ok(());
    }
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, blob).map_err(|e| format!("write frame: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("publish frame: {e}"))
}

fn handle_hub_conn(mut stream: TcpStream, folder: &Path, vault_id: &str) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 16 * 1024 {
            return respond(&mut stream, 431, "Request Header Fields Too Large", b"");
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut parts = lines.next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((key, value)) = line.split_once(':')
            && key.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap_or(usize::MAX);
        }
    }
    if content_length > MAX_FRAME_BYTES as usize {
        return respond(&mut stream, 413, "Payload Too Large", b"");
    }
    let body_start = head_end + 4;
    let mut body = buf[body_start..].to_vec();
    body.truncate(content_length.min(body.len()));
    while body.len() < content_length {
        let want = (content_length - body.len()).min(chunk.len());
        let n = stream.read(&mut chunk[..want])?;
        if n == 0 {
            return respond(&mut stream, 400, "Bad Request", b"");
        }
        body.extend_from_slice(&chunk[..n]);
    }
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let vault_ok = query
        .split('&')
        .any(|kv| kv.strip_prefix("vault=") == Some(vault_id));
    if !vault_ok {
        return respond(&mut stream, 404, "Not Found", b"");
    }
    let Some(rest) = path.strip_prefix(HUB_PREFIX) else {
        return respond(&mut stream, 404, "Not Found", b"");
    };
    match (method.as_str(), rest) {
        ("GET", "health") => respond(&mut stream, 200, "OK", b"ok"),
        ("GET", "list") => {
            let frames = list_frames(folder);
            let json = serde_json::to_vec(&frames).unwrap_or_else(|_| b"[]".to_vec());
            respond(&mut stream, 200, "OK", &json)
        }
        ("GET", p) if p.starts_with("frame/") => {
            let Some((device, frame)) = parse_shard_path(&p["frame/".len()..]) else {
                return respond(&mut stream, 400, "Bad Request", b"");
            };
            let path = folder
                .join("shards")
                .join(&device)
                .join(format!("{frame}.wtf"));
            match std::fs::read(&path) {
                Ok(blob) => respond(&mut stream, 200, "OK", &blob),
                Err(_) => respond(&mut stream, 404, "Not Found", b""),
            }
        }
        ("POST", p) if p.starts_with("frame/") => {
            let Some((device, frame)) = parse_shard_path(&p["frame/".len()..]) else {
                return respond(&mut stream, 400, "Bad Request", b"");
            };
            if body.len() < HEADER_LEN + 16 || &body[..4] != MAGIC {
                return respond(&mut stream, 400, "Bad Request", b"");
            }
            match write_frame_file(folder, &device, &frame, &body) {
                Ok(()) => respond(&mut stream, 200, "OK", b"ok"),
                Err(_) => respond(&mut stream, 500, "Internal Server Error", b""),
            }
        }
        _ => respond(&mut stream, 404, "Not Found", b""),
    }
}

struct HubResponse {
    status: u16,
    body: Vec<u8>,
}

fn hub_request(base: &str, method: &str, path: &str, body: &[u8]) -> Result<HubResponse, String> {
    use std::net::ToSocketAddrs;
    let host_port = base
        .strip_prefix("http://")
        .ok_or_else(|| "host address must start with http://".to_string())?
        .trim_end_matches('/');
    if host_port.is_empty() {
        return Err("host address is empty".to_string());
    }
    let addrs: Vec<_> = host_port
        .to_socket_addrs()
        .map_err(|e| format!("resolve {host_port}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("resolve {host_port}: no addresses"));
    }
    let mut last_err = String::new();
    for addr in addrs {
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) else {
            last_err = format!("connect {addr} failed");
            continue;
        };
        let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
        let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        if stream.write_all(head.as_bytes()).is_err()
            || stream.write_all(body).is_err()
            || stream.flush().is_err()
        {
            last_err = format!("send to {addr} failed");
            continue;
        }
        let mut raw = Vec::new();
        if stream
            .take(MAX_FRAME_BYTES + 1_048_576)
            .read_to_end(&mut raw)
            .is_err()
        {
            last_err = format!("read from {addr} failed");
            continue;
        }
        let Some(split) = find_subslice(&raw, b"\r\n\r\n") else {
            last_err = format!("bad response from {addr}");
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..split]);
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| "bad response status".to_string())?;
        return Ok(HubResponse {
            status,
            body: raw[split + 4..].to_vec(),
        });
    }
    Err(last_err)
}

fn vault_query(cfg: &SyncConfig) -> String {
    format!("vault={}", cfg.vault_id)
}

fn reachable_hub(cfg: &SyncConfig) -> Result<String, String> {
    let mut tried = Vec::new();
    for url in &cfg.hub_urls {
        let path = format!("{HUB_PREFIX}health?{}", vault_query(cfg));
        match hub_request(url, "GET", &path, &[]) {
            Ok(resp) if resp.status == 200 => return Ok(url.clone()),
            Ok(resp) => tried.push(format!("{url} ({})", resp.status)),
            Err(e) => tried.push(format!("{url} ({e})")),
        }
    }
    let list = if tried.is_empty() {
        "no address in the pairing code".to_string()
    } else {
        tried.join(", ")
    };
    Err(format!(
        "Can't reach the host computer. Make sure it is on and Widetok is open, and both computers are on the same Wi-Fi or signed in to Tailscale. Tried: {list}"
    ))
}

fn upload_local_frames(cfg: &SyncConfig, hub: &str, own: &str) -> Result<(), String> {
    let dir = cfg.folder.join("shards").join(own);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(());
    };
    let mut frames: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| !n.starts_with('.') && n.ends_with(".wtf"))
        })
        .collect();
    frames.sort();
    for (seen, path) in frames.into_iter().enumerate() {
        if seen >= MAX_FILES_PER_DEVICE {
            break;
        }
        let Some(frame) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        if decode_hex::<16>(&frame).is_err() {
            continue;
        }
        let meta = std::fs::metadata(&path).map_err(|e| format!("stat frame: {e}"))?;
        if meta.len() > MAX_FRAME_BYTES {
            continue;
        }
        let blob = std::fs::read(&path).map_err(|e| format!("read frame: {e}"))?;
        let req = format!("{HUB_PREFIX}frame/{own}/{frame}?{}", vault_query(cfg));
        let resp = hub_request(hub, "POST", &req, &blob)?;
        if resp.status != 200 {
            return Err(format!("host rejected frame upload ({})", resp.status));
        }
    }
    Ok(())
}

fn pull_remote_frames(
    store: &Store,
    cfg: &SyncConfig,
    hub: &str,
    own: &str,
    out: &mut SyncOutcome,
) -> Result<(), String> {
    let path = format!("{HUB_PREFIX}list?{}", vault_query(cfg));
    let resp = hub_request(hub, "GET", &path, &[])?;
    if resp.status != 200 {
        return Err(format!("host refused frame list ({})", resp.status));
    }
    let frames: Vec<(String, String)> = serde_json::from_slice(&resp.body)
        .map_err(|_| "host sent an invalid frame list".to_string())?;
    let mut per_device = std::collections::HashMap::<String, usize>::new();
    for (device, frame) in frames {
        if device == own || decode_hex::<16>(&device).is_err() || decode_hex::<16>(&frame).is_err()
        {
            continue;
        }
        let count = per_device.entry(device.clone()).or_insert(0);
        if *count >= MAX_FILES_PER_DEVICE {
            continue;
        }
        let path = format!("{HUB_PREFIX}frame/{device}/{frame}?{}", vault_query(cfg));
        let target = cfg
            .folder
            .join("shards")
            .join(&device)
            .join(format!("{frame}.wtf"));
        if target.exists() {
            continue;
        }
        if store.frame_imported(&frame).unwrap_or(false) {
            continue;
        }
        *count += 1;
        match hub_request(hub, "GET", &path, &[]) {
            Ok(r) if r.status == 200 => {
                if r.body.len() as u64 > MAX_FRAME_BYTES
                    || r.body.len() < HEADER_LEN + 16
                    || &r.body[..4] != MAGIC
                {
                    push_error(out, format!("{device}/{frame}: bad frame from host"));
                    continue;
                }
                if let Err(e) = write_frame_file(&cfg.folder, &device, &frame, &r.body) {
                    push_error(out, format!("{device}/{frame}: {e}"));
                }
            }
            Ok(r) => push_error(out, format!("{device}/{frame}: host returned {}", r.status)),
            Err(e) => push_error(out, format!("{device}/{frame}: {e}")),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Telegram sync: encrypted frames stored as documents in a private channel
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct TgEntry {
    device: String,
    frame: String,
    file_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TgManifest {
    format: String,
    entries: Vec<TgEntry>,
}

impl TgManifest {
    fn empty() -> Self {
        Self {
            format: TG_MANIFEST_FORMAT.to_string(),
            entries: Vec::new(),
        }
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec(self).map_err(|e| format!("encode manifest: {e}"))
    }
}

struct TgPinned {
    message_id: i64,
    file_id: String,
}

fn telegram_params(cfg: &SyncConfig) -> Result<(String, String), String> {
    normalize_telegram(&cfg.telegram_token, &cfg.telegram_chat)
}

fn tg_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(TG_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

fn tg_err_text(e: &ureq::Error, token: &str) -> String {
    // Transport errors can echo the request URL, which contains the bot token.
    e.to_string().replace(token, "***")
}

fn tg_error(code: i64, desc: &str, token: &str) -> String {
    let desc = desc.replace(token, "***");
    let low = desc.to_ascii_lowercase();
    if code == 401 || low.contains("unauthorized") {
        "Telegram rejected the bot token. Copy it again from @BotFather.".to_string()
    } else if low.contains("chat not found") {
        "Telegram couldn't find that channel. Use its @username or an id like -1001234567890, and add the bot as an admin.".to_string()
    } else if code == 403
        || low.contains("chat_write_forbidden")
        || low.contains("not enough rights")
        || low.contains("have no rights")
    {
        "The bot can't post or pin in that channel. Add it as an admin with post and pin permissions."
            .to_string()
    } else if code == 429 || low.contains("too many requests") {
        "Telegram is rate limiting this bot. Try again in a minute.".to_string()
    } else {
        format!("Telegram: {desc}")
    }
}

fn tg_parse_json(
    res: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    token: &str,
    what: &str,
) -> Result<serde_json::Value, String> {
    let mut resp =
        res.map_err(|e| format!("Telegram {what} failed: {}", tg_err_text(&e, token)))?;
    let raw = resp
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("Telegram {what} failed: {}", tg_err_text(&e, token)))?;
    let value: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|_| format!("Telegram {what} returned an unreadable response."))?;
    if value.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        let code = value
            .get("error_code")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        let desc = value
            .get("description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("request failed");
        return Err(tg_error(code, desc, token));
    }
    Ok(value)
}

fn tg_call(
    agent: &ureq::Agent,
    token: &str,
    method: &str,
    params: &[(&str, String)],
) -> Result<serde_json::Value, String> {
    let url = format!("{TELEGRAM_API}/bot{token}/{method}");
    let res = agent
        .post(&url)
        .send_form(params.iter().map(|(k, v)| (*k, v.as_str())));
    tg_parse_json(res, token, method)
}

fn tg_validate(agent: &ureq::Agent, token: &str, chat: &str) -> Result<(), String> {
    tg_call(agent, token, "getMe", &[])?;
    tg_call(agent, token, "getChat", &[("chat_id", chat.to_string())])?;
    Ok(())
}

fn tg_download(
    agent: &ureq::Agent,
    token: &str,
    file_id: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let info = tg_call(agent, token, "getFile", &[("file_id", file_id.to_string())])?;
    let path = info
        .pointer("/result/file_path")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "Telegram didn't return a file path.".to_string())?;
    let url = format!("{TELEGRAM_API}/file/bot{token}/{path}");
    let mut resp = agent
        .get(&url)
        .call()
        .map_err(|e| format!("Telegram file download failed: {}", tg_err_text(&e, token)))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("Telegram file download failed ({status})."));
    }
    resp.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| format!("Telegram file download failed: {}", tg_err_text(&e, token)))
}

fn tg_pinned_from_chat(chat_json: &serde_json::Value) -> Option<TgPinned> {
    let pin = chat_json.pointer("/result/pinned_message")?;
    if pin.get("caption").and_then(serde_json::Value::as_str) != Some(TG_MANIFEST_CAPTION) {
        return None;
    }
    Some(TgPinned {
        message_id: pin.get("message_id")?.as_i64()?,
        file_id: pin.pointer("/document/file_id")?.as_str()?.to_string(),
    })
}

fn tg_fetch_manifest(
    agent: &ureq::Agent,
    token: &str,
    pin: &TgPinned,
) -> Result<TgManifest, String> {
    let bytes = tg_download(agent, token, &pin.file_id, TG_MAX_MANIFEST_BYTES)?;
    let manifest: TgManifest = serde_json::from_slice(&bytes)
        .map_err(|_| "The Telegram vault manifest is unreadable.".to_string())?;
    if manifest.format != TG_MANIFEST_FORMAT {
        return Err("The pinned Telegram message is not a Widetok manifest.".to_string());
    }
    Ok(manifest)
}

fn tg_create_manifest(
    agent: &ureq::Agent,
    token: &str,
    chat: &str,
    had_foreign_pin: bool,
) -> Result<TgPinned, String> {
    let bytes = TgManifest::empty().bytes()?;
    let part = ureq::unversioned::multipart::Part::bytes(&bytes)
        .file_name("widetok-manifest.json")
        .mime_str("application/json")
        .map_err(|e| format!("manifest part: {e}"))?;
    let form = ureq::unversioned::multipart::Form::new()
        .text("chat_id", chat)
        .text("caption", TG_MANIFEST_CAPTION)
        .part("document", part);
    let url = format!("{TELEGRAM_API}/bot{token}/sendDocument");
    let sent = tg_parse_json(agent.post(&url).send(form), token, "sendDocument")?;
    let message_id = sent
        .pointer("/result/message_id")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| "Telegram didn't return the manifest message.".to_string())?;
    let file_id = sent
        .pointer("/result/document/file_id")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "Telegram didn't return the manifest file.".to_string())?
        .to_string();
    // getChat only reports one pinned message; clear a foreign pin so the manifest is it.
    if had_foreign_pin {
        tg_call(
            agent,
            token,
            "unpinAllMessages",
            &[("chat_id", chat.to_string())],
        )?;
    }
    tg_call(
        agent,
        token,
        "pinChatMessage",
        &[
            ("chat_id", chat.to_string()),
            ("message_id", message_id.to_string()),
            ("disable_notification", "true".to_string()),
        ],
    )?;
    Ok(TgPinned {
        message_id,
        file_id,
    })
}

fn tg_update_manifest(
    agent: &ureq::Agent,
    token: &str,
    chat: &str,
    pin: &TgPinned,
    manifest: &TgManifest,
) -> Result<(), String> {
    let bytes = manifest.bytes()?;
    let media = serde_json::json!({
        "type": "document",
        "media": "attach://manifest",
        "caption": TG_MANIFEST_CAPTION
    })
    .to_string();
    let part = ureq::unversioned::multipart::Part::bytes(&bytes)
        .file_name("widetok-manifest.json")
        .mime_str("application/json")
        .map_err(|e| format!("manifest part: {e}"))?;
    let message_id = pin.message_id.to_string();
    let form = ureq::unversioned::multipart::Form::new()
        .text("chat_id", chat)
        .text("message_id", &message_id)
        .text("media", &media)
        .part("manifest", part);
    let url = format!("{TELEGRAM_API}/bot{token}/editMessageMedia");
    tg_parse_json(agent.post(&url).send(form), token, "editMessageMedia")?;
    Ok(())
}

fn tg_upload_frame(
    agent: &ureq::Agent,
    token: &str,
    chat: &str,
    device: &str,
    frame: &str,
    blob: &[u8],
) -> Result<String, String> {
    let name = format!("{device}_{frame}.wtf");
    let part = ureq::unversioned::multipart::Part::bytes(blob)
        .file_name(&name)
        .mime_str("application/octet-stream")
        .map_err(|e| format!("frame part: {e}"))?;
    let form = ureq::unversioned::multipart::Form::new()
        .text("chat_id", chat)
        .part("document", part);
    let url = format!("{TELEGRAM_API}/bot{token}/sendDocument");
    let sent = tg_parse_json(agent.post(&url).send(form), token, "sendDocument")?;
    sent.pointer("/result/document/file_id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "Telegram didn't return the uploaded frame.".to_string())
}

fn tg_ensure_manifest(
    agent: &ureq::Agent,
    token: &str,
    chat: &str,
) -> Result<(TgPinned, TgManifest), String> {
    let chat_json = tg_call(agent, token, "getChat", &[("chat_id", chat.to_string())])?;
    if let Some(pin) = tg_pinned_from_chat(&chat_json) {
        let manifest = tg_fetch_manifest(agent, token, &pin)?;
        return Ok((pin, manifest));
    }
    let had_foreign_pin = chat_json.pointer("/result/pinned_message").is_some();
    let pin = tg_create_manifest(agent, token, chat, had_foreign_pin)?;
    Ok((pin, TgManifest::empty()))
}

fn sync_telegram(store: &mut Store, cfg: &SyncConfig, out: &mut SyncOutcome) -> Result<(), String> {
    let (token, chat) = telegram_params(cfg)?;
    export_pending(store, cfg, out)?;
    let agent = tg_agent();
    let (pin, mut manifest) = tg_ensure_manifest(&agent, &token, &chat)?;
    let own = store.device_id().to_string();
    let mut known: std::collections::HashSet<(String, String)> = manifest
        .entries
        .iter()
        .map(|e| (e.device.clone(), e.frame.clone()))
        .collect();

    let mut added = false;
    for (device, frame) in list_frames(&cfg.folder) {
        if device != own || known.contains(&(device.clone(), frame.clone())) {
            continue;
        }
        if manifest.entries.len() >= MAX_FILES_PER_DEVICE {
            push_error(out, "Telegram vault manifest is full".to_string());
            break;
        }
        let path = cfg
            .folder
            .join("shards")
            .join(&device)
            .join(format!("{frame}.wtf"));
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_FRAME_BYTES {
            continue;
        }
        let blob = std::fs::read(&path).map_err(|e| format!("read frame: {e}"))?;
        match tg_upload_frame(&agent, &token, &chat, &device, &frame, &blob) {
            Ok(file_id) => {
                manifest.entries.push(TgEntry {
                    device: device.clone(),
                    frame: frame.clone(),
                    file_id,
                });
                known.insert((device, frame));
                added = true;
            }
            Err(e) => {
                push_error(out, format!("{device}/{frame}: {e}"));
                break;
            }
        }
    }
    if added {
        // Merge with what another device may have written meanwhile.
        let fresh = tg_call(&agent, &token, "getChat", &[("chat_id", chat.clone())])
            .ok()
            .and_then(|c| tg_pinned_from_chat(&c))
            .and_then(|p| tg_fetch_manifest(&agent, &token, &p).ok());
        if let Some(fresh) = fresh {
            let mut merged = fresh;
            for entry in &manifest.entries {
                if !merged
                    .entries
                    .iter()
                    .any(|m| m.device == entry.device && m.frame == entry.frame)
                {
                    merged.entries.push(entry.clone());
                }
            }
            manifest = merged;
        }
        tg_update_manifest(&agent, &token, &chat, &pin, &manifest)?;
    }

    let mut per_device = std::collections::HashMap::<String, usize>::new();
    for entry in &manifest.entries {
        if entry.device == own
            || decode_hex::<16>(&entry.device).is_err()
            || decode_hex::<16>(&entry.frame).is_err()
        {
            continue;
        }
        let target = cfg
            .folder
            .join("shards")
            .join(&entry.device)
            .join(format!("{}.wtf", entry.frame));
        if target.exists() || store.frame_imported(&entry.frame).unwrap_or(false) {
            continue;
        }
        let count = per_device.entry(entry.device.clone()).or_insert(0);
        if *count >= MAX_FILES_PER_DEVICE {
            continue;
        }
        *count += 1;
        match tg_download(&agent, &token, &entry.file_id, MAX_FRAME_BYTES) {
            Ok(blob) => {
                if blob.len() < HEADER_LEN + 16 || &blob[..4] != MAGIC {
                    push_error(
                        out,
                        format!("{}/{}: bad frame from Telegram", entry.device, entry.frame),
                    );
                    continue;
                }
                if let Err(e) = write_frame_file(&cfg.folder, &entry.device, &entry.frame, &blob) {
                    push_error(out, format!("{}/{}: {e}", entry.device, entry.frame));
                }
            }
            Err(e) => push_error(out, format!("{}/{}: {e}", entry.device, entry.frame)),
        }
    }
    import_available(store, cfg, out)
}

fn export_pending(
    store: &mut Store,
    cfg: &SyncConfig,
    out: &mut SyncOutcome,
) -> Result<(), String> {
    let device_id = store.device_id().to_string();
    let (device_name, platform) = store.device_info(&device_id);
    let dir = cfg.folder.join("shards").join(&device_id);
    loop {
        let records = store.pending_export(&device_id, BATCH)?;
        if records.is_empty() {
            break;
        }
        let frame_id: [u8; 16] = random_bytes(16)?.try_into().expect("16 random bytes");
        let frame = Frame {
            v: 1,
            device_id: device_id.clone(),
            device_name: device_name.clone(),
            platform: platform.clone(),
            exported_at_ms: now_ms(),
            records,
        };
        let json = serde_json::to_vec(&frame).map_err(|e| e.to_string())?;
        let compressed = zstd::encode_all(&json[..], 3).map_err(|e| format!("zstd: {e}"))?;
        let blob = encrypt_frame(cfg, &frame_id, &device_id, &compressed)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("create shard dir: {e}"))?;
        let name = format!("{}.wtf", hex_encode(&frame_id));
        let tmp = dir.join(format!(".{name}.tmp"));
        let final_path = dir.join(&name);
        std::fs::write(&tmp, &blob).map_err(|e| format!("write frame: {e}"))?;
        std::fs::rename(&tmp, &final_path).map_err(|e| format!("publish frame: {e}"))?;
        let ids: Vec<String> = frame.records.iter().map(|r| r.id.clone()).collect();
        store.mark_exported(&ids)?;
        out.exported_frames += 1;
        out.exported_records += ids.len();
    }
    Ok(())
}

fn import_available(
    store: &mut Store,
    cfg: &SyncConfig,
    out: &mut SyncOutcome,
) -> Result<(), String> {
    let shards = cfg.folder.join("shards");
    let read = match std::fs::read_dir(&shards) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("read shards: {e}")),
    };
    let own = store.device_id().to_string();
    let mut dirs: Vec<PathBuf> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let Some(device_dir) = dir.file_name().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        if device_dir == own || device_dir.starts_with('.') {
            continue;
        }
        if decode_hex::<16>(&device_dir).is_err() {
            continue;
        }
        let files = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let mut frames: Vec<PathBuf> = files
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()) == Some("wtf")
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| !n.starts_with('.'))
            })
            .collect();
        frames.sort();
        for (seen, path) in frames.into_iter().enumerate() {
            if seen >= MAX_FILES_PER_DEVICE {
                push_error(
                    out,
                    format!("{device_dir}: more than {MAX_FILES_PER_DEVICE} frames; stopping"),
                );
                break;
            }
            let Some(stem) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            let Ok(frame_id) = decode_hex::<16>(&stem) else {
                continue;
            };
            match store.frame_imported(&stem) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => {
                    push_error(out, format!("{device_dir}/{stem}: {e}"));
                    continue;
                }
            }
            match import_one(store, cfg, &path, &device_dir, &frame_id, &stem) {
                Ok(inserted) => {
                    out.imported_frames += 1;
                    out.imported_records += inserted;
                }
                Err(e) => push_error(out, format!("{device_dir}/{stem}: {e}")),
            }
        }
    }
    Ok(())
}

fn push_error(out: &mut SyncOutcome, msg: String) {
    if out.errors.len() < 6 {
        out.errors.push(msg);
    }
}

fn import_one(
    store: &mut Store,
    cfg: &SyncConfig,
    path: &Path,
    device_dir: &str,
    frame_id: &[u8; 16],
    stem: &str,
) -> Result<usize, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("stat: {e}"))?;
    if meta.len() > MAX_FRAME_BYTES {
        return Err("frame too large".to_string());
    }
    let blob = std::fs::read(path).map_err(|e| format!("read: {e}"))?;
    let compressed = decrypt_frame(cfg, frame_id, device_dir, &blob)?;
    let json = zstd_decompress_limited(&compressed)?;
    let frame: Frame =
        serde_json::from_slice(&json).map_err(|_| "frame payload is invalid".to_string())?;
    if frame.v != 1 {
        return Err("unsupported payload version".to_string());
    }
    if frame.device_id != device_dir {
        return Err("frame device does not match its folder".to_string());
    }
    if frame.records.len() > BATCH * 4 {
        return Err("frame holds too many records".to_string());
    }
    let inserted = store.import_frame(&frame)?;
    store.mark_frame(stem, &frame.device_id)?;
    Ok(inserted)
}

// ---------------------------------------------------------------------------
// Store-side persistence
// ---------------------------------------------------------------------------

impl Store {
    pub fn remote_device_count(&self) -> usize {
        self.conn()
            .query_row(
                "SELECT COUNT(*) FROM devices WHERE device_id != ?1",
                params![self.device_id()],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .unwrap_or(0)
    }

    /// Devices known to this store plus the local device's own token/cost share
    /// in the trailing period, for the sync screen.
    pub fn devices_with_usage(&self, days: u32) -> Vec<DeviceInfo> {
        let q = crate::report::Query {
            days,
            ..Default::default()
        };
        self.report_query(&q)
            .map(|r| r.facets.devices)
            .unwrap_or_default()
    }

    fn pending_export(&self, device_id: &str, limit: usize) -> Result<Vec<SyncRecord>, String> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT u.id, u.agent, u.session_id, u.turn_key, u.ts_ms, u.day, u.tz_off_min,
                        u.project_id, p.label, u.model_raw, u.model, u.input, u.output,
                        u.cache_read, u.cache_write, u.reasoning, u.cost_micros, u.cost_source
                 FROM usage u
                 LEFT JOIN projects p ON p.project_id = u.project_id
                 LEFT JOIN sync_exported e ON e.usage_id = u.id
                 WHERE u.device_id = ?1 AND e.usage_id IS NULL
                 ORDER BY u.ts_ms, u.id
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![device_id, limit as i64], |r| {
                Ok(SyncRecord {
                    id: r.get(0)?,
                    agent: r.get(1)?,
                    session_id: r.get(2)?,
                    turn_key: r.get(3)?,
                    ts_ms: r.get(4)?,
                    day: r.get(5)?,
                    tz_off_min: r.get(6)?,
                    project_id: r.get(7)?,
                    project_label: r.get(8)?,
                    model_raw: r.get(9)?,
                    model: r.get(10)?,
                    input: r.get::<_, i64>(11)? as u64,
                    output: r.get::<_, i64>(12)? as u64,
                    cache_read: r.get::<_, i64>(13)? as u64,
                    cache_write: r.get::<_, i64>(14)? as u64,
                    reasoning: r.get::<_, i64>(15)? as u64,
                    cost_micros: r.get(16)?,
                    cost_source: r.get(17)?,
                    tools: Vec::new(),
                })
            })
            .map_err(|e| e.to_string())?;
        let mut records: Vec<SyncRecord> = rows.flatten().collect();
        let mut tools = self
            .conn()
            .prepare(
                "SELECT kind, name, server, count FROM turn_tools WHERE usage_id = ?1 ORDER BY ord",
            )
            .map_err(|e| e.to_string())?;
        for rec in &mut records {
            let items = tools
                .query_map(params![rec.id], |r| {
                    Ok(SyncTool {
                        kind: r.get(0)?,
                        name: r.get(1)?,
                        server: r.get(2)?,
                        count: r.get::<_, i64>(3)? as u64,
                    })
                })
                .map_err(|e| e.to_string())?;
            rec.tools = items.flatten().collect();
        }
        Ok(records)
    }

    fn mark_exported(&mut self, ids: &[String]) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare("INSERT OR IGNORE INTO sync_exported(usage_id) VALUES (?1)")
                .map_err(|e| e.to_string())?;
            for id in ids {
                stmt.execute(params![id]).map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    fn frame_imported(&self, frame_id: &str) -> Result<bool, String> {
        let found: Option<i64> = self
            .conn()
            .query_row(
                "SELECT 1 FROM sync_frames WHERE frame_id = ?1",
                params![frame_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(found.is_some())
    }

    fn mark_frame(&mut self, frame_id: &str, device_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO sync_frames(frame_id, device_id, imported_at) VALUES (?1, ?2, ?3)",
                params![frame_id, device_id, now_ms()],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn import_frame(&mut self, frame: &Frame) -> Result<usize, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO devices(device_id, name, platform, last_seen_ms, is_local)
             VALUES (?1, ?2, ?3, ?4, 0)
             ON CONFLICT(device_id) DO UPDATE SET
               name = excluded.name,
               platform = excluded.platform,
               last_seen_ms = MAX(last_seen_ms, excluded.last_seen_ms),
               is_local = 0",
            params![
                frame.device_id,
                bounded(&frame.device_name, 64),
                bounded(&frame.platform, 24),
                frame.exported_at_ms
            ],
        )
        .map_err(|e| e.to_string())?;
        let mut inserted = 0usize;
        {
            let mut ins_usage = tx
                .prepare(
                    "INSERT OR IGNORE INTO usage(id, device_id, agent, session_id, turn_key, ts_ms, day, tz_off_min,
                       project_id, model_raw, model, input, output, cache_read, cache_write, reasoning, cost_micros, cost_source)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
                )
                .map_err(|e| e.to_string())?;
            let mut ins_project = tx
                .prepare(
                    "INSERT INTO projects(project_id, label) VALUES (?1, ?2)
                     ON CONFLICT(project_id) DO UPDATE SET label = excluded.label",
                )
                .map_err(|e| e.to_string())?;
            let mut ins_tool = tx
                .prepare(
                    "INSERT OR REPLACE INTO turn_tools(usage_id, ord, kind, name, server, count)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(|e| e.to_string())?;
            for rec in &frame.records {
                if rec.id.is_empty() || rec.id.len() > 64 {
                    continue;
                }
                let changed = ins_usage
                    .execute(params![
                        rec.id,
                        frame.device_id,
                        bounded(&rec.agent, 48),
                        bounded(&rec.session_id, 200),
                        bounded(&rec.turn_key, 200),
                        rec.ts_ms,
                        bounded(&rec.day, 10),
                        rec.tz_off_min,
                        rec.project_id.as_deref().map(|s| bounded(s, 64)),
                        bounded(&rec.model_raw, 200),
                        bounded(&rec.model, 200),
                        rec.input as i64,
                        rec.output as i64,
                        rec.cache_read as i64,
                        rec.cache_write as i64,
                        rec.reasoning as i64,
                        rec.cost_micros,
                        bounded(&rec.cost_source, 16),
                    ])
                    .map_err(|e| e.to_string())?;
                if let (Some(id), Some(label)) = (&rec.project_id, &rec.project_label) {
                    ins_project
                        .execute(params![bounded(id, 64), bounded(label, 120)])
                        .map_err(|e| e.to_string())?;
                }
                if changed == 0 {
                    continue;
                }
                inserted += 1;
                for (ord, tool) in rec.tools.iter().take(256).enumerate() {
                    ins_tool
                        .execute(params![
                            rec.id,
                            ord as i64,
                            bounded(&tool.kind, 16),
                            bounded(&tool.name, 120),
                            tool.server.as_deref().map(|s| bounded(s, 120)),
                            tool.count.min(1_000_000) as i64
                        ])
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(inserted)
    }

    /// Forgets everything imported from other devices and marks local records as
    /// not yet exported, so the device can cleanly join a (new) vault.
    pub fn reset_sync(&mut self) -> Result<(), String> {
        let own = self.device_id().to_string();
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM turn_tools WHERE usage_id IN (SELECT id FROM usage WHERE device_id != ?1)",
            params![own],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM usage WHERE device_id != ?1", params![own])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM devices WHERE device_id != ?1", params![own])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM sync_frames", [])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM sync_exported", [])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }
}

fn bounded(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

/// Convenience wrapper used by the CLI status command: local device info plus
/// every known device.
pub fn known_devices(store: &Store) -> Vec<DeviceInfo> {
    let me = store.device_id().to_string();
    let Ok(mut stmt) = store.conn().prepare(
        "SELECT device_id, name, platform, is_local, last_seen_ms FROM devices
         ORDER BY is_local DESC, last_seen_ms DESC LIMIT 32",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |r| {
        Ok(DeviceInfo {
            device_id: r.get(0)?,
            name: r.get(1)?,
            platform: r.get(2)?,
            is_local: r.get::<_, i64>(3)? != 0,
            last_seen_ms: r.get(4)?,
        })
    });
    let mut out: Vec<DeviceInfo> = rows.map(|r| r.flatten().collect()).unwrap_or_default();
    for d in &mut out {
        d.is_local = d.device_id == me;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hostname;
    use crate::report::Query;
    use wt_core::{Pricing, UsageRecord};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wt-sync-{tag}-{}-{}",
            std::process::id(),
            hex_encode(&random_bytes(4).unwrap())
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn rec(id: &str, ts_ms: i64, tokens: u64) -> UsageRecord {
        UsageRecord {
            id: id.to_string(),
            agent: "codex",
            session_id: "s1".to_string(),
            turn_key: format!("turn-{id}"),
            ts_ms,
            project_path: Some("C:/work/repo".to_string()),
            model_raw: "gpt-test".to_string(),
            input: tokens,
            output: 10,
            cache_read: 0,
            cache_write: 0,
            reasoning: 0,
            reported_cost_micros: Some(1_500),
            tools: vec![wt_core::ToolUse::classify("Read", None)],
        }
    }

    #[test]
    fn pairing_code_roundtrip_and_rejects_garbage() {
        let (cfg, code) = create_vault(&temp_dir("vault").join("WidetokVault")).unwrap();
        assert!(code.len() >= 64);
        let parsed = parse_connect_code(&code).unwrap();
        assert_eq!(parsed.vault_id, cfg.vault_id);
        assert_eq!(parsed.key, cfg.key);
        assert!(parsed.hub_urls.is_empty());
        let joined = join_vault(&cfg.folder, &code).unwrap();
        assert_eq!(joined.vault_id, cfg.vault_id);
        assert_eq!(joined.role, SyncRole::Folder);
        assert!(parse_connect_code("not-a-code").is_err());
        // A second vault in the same folder is refused.
        assert!(create_vault(&cfg.folder).is_err());
    }

    #[test]
    fn telegram_code_roundtrip_and_rejects_other_modes() {
        let root = temp_dir("tg");
        let (cfg, code) = create_telegram_vault_in(
            &root.join("host-vaults"),
            "123456789:AAFakeTokenForTests",
            "-1001234567890",
        )
        .unwrap();
        assert_eq!(cfg.role, SyncRole::Telegram);
        let parsed = parse_connect_code(&code).unwrap();
        assert_eq!(
            parsed.telegram,
            Some(TelegramCreds {
                token: "123456789:AAFakeTokenForTests".to_string(),
                chat: "-1001234567890".to_string(),
            })
        );
        assert!(parsed.hub_urls.is_empty());
        let joined = join_telegram_vault_in(&root.join("client-vaults"), &code).unwrap();
        assert_eq!(joined.role, SyncRole::Telegram);
        assert_eq!(joined.vault_id, cfg.vault_id);
        assert_eq!(joined.key, cfg.key);
        assert_eq!(joined.telegram_token, cfg.telegram_token);
        assert_eq!(joined.telegram_chat, cfg.telegram_chat);
        // Other join paths refuse a Telegram code.
        assert!(join_direct_vault_in(&root.join("x"), &code).is_err());
        assert!(join_vault(&root.join("y"), &code).is_err());
        // A direct or folder code is refused by the Telegram join.
        let (direct, direct_code) = create_direct_vault_in(&root.join("d")).unwrap();
        assert!(join_telegram_vault_in(&root.join("z"), &direct_code).is_err());
        let (folder, folder_code) = create_vault(&root.join("f")).unwrap();
        assert!(join_telegram_vault_in(&root.join("w"), &folder_code).is_err());
        assert_ne!(direct.vault_id, folder.vault_id);
        // Empty or malformed code parts are rejected.
        assert!(join_telegram_vault_in(&root.join("q"), "WTV3bad").is_err());
        assert!(normalize_telegram("no-colon", "-100").is_err());
        assert!(normalize_telegram("123:abc", "  ").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn direct_sync_exchanges_frames_over_local_http() {
        let root = temp_dir("direct");
        let (host, code) = create_direct_vault_in(&root.join("host-vaults")).unwrap();
        assert_eq!(host.role, SyncRole::Host);
        assert!(!host.hub_urls.is_empty());
        let parsed = parse_connect_code(&code).unwrap();
        assert_eq!(parsed.hub_urls, host.hub_urls);
        // Folder-only join must refuse a direct code, and vice versa.
        let _ = parsed;
        assert!(join_vault(&root.join("nope"), &code).is_err());

        let client_join = join_direct_vault_in(&root.join("client-vaults"), &code).unwrap();
        assert_eq!(client_join.role, SyncRole::Client);
        assert_eq!(client_join.vault_id, host.vault_id);
        assert_eq!(client_join.key, host.key);
        // Same box test: talk to the listener on loopback.
        let mut client = client_join.clone();
        client.hub_urls = vec![format!("http://127.0.0.1:{}", host.port)];

        let mut a = Store::open(&root.join("host.db")).unwrap();
        let mut b = Store::open(&root.join("client.db")).unwrap();
        let pricing = Pricing::bundled();
        let now = now_ms();
        a.apply_records("codex", &[rec("h1", now - 1_000, 1_000)], &pricing)
            .unwrap();
        let out_a = sync_store(&mut a, &host).unwrap();
        assert_eq!(out_a.exported_records, 1);
        assert!(out_a.errors.is_empty());

        b.apply_records("codex", &[rec("c1", now - 500, 2_000)], &pricing)
            .unwrap();
        let out_b = sync_store(&mut b, &client).unwrap();
        assert_eq!(out_b.imported_records, 1);
        assert!(out_b.errors.is_empty(), "{:?}", out_b.errors);

        // Host picks up the client's pushed frame on its next sync.
        let out_a2 = sync_store(&mut a, &host).unwrap();
        assert_eq!(out_a2.imported_records, 1);
        assert_eq!(out_a2.exported_records, 0);

        for store in [&a, &b] {
            let r = store
                .report_query(&Query {
                    days: 30,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(r.totals.tokens, 3_020);
            assert_eq!(r.devices.len(), 2);
        }
        // Re-syncing both sides is a no-op.
        let out_b2 = sync_store(&mut b, &client).unwrap();
        assert_eq!(out_b2.imported_records + out_b2.exported_records, 0);
        let out_a3 = sync_store(&mut a, &host).unwrap();
        assert_eq!(out_a3.imported_records + out_a3.exported_records, 0);
        assert!(join_direct_vault_in(&root.join("x"), "WTV1bad").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn direct_client_reports_clear_error_when_host_is_offline() {
        let root = temp_dir("offline");
        let (host, code) = create_direct_vault_in(&root.join("host-vaults")).unwrap();
        let mut client = join_direct_vault_in(&root.join("client-vaults"), &code).unwrap();
        // Reserve and release a port so nothing is listening there.
        let dead = pick_free_port().unwrap();
        assert_ne!(dead, host.port);
        client.hub_urls = vec![format!("http://127.0.0.1:{dead}")];
        let mut b = Store::open(&root.join("client.db")).unwrap();
        let err = sync_store(&mut b, &client).unwrap_err();
        assert!(err.contains("Can't reach the host computer"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_devices_exchange_encrypted_usage_both_ways() {
        let root = temp_dir("exchange");
        let folder = root.join("Drive").join("WidetokVault");
        let (cfg_a, code) = create_vault(&folder).unwrap();
        let cfg_b = join_vault(&folder, &code).unwrap();

        let mut a = Store::open(&root.join("a.db")).unwrap();
        let mut b = Store::open(&root.join("b.db")).unwrap();
        assert_ne!(a.device_id(), b.device_id());
        let pricing = Pricing::bundled();
        let now = now_ms();
        a.apply_records("codex", &[rec("a1", now - 1_000, 1_000)], &pricing)
            .unwrap();

        let out_a = sync_store(&mut a, &cfg_a).unwrap();
        assert_eq!(out_a.exported_records, 1);
        assert!(out_a.errors.is_empty());

        // The shared folder must not contain plaintext model/project names.
        let frame_path = std::fs::read_dir(folder.join("shards").join(a.device_id()))
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path();
        let blob = std::fs::read(&frame_path).unwrap();
        assert!(blob.starts_with(b"WTK1"));
        assert!(!blob.windows(8).any(|w| w == b"gpt-test"));
        assert!(!blob.windows(4).any(|w| w == b"repo"));

        // B imports A, then B adds its own record and exports; A imports B.
        let out_b = sync_store(&mut b, &cfg_b).unwrap();
        assert_eq!(out_b.imported_records, 1);
        assert_eq!(out_b.exported_records, 0);
        b.apply_records(
            "codex",
            &[rec("b1", now - 500, 2_000), rec("b2", now - 400, 3_000)],
            &pricing,
        )
        .unwrap();
        let out_b2 = sync_store(&mut b, &cfg_b).unwrap();
        assert_eq!(out_b2.exported_records, 2);
        let out_a2 = sync_store(&mut a, &cfg_a).unwrap();
        assert_eq!(out_a2.imported_records, 2);
        // Re-importing is a no-op.
        let out_a3 = sync_store(&mut a, &cfg_a).unwrap();
        assert_eq!(out_a3.imported_records, 0);
        assert_eq!(out_a3.exported_records, 0);

        let ra = a
            .report_query(&Query {
                days: 30,
                ..Default::default()
            })
            .unwrap();
        let rb = b
            .report_query(&Query {
                days: 30,
                ..Default::default()
            })
            .unwrap();
        // (1000+10) + (2000+10) + (3000+10) = 6030 tokens on both sides.
        assert_eq!(ra.totals.tokens, 6_030);
        assert_eq!(rb.totals.tokens, 6_030);
        assert_eq!(ra.totals.cost_micros, 4_500);
        assert_eq!(ra.devices.len(), 2);
        assert_eq!(rb.devices.len(), 2);
        assert_eq!(ra.facets.devices.len(), 2);
        assert!(ra.tools.iter().any(|t| t.name == "Read"));

        // Filtering by device narrows totals.
        let only_b = a
            .report_query(&Query {
                days: 30,
                device: Some(b.device_id().to_string()),
                agent: None,
            })
            .unwrap();
        assert_eq!(only_b.totals.tokens, 5_020);
        let only_codex = a
            .report_query(&Query {
                days: 30,
                device: None,
                agent: Some("codex".to_string()),
            })
            .unwrap();
        assert_eq!(only_codex.totals.tokens, 6_030);

        // Leaving drops imported data so a new vault starts clean.
        a.reset_sync().unwrap();
        assert_eq!(
            a.report_query(&Query {
                days: 30,
                ..Default::default()
            })
            .unwrap()
            .totals
            .tokens,
            1_010
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wrong_key_and_tampered_frames_are_rejected() {
        let root = temp_dir("tamper");
        let folder = root.join("vault");
        let (cfg_a, _) = create_vault(&folder).unwrap();
        let mut a = Store::open(&root.join("a.db")).unwrap();
        let pricing = Pricing::bundled();
        a.apply_records("codex", &[rec("a1", now_ms(), 100)], &pricing)
            .unwrap();
        sync_store(&mut a, &cfg_a).unwrap();

        // A second device joining the same vault then trying a different key.
        let (cfg_other, _) = create_vault(&root.join("other-vault")).unwrap();
        let mut thief = Store::open(&root.join("thief.db")).unwrap();
        let bad = SyncConfig {
            folder: folder.clone(),
            vault_id: cfg_a.vault_id.clone(),
            key: cfg_other.key.clone(),
            role: SyncRole::Folder,
            port: 0,
            hub_urls: Vec::new(),
            telegram_token: String::new(),
            telegram_chat: String::new(),
        };
        let out = sync_store(&mut thief, &bad).unwrap();
        assert_eq!(out.imported_records, 0);
        assert!(!out.errors.is_empty());

        // Flip one ciphertext byte in A's frame; a fresh peer must reject it.
        let frame = std::fs::read_dir(folder.join("shards").join(a.device_id()))
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path();
        let mut blob = std::fs::read(&frame).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0xff;
        std::fs::write(&frame, blob).unwrap();
        let mut peer = Store::open(&root.join("peer.db")).unwrap();
        let out = sync_store(&mut peer, &cfg_a).unwrap();
        assert_eq!(out.imported_records, 0);
        assert!(!out.errors.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hostname_is_bounded_and_never_empty() {
        let h = hostname();
        assert!(!h.is_empty());
        assert!(h.chars().count() <= 40);
    }
}
