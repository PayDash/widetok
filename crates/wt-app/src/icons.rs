//! Static SVG glyphs drawn with `rune::icon` and tinted with `.color()`.

use rune::Icon;

pub static PROFILE: Icon = Icon {
    name: "wt-profile",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0" stroke-linecap="round"/></g>"#,
};

pub static GRID: Icon = Icon {
    name: "wt-grid",
    view: 24.0,
    body: r#"<rect x="3" y="3" width="7.5" height="7.5" rx="2.2" fill="currentColor"/><rect x="13.5" y="3" width="7.5" height="7.5" rx="2.2" fill="currentColor" fill-opacity="0.55"/><rect x="3" y="13.5" width="7.5" height="7.5" rx="2.2" fill="currentColor" fill-opacity="0.55"/><rect x="13.5" y="13.5" width="7.5" height="7.5" rx="2.2" fill="currentColor"/>"#,
};

pub static AGENTS: Icon = Icon {
    name: "wt-agents",
    view: 24.0,
    body: r#"<rect x="4" y="7" width="16" height="12" rx="4" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="9" cy="13" r="1.6" fill="currentColor"/><circle cx="15" cy="13" r="1.6" fill="currentColor"/><path d="M12 7V4.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><circle cx="12" cy="3.6" r="1.4" fill="currentColor"/>"#,
};

pub static MODELS: Icon = Icon {
    name: "wt-models",
    view: 24.0,
    body: r#"<path d="M12 3 3 8l9 5 9-5-9-5Z" fill="currentColor"/><path d="m3 12.2 9 5 9-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="m3 16.2 9 5 9-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" stroke-opacity="0.55"/>"#,
};

pub static PROJECTS: Icon = Icon {
    name: "wt-projects",
    view: 24.0,
    body: r#"<path d="M3 7.5A2.5 2.5 0 0 1 5.5 5h3.7l2 2.2h7.3A2.5 2.5 0 0 1 21 9.7v7.8A2.5 2.5 0 0 1 18.5 20h-13A2.5 2.5 0 0 1 3 17.5Z" fill="currentColor"/>"#,
};

pub static TOOLS: Icon = Icon {
    name: "wt-tools",
    view: 24.0,
    body: r#"<rect x="3" y="4" width="18" height="16" rx="3.5" fill="none" stroke="currentColor" stroke-width="2"/><path d="m7.2 9.2 3 2.8-3 2.8M12.6 15h4.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SESSIONS: Icon = Icon {
    name: "wt-sessions",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="8.6" fill="none" stroke="currentColor" stroke-width="2"/><path d="M12 7.2V12l3.4 2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SCAN: Icon = Icon {
    name: "wt-scan",
    view: 24.0,
    body: r#"<path d="M19.6 12a7.6 7.6 0 1 1-2.2-5.4" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/><path d="M19.8 4.4v4.4h-4.4" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PANEL: Icon = Icon {
    name: "wt-panel",
    view: 24.0,
    body: r#"<rect x="3" y="4" width="18" height="16" rx="3.5" fill="none" stroke="currentColor" stroke-width="2"/><path d="M9.4 4v16" fill="none" stroke="currentColor" stroke-width="2"/><path d="M5.4 9.5h1.6M5.4 13h1.6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

/// Lightning-style "energy spent" mark for token totals.
pub static TOKENS: Icon = Icon {
    name: "wt-tokens",
    view: 24.0,
    body: r#"<path d="M13.2 2.5 4.6 13.6a.6.6 0 0 0 .5 1h5.1l-.9 6.9 8.6-11.1a.6.6 0 0 0-.5-1h-5.1Z" fill="currentColor"/>"#,
};

pub static CACHE: Icon = Icon {
    name: "wt-cache",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2"><ellipse cx="12" cy="6" rx="8" ry="3.5"/><path d="M4 6v12c0 4.6 16 4.6 16 0V6M4 12c0 4.6 16 4.6 16 0"/></g>"#,
};

pub static COST: Icon = Icon {
    name: "wt-cost",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="8.8" fill="none" stroke="currentColor" stroke-width="2"/><path d="M12 6.4v11.2M15 9.3c-.6-.9-1.7-1.4-3-1.4-1.8 0-3 .9-3 2.1 0 2.8 6 1.6 6 4.4 0 1.3-1.2 2.2-3 2.2-1.4 0-2.6-.6-3.2-1.6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

pub static CALLS: Icon = Icon {
    name: "wt-calls",
    view: 24.0,
    body: r#"<path d="M2.8 12.4h4.1l2.5-7.2 5 13.6 2.5-6.4h4.3" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static DAYS: Icon = Icon {
    name: "wt-days",
    view: 24.0,
    body: r#"<rect x="3" y="5" width="18" height="16" rx="3.5" fill="none" stroke="currentColor" stroke-width="2"/><path d="M3.4 10h17.2M8 3v4M16 3v4" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><circle cx="12" cy="15" r="1.7" fill="currentColor"/>"#,
};

pub static DEVICES: Icon = Icon {
    name: "wt-devices",
    view: 24.0,
    body: r#"<rect x="2.5" y="4.5" width="13" height="9.5" rx="2" fill="none" stroke="currentColor" stroke-width="2"/><path d="M6 18.5h6M9 14v4.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><rect x="16.5" y="8.5" width="5" height="10" rx="1.6" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="19" cy="16" r="0.7" fill="currentColor"/>"#,
};

pub static SYNC: Icon = Icon {
    name: "wt-sync",
    view: 24.0,
    body: r#"<path d="M4 11.5A8 8 0 0 1 18.2 6l1.8 2M20 3.8V8h-4.2M20 12.5A8 8 0 0 1 5.8 18l-1.8-2M4 20.2V16h4.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static HOURGLASS: Icon = Icon {
    name: "wt-hourglass",
    view: 24.0,
    body: r#"<path d="M5.5 3h13M5.5 21h13M7 3c0 4.8 4.2 6 5 9-0.8 3-5 4.2-5 9M17 3c0 4.8-4.2 6-5 9 .8 3 5 4.2 5 9" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CHECK: Icon = Icon {
    name: "wt-check",
    view: 24.0,
    body: r#"<path d="m5 12.5 4.4 4.4L19 7" fill="none" stroke="currentColor" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static CHEVRON_RIGHT: Icon = Icon {
    name: "wt-chevron-right",
    view: 24.0,
    body: r#"<path d="m9 5.5 6.5 6.5L9 18.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PALETTE: Icon = Icon {
    name: "wt-palette",
    view: 24.0,
    body: r#"<path d="M12 3a9 9 0 1 0 0 18c1.4 0 2.2-.9 2.2-1.9 0-1.4-1-1.9-1-2.9 0-.9.8-1.4 1.8-1.4H17a4 4 0 0 0 4-4c0-4.2-4-7.8-9-7.8Z" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/><circle cx="7.6" cy="11.2" r="1.3" fill="currentColor"/><circle cx="10.6" cy="7.6" r="1.3" fill="currentColor"/><circle cx="15" cy="8" r="1.3" fill="currentColor"/>"#,
};

pub static PLUG: Icon = Icon {
    name: "wt-plug",
    view: 24.0,
    body: r#"<path d="M9 3v4M15 3v4M7 7h10v4a5 5 0 0 1-10 0ZM12 16v5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SKILL: Icon = Icon {
    name: "wt-skill",
    view: 24.0,
    body: r#"<path d="m12 2.8 2.6 5.6 6.1.8-4.5 4.3 1.1 6.1L12 16.7l-5.3 2.9 1.1-6.1-4.5-4.3 6.1-.8Z" fill="currentColor"/>"#,
};

pub static SHELL: Icon = Icon {
    name: "wt-shell",
    view: 24.0,
    body: r#"<path d="m5 7 5 5-5 5M12.5 17H19" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SUBAGENT: Icon = Icon {
    name: "wt-subagent",
    view: 24.0,
    body: r#"<circle cx="6" cy="12" r="2.2" fill="currentColor"/><circle cx="17.5" cy="6" r="2.2" fill="currentColor"/><circle cx="17.5" cy="18" r="2.2" fill="currentColor"/><path d="M8 11 15.6 6.8M8 13l7.6 4.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#,
};

pub static TOOL: Icon = Icon {
    name: "wt-tool",
    view: 24.0,
    body: r#"<path d="M14.5 6.5a4 4 0 0 0 5 5l-9.2 9.2a2.1 2.1 0 0 1-3-3l9.2-9.2a4 4 0 0 0-2-2Z" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/>"#,
};
