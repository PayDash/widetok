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
                text(if s.sync.is_none() && s.sync_mode == SyncMode::Direct {
                    "Connecting…"
                } else {
                    "Syncing encrypted data…"
                })
                .font(st_caption())
                .color(p.text_secondary)
                .single_line(),
            );
    } else if let Some(err) = &s.sync_error {
        line = line.child(
            text(tail(err, 320))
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

const BOT_GUIDE: &str = "Open @BotFather and send /newbot. Choose a display name, then a unique username ending in bot. Copy the entire token from the reply, including the colon. If you already have a bot, use its token here.";
const CHANNEL_GUIDE: &str = "In Telegram, choose New Channel, give it a name and select Private. Open the channel name → Edit or Manage Channel → Administrators → Add Admin. Search for the bot’s @username. Enable Post Messages and Edit Messages, then save. Leave the channel without any pinned messages.";
const LINK_GUIDE: &str = "Post a short message in the channel. Right-click it on desktop or press and hold on mobile, then choose Copy Message Link. Paste the full link into Widetok. It finds the ID for you.";
const PAIR_GUIDE: &str = "After connecting, choose Show pairing code → Copy. On the other computer open Sync → Use Telegram instead. Paste the code at the top and choose Join with code. Keep both apps open for the first transfer and check Devices for both computers.";

fn sync_setup_card(s: &App, p: &Pal) -> El {
    let code_input = sync_field(
        "sync-code",
        "Pairing code",
        match s.sync_mode {
            SyncMode::Direct => "8-digit code from your other computer",
            _ => "Paste the pairing code from the other computer",
        },
        &s.sync_code_input,
        p,
        |s: &mut App| &mut s.sync_code_input,
    )
    .secure()
    .on_submit(|s: &mut App, _| match s.sync_mode {
        SyncMode::Direct => s.sync_join_direct(),
        SyncMode::Telegram => s.sync_telegram_join(),
    });

    match s.sync_mode {
        SyncMode::Telegram => {
            let token_input = sync_field(
                "sync-telegram-token", "Bot token", "Paste the token from @BotFather",
                &s.sync_token, p, |s| &mut s.sync_token,
            ).secure();
            let chat_input = sync_field(
                "sync-telegram-chat", "Channel message link or ID",
                "https://t.me/c/1234567890/2 or -1001234567890",
                &s.sync_chat, p, |s| &mut s.sync_chat,
            );
            let hint = if s.sync_chat.text.trim().is_empty() {
                "Copy a post link from inside the channel. Invite links starting with t.me/+ won’t work.".into()
            } else {
                match sync::telegram_channel_id(&s.sync_chat.text) {
                    Ok(id) => format!("Channel ID  {id}"),
                    Err(e) => e,
                }
            };
            card("sync-setup", p.primary, p)
                .gap(10.0)
                .child(row().w_full().items_center().gap(10.0)
                    .child(card_header("Sync through Telegram", "One private channel for encrypted usage, profile and Showcase updates.", p).grow(1.0))
                    .child(sync_ghost_button("sync-mode-toggle", "Use direct sync instead", p.text_secondary, |s, _| {
                        s.sync_mode = SyncMode::Direct;
                        s.sync_error = None;
                    }, p)))
                .child(section_label("ALREADY CONNECTED ON ANOTHER COMPUTER?", p))
                .child(empty_note("On the connected computer, choose Sync → Show pairing code → Copy. Paste it here. You only need to set up the bot once.", p))
                .child(row().w_full().gap(8.0).items_center()
                    .child(code_input)
                    .child(sync_ghost_button("sync-telegram-join", "Join with code", p.primary_hi, |s, _| s.sync_telegram_join(), p)))
                .child(if s.sync_token.text.is_empty() && s.sync_chat.text.is_empty() {
                    sync_status_line(s, p).key("join-status")
                } else { el() })
                .child(hairline(p))
                .child(card_header("Set up your first computer", "Keep the token and pairing code private. Both grant access to your bot.", p))
                .child(section_label("1   CREATE YOUR BOT", p))
                .child(empty_note(BOT_GUIDE, p))
                .child(row().w_full().gap(8.0).items_center()
                    .child(sync_ghost_button("sync-botfather", "Open @BotFather", p.primary_hi, |s, tx| {
                        if tx.open_url("https://t.me/BotFather").is_err() {
                            s.sync_error = Some("Search for @BotFather in Telegram.".into());
                        }
                    }, p))
                    .child(token_input))
                .child(section_label("2   CREATE A PRIVATE CHANNEL", p))
                .child(empty_note(CHANNEL_GUIDE, p))
                .child(section_label("3   COPY A MESSAGE LINK", p))
                .child(empty_note(LINK_GUIDE, p))
                .child(row().w_full().gap(8.0).items_center()
                    .child(chat_input)
                    .child(sync_primary_button("sync-telegram-create", "Connect Telegram", |s, _| s.sync_telegram_create(), p)))
                .child(empty_note(&hint, p))
                .child(if !s.sync_token.text.is_empty() || !s.sync_chat.text.is_empty() {
                    sync_status_line(s, p).key("telegram-status")
                } else { el() })
                .child(section_label("4   PAIR YOUR OTHER COMPUTER", p))
                .child(empty_note(PAIR_GUIDE, p))
        }
        SyncMode::Direct => card("sync-setup", p.primary, p)
            .gap(10.0)
            .child(card_header(
                "Pair on your local network",
                "Connect both computers to the same Wi-Fi or Ethernet network and open Widetok on each.",
                p,
            ))
            .child(el().h(4.0))
            .child(section_label("FIRST COMPUTER", p))
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .flex_wrap()
                    .child(sync_primary_button(
                        "sync-host",
                        "Start local sync",
                        |s: &mut App, _: &mut Tx| s.sync_host(),
                        p,
                    ))
                    .child(
                        text("Start on the computer you keep online. Widetok will show an eight-digit code.")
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
            .child(section_label("SECOND COMPUTER", p))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .child(code_input)
                    .child(sync_ghost_button(
                        "sync-direct-join",
                        "Pair",
                        p.primary_hi,
                        |s: &mut App, _: &mut Tx| s.sync_join_direct(),
                        p,
                    )),
            )
            .child(
                text("Enter the code from the first computer. If prompted, allow local network access on both devices.")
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
    let code = if s.show_code {
        sync::connect_code(cfg).unwrap_or_default()
    } else {
        String::new()
    };
    let copy_code = code.clone();
    let shown_code = break_code(&code);
    let short_id: String = cfg.vault_id.chars().take(8).collect();
    let direct = matches!(cfg.role, SyncRole::Host | SyncRole::Client);
    let (title, subtitle) = match cfg.role {
        SyncRole::Host => (
            "Local sync · Host",
            "Keep Widetok open here so your other computers can sync on the local network.",
        ),
        SyncRole::Client => (
            "Local sync · Connected",
            "Widetok checks for changes every 15 seconds while both computers are online.",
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
                            SyncRole::Telegram => "Telegram channel",
                        })
                        .font(TextStyle::new(13.0, 600.0))
                        .color(p.text)
                        .single_line(),
                    ),
                ),
        )
        .child(if direct {
            el()
        } else {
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
                .child(if cfg.role == SyncRole::Host {
                    sync_ghost_button(
                        "sync-pair",
                        if s.pair_code.is_some() {
                            "Cancel pairing"
                        } else {
                            "Pair a computer"
                        },
                        p.primary_hi,
                        |s, _| s.pair(s.pair_code.is_none()),
                        p,
                    )
                } else {
                    el()
                })
                .child(if cfg.role != SyncRole::Client {
                    sync_ghost_button(
                        "sync-toggle-code",
                        if s.show_code {
                            "Hide pairing code"
                        } else if direct {
                            "Use long code"
                        } else {
                            "Show pairing code"
                        },
                        p.text_secondary,
                        |s, _| {
                            if s.pair_code.is_some() {
                                s.pair(false);
                            }
                            s.show_code = !s.show_code;
                        },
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
    if let Some(pin) = &s.pair_code {
        c = c.child(
            col().w_full().gap(8.0).padding(18.0).radius(12.0)
                .fill(p.bg.alpha(0.65)).border(1.0, p.primary.alpha(0.4))
                .child(section_label("PAIRING CODE", p))
                .child(text(format!("{} {}", &pin[..4], &pin[4..]))
                    .key("sync-short-code").font(st_mono(32.0, 700.0)).color(p.primary_hi).single_line())
                .child(text("On your other computer, open Sync, enter this code and choose Pair. It works once and expires in five minutes.")
                    .font(st_name()).color(p.text_secondary).wrap())
        );
    }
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
                        "Paste this code in Sync on the other computer. It contains the vault key and stays valid, so keep it private."
                    } else {
                        "On your other computer open Sync → Use Telegram instead. Paste this code under Join with code. It contains the bot token and vault key. Keep it private."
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
            "Your other computers will appear here after their first sync.",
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

fn telegram_help(s: &App, p: &Pal) -> El {
    let mut help = card("telegram-help", p.primary, p).child(
        row()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                text(if s.sync.is_some() {
                    "Telegram setup and troubleshooting"
                } else {
                    "Telegram troubleshooting"
                })
                .font(st_card_title())
                .color(p.text),
            )
            .child(sync_ghost_button(
                "telegram-help-toggle",
                if s.telegram_help { "Hide" } else { "Show help" },
                p.text,
                |s, _| s.telegram_help = !s.telegram_help,
                p,
            )),
    );
    if s.telegram_help {
        if s.sync.is_some() {
            help = help
                .child(card_header("Create your bot", BOT_GUIDE, p))
                .child(card_header("Create a private channel", CHANNEL_GUIDE, p))
                .child(card_header("Copy a post link and connect", LINK_GUIDE, p))
                .child(card_header("Pair another computer", PAIR_GUIDE, p))
                .child(hairline(p));
        }
        for (title, body) in [
            (
                "Missing token",
                "In @BotFather, send /mybots, select your bot and open API Token. Copy the token into the first computer. The other computer uses the pairing code.",
            ),
            (
                "Channel unavailable",
                "Check that you created a channel and added the bot as an administrator. Use the bot’s username when adding it. Copy a link to a post, such as https://t.me/c/1234567890/2. A channel invite link opens the channel but cannot identify a post.",
            ),
            (
                "Posting or pinning failed",
                "Open the channel’s Administrators list. Give the bot Post Messages and Edit Messages. Widetok pins a document that indexes the encrypted files. Keep it pinned and leave other messages unpinned.",
            ),
            (
                "Channel already has a pin",
                "If the pin belongs to Widetok, use the original computer’s pairing code. For a new connection, choose a fresh private channel without pins.",
            ),
            (
                "Upload paused",
                "The first upload can take several minutes. Watch the estimate in Sync. If Telegram asks you to wait, Widetok retries automatically. Leave the app open. Later checks run about every 15 seconds while idle.",
            ),
            (
                "Missing data on the other computer",
                "Update both apps. Check that their vault IDs match. Choose Scan now on the computer with new activity, then Sync now on the other one. Select All devices and a period covering that activity. Your profile and Showcase sync with the usage.",
            ),
        ] {
            help = help.child(card_header(title, body, p));
        }
    }
    help
}

pub(super) fn sync_tab(s: &App, p: &Pal) -> El {
    let report = s.report_current();
    let device_count = report.map(|r| r.facets.devices.len()).unwrap_or(1);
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
    if s.sync
        .as_ref()
        .map_or(s.sync_mode == SyncMode::Telegram, |cfg| {
            cfg.role == SyncRole::Telegram
        })
    {
        page = page.child(telegram_help(s, p));
    }
    page
}
