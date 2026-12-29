//! Shared data model: usage records, tool attribution kinds, project keys, pricing.

pub mod pricing;

pub use pricing::Pricing;

/// Micro-USD per dollar.
pub const MICROS: i64 = 1_000_000;

/// 16-byte blake3 digest rendered as 32 hex chars. Deterministic, so re-ingesting
/// the same event is always an idempotent insert.
pub fn record_id(parts: &[&str]) -> String {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update(&[0]);
    }
    h.finalize().to_hex()[..32].to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Tool,
    Mcp,
    Skill,
    Shell,
    Subagent,
}

impl ToolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolKind::Tool => "tool",
            ToolKind::Mcp => "mcp",
            ToolKind::Skill => "skill",
            ToolKind::Shell => "shell",
            ToolKind::Subagent => "subagent",
        }
    }
}

/// A tool invocation attributed to a turn. Names only: never arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUse {
    pub kind: ToolKind,
    /// Display name, e.g. `create_issue`, `git`, `pdfs`.
    pub name: String,
    /// MCP server name, when `kind == Mcp`.
    pub server: Option<String>,
}

impl ToolUse {
    pub fn new(kind: ToolKind, name: impl Into<String>) -> Self {
        ToolUse {
            kind,
            name: name.into(),
            server: None,
        }
    }

    /// Classifies an agent-native tool name. Handles Claude/OpenCode style
    /// `mcp__server__tool` and Claude's `Skill`/`Task`/`Bash` tools.
    pub fn classify(name: &str, arg: Option<&str>) -> ToolUse {
        if let Some(rest) = name.strip_prefix("mcp__") {
            let (server, tool) = rest.split_once("__").unwrap_or((rest, ""));
            return ToolUse {
                kind: ToolKind::Mcp,
                name: tool.to_string(),
                server: Some(server.to_string()),
            };
        }
        match name {
            "Skill" | "skill" => ToolUse::new(
                ToolKind::Skill,
                arg.map(str::trim)
                    .filter(|name| {
                        !name.is_empty() && name.len() <= 120 && !name.chars().any(char::is_control)
                    })
                    .unwrap_or("unknown"),
            ),
            "Task" | "Agent" => ToolUse::new(ToolKind::Subagent, arg.unwrap_or("agent")),
            "Bash" | "bash" | "shell" => ToolUse::new(
                ToolKind::Shell,
                arg.and_then(first_word).unwrap_or("shell").to_string(),
            ),
            other => ToolUse::new(ToolKind::Tool, other),
        }
    }

    /// Folds duplicate tool calls inside one turn into counts.
    pub fn dedupe(tools: Vec<ToolUse>) -> Vec<(ToolUse, u32)> {
        let mut out: Vec<(ToolUse, u32)> = Vec::new();
        for t in tools {
            if let Some(slot) = out.iter_mut().find(|(k, _)| *k == t) {
                slot.1 += 1;
            } else {
                out.push((t, 1));
            }
        }
        out
    }
}

/// First executable token of a shell command line.
pub fn first_word(cmd: &str) -> Option<&str> {
    cmd.split_whitespace()
        .find(|w| !w.contains('=') || w.starts_with('='))
}

/// Normalizes a working directory into a stable cross-device project id plus a
/// local display label (last path segment).
pub fn project_key(path: &str) -> Option<(String, String)> {
    let norm = path.trim().replace('\\', "/");
    let trimmed = norm.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let lowered = trimmed.to_ascii_lowercase();
    // Display label keeps the folder's original casing; the id stays case-insensitive.
    let label = trimmed.rsplit('/').next().unwrap_or(trimmed).to_string();
    Some((record_id(&["project", &lowered]), label))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRecord {
    pub id: String,
    pub agent: &'static str,
    pub session_id: String,
    pub turn_key: String,
    pub ts_ms: i64,
    /// Raw working directory or project path. Hashed by the store before persisting.
    pub project_path: Option<String>,
    pub model_raw: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    /// Cost the agent reported itself, when it did.
    pub reported_cost_micros: Option<i64>,
    pub tools: Vec<ToolUse>,
}

impl UsageRecord {
    pub fn total_tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

pub fn canonical_model(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

pub fn usd_micros_to_millis(micros: i64) -> f64 {
    micros as f64 / MICROS as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_id_is_stable_and_short() {
        let a = record_id(&["codex", "s1", "r1"]);
        let b = record_id(&["codex", "s1", "r1"]);
        let c = record_id(&["codex", "s1", "r2"]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn mcp_names_split_server_and_tool() {
        let t = ToolUse::classify("mcp__github__create_issue", None);
        assert_eq!(t.kind, ToolKind::Mcp);
        assert_eq!(t.server.as_deref(), Some("github"));
        assert_eq!(t.name, "create_issue");
    }

    #[test]
    fn skill_and_shell_get_their_own_kinds() {
        assert_eq!(
            ToolUse::classify("Skill", Some("pdfs")).kind,
            ToolKind::Skill
        );
        let sh = ToolUse::classify("Bash", Some("cargo test --workspace"));
        assert_eq!(sh.kind, ToolKind::Shell);
        assert_eq!(sh.name, "cargo");
    }

    #[test]
    fn project_key_normalizes_slashes_and_case() {
        let a = project_key("C:\\Users\\Me\\Repo\\").unwrap();
        let b = project_key("c:/users/me/repo").unwrap();
        assert_eq!(a.0, b.0);
        assert_eq!(a.1, "Repo");
        assert_eq!(b.1, "repo");
    }

    #[test]
    fn dedupe_folds_repeats() {
        let v = vec![
            ToolUse::classify("Read", None),
            ToolUse::classify("Read", None),
            ToolUse::classify("Bash", Some("ls -la")),
        ];
        let d = ToolUse::dedupe(v);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].1, 2);
        assert_eq!(d[1].0.name, "ls");
        assert_eq!(d[1].1, 1);
    }
}
