use super::*;

pub(super) fn sync_primary_button(
    key: &'static str,
    label: &str,
    on_press: impl Fn(&mut App, &mut Tx) + 'static,
    p: &Pal,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .h(40.0)
        .px(16.0)
        .center()
        .radius(10.0)
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .fill(p.primary)
        .linear_gradient(
            PI,
            [(0.0, p.primary_hi), (0.45, p.primary), (1.0, p.primary_lo)],
        )
        .border(1.0, p.primary_hi.alpha(0.45))
        .hover_brightness(1.08)
        .press_scale(0.97)
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.5, 700.0))
                .color(p.on_primary)
                .single_line(),
        )
}

pub(super) fn sync_ghost_button(
    key: &'static str,
    label: &str,
    tone: Color,
    on_press: impl Fn(&mut App, &mut Tx) + 'static,
    p: &Pal,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .h(40.0)
        .px(14.0)
        .center()
        .radius(10.0)
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .fill(p.card)
        .border(1.0, p.border)
        .hover_fill(p.raised)
        .hover_border(p.border_hi)
        .press_scale(0.97)
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.5, 600.0))
                .color(tone)
                .single_line(),
        )
}

fn sync_status_line(s: &App, p: &Pal) -> El {
    let mut line = row().w_full().items_center().gap(8.0);
    if let Some(progress) = s.telegram_progress {
        line = line.child(
            text(progress.label())
                .font(st_caption())
                .color(p.warning)
                .wrap(),
        );
    } else if s.sync_busy {
        line = line
            .child(
                svg_icon(&ic::SYNC, 15.0)
                    .color(p.warning)
                    .looping(LoopSpec::rotation(1.1).essential(true)),
            )
            .child(
                text("Syncing encrypted shards…")
                    .font(st_caption())
                    .color(p.text_secondary)
                    .single_line(),
            );
    } else if let Some(err) = &s.sync_error {
        line = line.child(
            text(format!("Sync problem: {}", tail(err, 240)))
                .font(TextStyle::new(12.0, 500.0))
                .color(p.negative)
                .wrap(),
        );
    } else if let Some(out) = &s.sync_last {
        line = line.child(
            text(if out.telegram.is_some() {
                out.one_line()
            } else {
                format!("Last sync · {}", out.one_line())
            })
            .font(st_caption())
            .color(p.text_secondary)
            .single_line(),
        );
    }
    line
}

/// Single-line field with natural line height and breathing room around the caret.
pub(super) fn sync_field(
    key: &'static str,
    label: &str,
    placeholder: &str,
    edit: &TextEdit,
    p: &Pal,
    set: fn(&mut App) -> &mut TextEdit,
) -> El {
    let text_style = TextStyle::new(13.5, 400.0);
    text_input(edit, text_style)
        .key(key)
        .label(label.to_string())
        .single_line()
        .placeholder(placeholder.to_string(), p.text_muted.alpha(0.85))
        .placeholder_font(TextStyle::new(12.5, 400.0))
        .color(p.text)
        .caret(p.primary_hi, p.primary.alpha(0.3))
        .grow(1.0)
        .min_w(0.0)
        .px(14.0)
        .py(10.0)
        .radius(10.0)
        .fill(p.bg.alpha(0.72))
        .border(1.0, p.border)
        .on_edit(set)
}

fn sync_setup_card(s: &App, p: &Pal) -> El {
    let code_input = sync_field(
        "sync-code",
        "Pairing code",
        match s.sync_mode {
            SyncMode::Direct => "Paste the pairing code from the host computer",
            _ => "Paste the pairing code from the other computer",
        },
        &s.sync_code_input,
        p,
        |s: &mut App| &mut s.sync_code_input,
    );

    match s.sync_mode {
        SyncMode::Folder => {
            let folder_input = sync_field(
                "sync-folder",
                "Vault folder path",
                "Path to a folder your cloud drive syncs",
                &s.sync_folder,
                p,
                |s: &mut App| &mut s.sync_folder,
            );
            card("sync-setup", p.primary, p)
                .gap(10.0)
                .child(card_header(
                    "Sync through a cloud folder",
                    "Point both computers at the same folder your cloud drive already syncs — Google Drive, OneDrive, iCloud Drive, Dropbox or Syncthing. Widetok writes only encrypted files there.",
                    p,
                ))
                .child(el().h(4.0))
                .child(section_label("VAULT FOLDER PATH", p))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(folder_input)
                        .child(sync_primary_button(
                            "sync-create",
                            "Create vault",
                            |s: &mut App, _: &mut Tx| s.sync_create(),
                            p,
                        )),
                )
                .child(
                    text("On your first computer choose Create vault. You'll get a pairing code to paste on the next one.")
                        .font(st_caption())
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(el().h(2.0))
                .child(hairline(p))
                .child(el().h(2.0))
                .child(section_label("JOIN A VAULT FROM ANOTHER COMPUTER", p))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(code_input)
                        .child(sync_ghost_button(
                            "sync-join",
                            "Join vault",
                            p.primary_hi,
                            |s: &mut App, _: &mut Tx| s.sync_join(),
                            p,
                        )),
                )
                .child(
                    text("Enter the same cloud folder path on both computers, then paste the pairing code.")
                        .font(st_caption())
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(sync_status_line(s, p))
                .child(
                    row()
                        .pt(4.0)
                        .gap(4.0)
                        .flex_wrap()
                        .child(sync_ghost_button(
                            "sync-mode-toggle",
                            "Use direct sync instead",
                            p.text_secondary,
                            |s: &mut App, _: &mut Tx| {
                                s.sync_mode = SyncMode::Direct;
                                s.sync_error = None;
                            },
                            p,
                        ))
                        .child(sync_ghost_button(
                            "sync-mode-telegram",
                            "Use Telegram instead",
                            p.text_secondary,
                            |s: &mut App, _: &mut Tx| {
                                s.sync_mode = SyncMode::Telegram;
                                s.sync_error = None;
                            },
                            p,
                        )),
                )
        }
        SyncMode::Telegram => {
            let token_input = sync_field(
                "sync-telegram-token",
                "Bot token",
                "Token from @BotFather, like 123456789:AAE...",
                &s.sync_token,
                p,
                |s: &mut App| &mut s.sync_token,
            );
            let chat_input = sync_field(
                "sync-telegram-chat",
                "Channel message link or ID",
                "https://t.me/c/1234567890/1 or -1001234567890",
                &s.sync_chat,
                p,
                |s: &mut App| &mut s.sync_chat,
            );
            card("sync-setup", p.primary, p)
                .gap(10.0)
                .child(card_header(
                    "Sync through Telegram",
                    "Set up one private channel for your computers. Widetok sends encrypted usage files there.",
                    p,
                ))
                .child(section_label("1   CREATE A BOT", p))
                .child(text("Open @BotFather in Telegram and send /newbot. Choose a name and a username ending in bot. Copy the token BotFather sends you.")
                    .font(st_caption()).color(p.text_secondary).wrap())
                .child(token_input)
                .child(section_label("2   ADD THE BOT TO A PRIVATE CHANNEL", p))
                .child(text("Choose New Channel, then Private. In Manage Channel → Administrators → Add Admin, search for your bot’s @username. Allow Post Messages and Edit Messages so it can pin and update the file index.")
                    .font(st_caption()).color(p.text_secondary).wrap())
                .child(section_label("3   COPY A MESSAGE LINK", p))
                .child(text("Post a test message and leave it unpinned. Right-click the message and choose Copy Message Link. Paste the full t.me/c/ link below. Widetok extracts the channel ID.")
                    .font(st_caption()).color(p.text_secondary).wrap())
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .flex_wrap()
                        .child(chat_input)
                        .child(sync_primary_button(
                            "sync-telegram-create",
                            "Connect Telegram",
                            |s: &mut App, _: &mut Tx| s.sync_telegram_create(),
                            p,
                        )),
                )
                .child(sync_status_line(s, p).key("telegram-status"))
                .child(
                    text("Keep Widetok open for the first upload. The Sync tab shows the estimated time left.")
                        .font(st_caption())
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(el().h(2.0))
                .child(hairline(p))
                .child(el().h(2.0))
                .child(section_label("ON YOUR OTHER COMPUTER", p))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(code_input)
                        .child(sync_ghost_button(
                            "sync-telegram-join",
                            "Join with code",
                            p.primary_hi,
                            |s: &mut App, _: &mut Tx| s.sync_telegram_join(),
                            p,
                        )),
                )
                .child(
                    text("Copy the pairing code from the first computer’s Sync tab. Keep it private. It includes the bot token and vault key.")
                        .font(st_caption())
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(
                    row().pt(4.0).gap(4.0).flex_wrap().child(sync_ghost_button(
                        "sync-mode-toggle",
                        "Use direct sync instead",
                        p.text_secondary,
                        |s: &mut App, _: &mut Tx| {
                            s.sync_mode = SyncMode::Direct;
                            s.sync_error = None;
                        },
                        p,
                    )),
                )
        }
        SyncMode::Direct => card("sync-setup", p.primary, p)
            .gap(10.0)
            .child(card_header(
                "Share usage across your computers",
                "No cloud drive needed. Host the vault on your main computer, then paste its pairing code on the other one. Works over the same Wi-Fi, or over Tailscale when you're away from home.",
                p,
            ))
            .child(el().h(4.0))
            .child(section_label("THIS IS MY MAIN COMPUTER", p))
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .flex_wrap()
                    .child(sync_primary_button(
                        "sync-host",
                        "Host vault on this computer",
                        |s: &mut App, _: &mut Tx| s.sync_host(),
                        p,
                    ))
                    .child(
                        text("Stays online while Widetok is open. You'll get a pairing code to paste on the other computer.")
                            .font(st_caption())
                            .color(p.text_muted)
                            .grow(1.0)
                            .min_w(180.0)
                            .wrap(),
                    ),
            )
            .child(el().h(2.0))
            .child(hairline(p))
            .child(el().h(2.0))
            .child(section_label("JOIN A COMPUTER THAT IS HOSTING", p))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .child(code_input)
                    .child(sync_ghost_button(
                        "sync-direct-join",
                        "Join host",
                        p.primary_hi,
                        |s: &mut App, _: &mut Tx| s.sync_join_direct(),
                        p,
                    )),
            )
            .child(
                text("Paste the pairing code from the host computer. Sync runs automatically every few seconds while both Widetok apps are open.")
                    .font(st_caption())
                    .color(p.text_muted)
                    .wrap(),
            )
            .child(sync_status_line(s, p))
            .child(
                row()
                    .pt(4.0)
                    .gap(4.0)
                    .flex_wrap()
                    .child(sync_ghost_button(
                        "sync-mode-telegram",
                        "Use Telegram instead",
                        p.text_secondary,
                        |s: &mut App, _: &mut Tx| {
                            s.sync_mode = SyncMode::Telegram;
                            s.sync_error = None;
                        },
                        p,
                    ))
                    .child(sync_ghost_button(
                        "sync-mode-toggle",
                        "Use a cloud folder instead",
                        p.text_secondary,
                        |s: &mut App, _: &mut Tx| {
                            s.sync_mode = SyncMode::Folder;
                            s.sync_error = None;
                        },
                        p,
                    )),
            ),
    }
}

/// Break a long pairing code into display lines; parsers ignore whitespace.
fn break_code(code: &str) -> String {
    let mut out = String::with_capacity(code.len() + code.len() / 64 + 1);
    for (i, ch) in code.chars().enumerate() {
        if i > 0 && i % 64 == 0 {
            out.push('\n');
        }
        out.push(ch);
    }
    out
}

fn sync_connected_card(s: &App, cfg: &SyncConfig, p: &Pal) -> El {
    let report = s.report_current();
    let local_name = report
        .and_then(|r| r.facets.devices.iter().find(|d| d.is_local))
        .map(|d| d.name.clone())
        .unwrap_or_else(wt_store::hostname);
    let code = sync::connect_code(cfg).unwrap_or_default();
    let copy_code = code.clone();
    let shown_code = break_code(&code);
    let short_id: String = cfg.vault_id.chars().take(8).collect();
    let direct = matches!(cfg.role, SyncRole::Host | SyncRole::Client);
    let telegram = cfg.role == SyncRole::Telegram;
    let (title, subtitle) = match cfg.role {
        SyncRole::Host => (
            "Hosting this vault",
            "Keep Widetok open on this computer. Other computers join with the pairing code below over the same Wi-Fi or Tailscale.",
        ),
        SyncRole::Client => (
            "Connected to host",
            "Usage syncs automatically every few seconds while the host computer is on and Widetok is open there.",
        ),
        SyncRole::Folder => (
            "Vault connected",
            "Usage from every device on this vault is merged into this app after each sync.",
        ),
        SyncRole::Telegram => (
            "Telegram sync",
            "Keep Widetok open during the first upload. After that, Widetok checks for changes every 15 seconds while idle.",
        ),
    };
    let mut c = card("sync-connected", p.positive, p)
        .gap(12.0)
        .child(card_header(title, subtitle, p))
        .child(
            row()
                .w_full()
                .gap(28.0)
                .flex_wrap()
                .child(
                    col()
                        .gap(3.0)
                        .child(
                            text("Local device")
                                .font(st_caption())
                                .color(p.text_secondary),
                        )
                        .child(
                            text(local_name)
                                .font(TextStyle::new(13.0, 600.0))
                                .color(p.text)
                                .single_line(),
                        ),
                )
                .child(
                    col().gap(3.0).child(section_label("VAULT ID", p)).child(
                        text(short_id)
                            .font(st_mono(12.0, 500.0))
                            .color(p.text_secondary)
                            .single_line(),
                    ),
                )
                .child(
                    col().gap(3.0).child(section_label("MODE", p)).child(
                        text(match cfg.role {
                            SyncRole::Host => "Direct · this computer hosts",
                            SyncRole::Client => "Direct · joins a host",
                            SyncRole::Folder => "Cloud folder",
                            SyncRole::Telegram => "Telegram channel",
                        })
                        .font(TextStyle::new(13.0, 600.0))
                        .color(p.text)
                        .single_line(),
                    ),
                ),
        )
        .child(if direct {
            col()
                .w_full()
                .gap(3.0)
                .child(section_label("HOST ADDRESSES", p))
                .child(
                    text(cfg.hub_urls.join("\n"))
                        .font(st_mono(12.0, 500.0))
                        .color(p.text_secondary)
                        .wrap()
                        .selectable(true),
                )
        } else if telegram {
            col()
                .w_full()
                .gap(3.0)
                .child(section_label("TELEGRAM CHANNEL", p))
                .child(
                    text(cfg.telegram_chat.clone())
                        .font(st_mono(12.0, 500.0))
                        .color(p.text_secondary)
                        .wrap()
                        .selectable(true),
                )
        } else {
            col()
                .w_full()
                .gap(3.0)
                .child(section_label("VAULT FOLDER", p))
                .child(
                    text(cfg.folder.display().to_string())
                        .font(st_mono(12.0, 500.0))
                        .color(p.text_secondary)
                        .wrap()
                        .selectable(true),
                )
        })
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .flex_wrap()
                .child(sync_primary_button(
                    "sync-now",
                    "Sync now",
                    |s: &mut App, _: &mut Tx| s.sync_run(),
                    p,
                ))
                .child(if cfg.role != SyncRole::Client {
                    sync_ghost_button(
                        "sync-toggle-code",
                        if s.show_code {
                            "Hide pairing code"
                        } else {
                            "Show pairing code"
                        },
                        p.primary_hi,
                        |s: &mut App, _: &mut Tx| s.show_code = !s.show_code,
                        p,
                    )
                } else {
                    el()
                })
                .child(sync_ghost_button(
                    "sync-leave",
                    "Leave vault",
                    p.negative,
                    |s: &mut App, _: &mut Tx| s.sync_leave(),
                    p,
                )),
        );
    c = c.child(sync_status_line(s, p));
    if s.show_code && !code.is_empty() && cfg.role != SyncRole::Client {
        c = c.child(
            col()
                .w_full()
                .gap(8.0)
                .padding(14.0)
                .radius(12.0)
                .fill(p.bg.alpha(0.7))
                .border(1.0, p.border)
                .child(section_label("PAIRING CODE", p))
                .child(
                    text(if direct {
                        "On your other computer open Sync → Join a computer that is hosting and paste this code. Anyone with this code can read this vault, so keep it between your devices."
                    } else if telegram {
                        "On your other computer open Sync → Use Telegram instead → Join with code and paste this. It includes the bot and channel, so keep it between your devices."
                    } else {
                        "Paste this on your other computer under Sync → Join vault. Anyone with this code can read this vault, so keep it between your devices."
                    })
                        .font(st_caption())
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .items_center()
                        .child(
                            text(shown_code)
                                .key("sync-code-value")
                                .font(st_mono(11.5, 500.0))
                                .color(p.text)
                                .grow(1.0)
                                .min_w(0.0)
                                .wrap()
                                .selectable(true),
                        )
                        .child(sync_ghost_button(
                            "sync-copy-code",
                            "Copy",
                            p.primary_hi,
                            move |_: &mut App, tx: &mut Tx| tx.copy(copy_code.clone()),
                            p,
                        )),
                ),
        );
    }
    if let Some(out) = &s.sync_last {
        for err in out.errors.iter().take(4) {
            c = c.child(
                text(format!("· {}", tail(err, 200)))
                    .font(st_caption())
                    .color(p.negative)
                    .wrap(),
            );
        }
    }
    c
}

fn sync_devices_card(report: Option<&Report>, p: &Pal) -> El {
    let mut c = card("sync-devices", p.positive, p)
        .gap(10.0)
        .child(card_header(
            "Devices on this vault",
            "Your profile and Showcase sync with usage. Each computer needs the updated app.",
            p,
        ));
    let devices: &[DeviceInfo] = report.map(|r| r.facets.devices.as_slice()).unwrap_or(&[]);
    if devices.len() <= 1 && !devices.iter().any(|d| !d.is_local) {
        return c.child(empty_note(
            "No other computer has synced yet. Install Widetok on your other computer, join this vault with the pairing code, and its usage shows up here within a few seconds.",
            p,
        ));
    }
    for (i, d) in devices.iter().enumerate() {
        if i > 0 {
            c = c.child(hairline(p));
        }
        let tint = if d.is_local {
            p.primary
        } else {
            [p.positive, p.violet, p.cyan, p.warning][i % 4]
        };
        let usage = report.and_then(|r| r.devices.iter().find(|u| u.device_id == d.device_id));
        let seen = if d.is_local {
            "Local".to_string()
        } else {
            format!("Last synced {}", fmt_when(d.last_seen_ms))
        };
        c = c.child(
            row()
                .w_full()
                .py(4.0)
                .gap(12.0)
                .items_center()
                .child(icon_tile(&ic::DEVICES, tint, 30.0))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            row()
                                .items_center()
                                .gap(7.0)
                                .child(
                                    text(d.name.clone())
                                        .font(st_name())
                                        .color(p.text)
                                        .single_line(),
                                )
                                .child(pill(&d.platform, tint)),
                        )
                        .child(
                            text(seen)
                                .font(TextStyle::new(10.5, 400.0))
                                .color(p.text_muted)
                                .single_line(),
                        ),
                )
                .child(
                    col()
                        .items_end()
                        .gap(2.0)
                        .child(
                            text(
                                usage
                                    .map(|u| fmt_tokens(u.tokens))
                                    .unwrap_or_else(|| "—".to_string()),
                            )
                            .font(st_num())
                            .color(p.text)
                            .single_line(),
                        )
                        .child(
                            text(usage.map(|u| fmt_usd(u.cost_micros)).unwrap_or_default())
                                .font(st_mono(10.5, 500.0))
                                .color(p.text_muted)
                                .single_line(),
                        ),
                ),
        );
    }
    c
}

pub(super) fn sync_tab(s: &App, p: &Pal) -> El {
    let report = s.report_current();
    let device_count = report.map(|r| r.facets.devices.len()).unwrap_or(0);
    let (stat, label) = if s.sync.is_some() {
        (device_count.to_string(), "devices on this vault")
    } else {
        ("Off".to_string(), "sync not configured")
    };
    let mut page = col().key("tab-sync").w_full().gap(16.0).child(tab_hero(
        "Sync",
        "End-to-end encrypted usage across your computers",
        &ic::SYNC,
        p.primary,
        &stat,
        label,
        p,
    ));
    match &s.sync {
        None => {
            let mode = match s.sync_mode {
                SyncMode::Direct => "setup-direct",
                SyncMode::Folder => "setup-folder",
                SyncMode::Telegram => "setup-telegram",
            };
            page = page.child(col().key(mode).w_full().child(sync_setup_card(s, p)));
        }
        Some(cfg) => {
            page = page
                .child(sync_connected_card(s, cfg, p))
                .child(sync_devices_card(report, p));
        }
    }
    page
}
