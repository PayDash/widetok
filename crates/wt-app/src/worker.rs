use super::*;
use std::collections::VecDeque;
use std::time::Instant;
use wt_store::sync::pairing::Invitation;

const SCAN_INTERVAL: Duration = Duration::from_secs(60);

fn sync_deadline(progress: Option<TelegramProgress>) -> Instant {
    Instant::now()
        + match progress {
            Some(TelegramProgress {
                retry_seconds: 1.., ..
            }) => Duration::from_secs(1),
            Some(TelegramProgress {
                remaining: Some(1..),
                ..
            }) => sync::TELEGRAM_BATCH_PAUSE,
            _ => Duration::from_secs(15),
        }
}

fn deliver_allowances(out: &Sender<Msg>, slot: &WakeSlot) {
    deliver(
        out,
        slot,
        Msg::Allowances(wt_store::allowance::latest_allowance()),
    );
}

fn deliver(out: &Sender<Msg>, slot: &WakeSlot, msg: Msg) {
    if out.send(msg).is_ok() {
        let waker = slot.lock().ok().and_then(|g| g.clone());
        if let Some(wake) = waker {
            wake();
        }
    }
}

/// Drops superseded reads that queued up while the worker was busy.
fn latest_queued(
    jobs: &Receiver<Job>,
    pending: &mut VecDeque<Job>,
    same: impl Fn(&Job) -> bool,
) -> Option<Job> {
    while let Ok(job) = jobs.try_recv() {
        pending.push_back(job);
    }
    let mut latest = None;
    let mut index = 0;
    while index < pending.len() {
        if same(&pending[index]) {
            latest = pending.remove(index);
        } else {
            index += 1;
        }
    }
    latest
}

fn ensure_store<'a>(slot: &'a mut Option<Store>, db: &Path) -> Result<&'a mut Store, String> {
    match slot {
        Some(s) => Ok(s),
        None => {
            let s = Store::open(db)?;
            Ok(slot.insert(s))
        }
    }
}

pub(super) fn worker(jobs: Receiver<Job>, out: Sender<Msg>, slot: WakeSlot) {
    let db = default_db_path();
    let mut store: Option<Store> = None;
    let mut config: Option<SyncConfig> = sync::load_config();
    let mut invitation: Option<Invitation> = None;
    let mut last_query = Query::calendar(Period::Day(0));
    let mut sync_failed = false;
    let mut telegram: Option<TelegramProgress> = None;
    let autoscan = std::env::var_os("WIDETOK_NO_AUTOSCAN").is_none();
    let mut next_scan = Instant::now() + SCAN_INTERVAL;
    let mut next_sync = Instant::now() + Duration::from_secs(15);
    let mut last_successful_scan = None;
    let mut pending: VecDeque<Job> = VecDeque::new();
    let exchange = |store: &mut Store, cfg: &SyncConfig| {
        sync::sync_store_with_progress(store, cfg, |progress| {
            deliver(&out, &slot, Msg::TelegramProgress(progress));
        })
    };
    loop {
        let now = Instant::now();
        if let Some(paired) = invitation.as_mut().and_then(Invitation::result) {
            invitation = None;
            if paired {
                next_sync = now + Duration::from_secs(1);
            }
            deliver(
                &out,
                &slot,
                Msg::Pairing(if paired {
                    Ok(None)
                } else {
                    Err("Pairing ended. Choose Pair a computer for a new code.".into())
                }),
            );
        }
        let mut deadline = next_sync;
        if invitation.is_some() {
            deadline = deadline.min(now + Duration::from_millis(400));
        }
        if autoscan {
            deadline = deadline.min(next_scan);
        }
        let job = if let Some(job) = pending.pop_front() {
            job
        } else {
            match jobs.recv_timeout(deadline.saturating_duration_since(now)) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) if autoscan && Instant::now() >= next_scan => {
                    Job::Scan {
                        query: last_query.clone(),
                        full: false,
                    }
                }
                Err(RecvTimeoutError::Timeout) if Instant::now() < next_sync => continue,
                Err(RecvTimeoutError::Timeout) => {
                    next_sync = Instant::now() + Duration::from_secs(15);
                    if let Some(mut progress) = telegram
                        && progress.retry_seconds > 0
                        && let Some(wait) = sync::telegram_wait()
                    {
                        next_sync = Instant::now() + Duration::from_secs(1);
                        progress.retry_seconds = wait.as_secs() + 1;
                        deliver(&out, &slot, Msg::TelegramProgress(progress));
                        continue;
                    }
                    let Some(cfg) = config.clone() else { continue };
                    let Ok(s) = ensure_store(&mut store, &db) else {
                        continue;
                    };
                    let result = exchange(s, &cfg);
                    next_sync = sync_deadline(result.as_ref().ok().and_then(|o| o.telegram));
                    let changed = match &result {
                        Ok(outcome) => {
                            sync_failed
                                || outcome.exported_records + outcome.imported_records > 0
                                || outcome.profile_changed
                                || !outcome.errors.is_empty()
                                || outcome.telegram != telegram
                        }
                        Err(_) => !sync_failed,
                    };
                    sync_failed = result.is_err();
                    if let Ok(outcome) = &result {
                        telegram = outcome.telegram;
                    }
                    if changed {
                        let refresh = result
                            .as_ref()
                            .is_ok_and(|outcome| outcome.imported_records > 0);
                        let mut update = SyncUpdate {
                            config: Some(cfg),
                            outcome: None,
                            error: None,
                        };
                        match result {
                            Ok(outcome) => update.outcome = Some(outcome),
                            Err(e) => update.error = Some(e),
                        }
                        deliver(&out, &slot, Msg::Synced(Box::new(update)));
                        if refresh && let Ok(report) = s.report_query(&last_query) {
                            deliver(&out, &slot, Msg::Loaded(Box::new(report)));
                            deliver_allowances(&out, &slot);
                        }
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        };
        let job = match &job {
            Job::Load { .. } => {
                latest_queued(&jobs, &mut pending, |job| matches!(job, Job::Load { .. }))
                    .unwrap_or(job)
            }
            Job::Sessions { .. } => latest_queued(&jobs, &mut pending, |job| {
                matches!(job, Job::Sessions { .. })
            })
            .unwrap_or(job),
            _ => job,
        };
        match job {
            Job::Pair(open) => {
                invitation = None;
                let result = if open {
                    config
                        .as_ref()
                        .ok_or_else(|| "Start local sync first.".to_string())
                        .and_then(Invitation::start)
                        .map(|invite| {
                            let code = invite.code.clone();
                            invitation = Some(invite);
                            Some(code)
                        })
                } else {
                    Ok(None)
                };
                deliver(&out, &slot, Msg::Pairing(result));
            }
            Job::Profile(device, period) => {
                let result = ensure_store(&mut store, &db)
                    .and_then(|store| store.profile_period(device.clone(), period))
                    .map(Box::new);
                deliver(&out, &slot, Msg::Profile(device, period, result));
            }
            Job::Sessions {
                query,
                search,
                page,
            } => {
                let result = ensure_store(&mut store, &db)
                    .and_then(|store| store.sessions_page(&query, &search, page));
                deliver(
                    &out,
                    &slot,
                    Msg::Sessions {
                        query,
                        search,
                        page,
                        result,
                    },
                );
            }
            Job::Load { query } => {
                last_query = query.clone();
                let res = ensure_store(&mut store, &db).and_then(|s| {
                    if !autoscan {
                        deliver_allowances(&out, &slot);
                    }
                    s.report_query(&query)
                });
                match res {
                    Ok(report) => deliver(&out, &slot, Msg::Loaded(Box::new(report))),
                    Err(e) => deliver(&out, &slot, Msg::Failed(format!("load report: {e}"))),
                }
            }
            Job::Scan { query, full } => {
                last_query = query.clone();
                let price =
                    Pricing::load_cache(&pricing_cache_path()).unwrap_or_else(Pricing::bundled);
                let res = ensure_store(&mut store, &db).map(|s| {
                    let stats = s.scan(&price, full);
                    if stats.errors.is_empty() {
                        last_successful_scan = Some(wt_store::now_ms());
                    }
                    deliver(
                        &out,
                        &slot,
                        Msg::Scanned(ScanInfo {
                            inserted: stats.inserted,
                            error: stats.errors.first().cloned(),
                            completed_ms: last_successful_scan,
                        }),
                    );
                    // Show local results immediately, even when the first sync takes minutes.
                    match s.report_query(&query) {
                        Ok(report) => deliver(&out, &slot, Msg::Loaded(Box::new(report))),
                        Err(e) => deliver(&out, &slot, Msg::Failed(format!("scan: {e}"))),
                    }
                    deliver_allowances(&out, &slot);
                    config.clone().map(|cfg| (cfg.clone(), exchange(s, &cfg)))
                });
                next_scan = Instant::now() + SCAN_INTERVAL;
                match res {
                    Ok(Some((cfg, outcome))) => {
                        let refresh = outcome.as_ref().is_ok_and(|o| o.imported_records > 0);
                        sync_failed = outcome.is_err();
                        telegram = outcome.as_ref().ok().and_then(|out| out.telegram);
                        next_sync = sync_deadline(telegram);
                        let update = match outcome {
                            Ok(outcome) => SyncUpdate {
                                config: Some(cfg),
                                outcome: Some(outcome),
                                error: None,
                            },
                            Err(e) => SyncUpdate {
                                config: Some(cfg),
                                outcome: None,
                                error: Some(format!("sync: {e}")),
                            },
                        };
                        deliver(&out, &slot, Msg::Synced(Box::new(update)));
                        if refresh && let Some(s) = store.as_ref() {
                            match s.report_query(&query) {
                                Ok(report) => deliver(&out, &slot, Msg::Loaded(Box::new(report))),
                                Err(e) => deliver(&out, &slot, Msg::Failed(format!("scan: {e}"))),
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => deliver(&out, &slot, Msg::Failed(format!("scan: {e}"))),
                }
            }
            Job::Sync { action, query } => {
                last_query = query.clone();
                let mut update = SyncUpdate {
                    config: config.clone(),
                    outcome: None,
                    error: None,
                };
                let mut reload = false;
                let hosting = matches!(action, SyncAction::Host);
                let res = ensure_store(&mut store, &db).and_then(|s| {
                    let next = match action {
                        SyncAction::Host => sync::create_direct_vault()?.0,
                        SyncAction::JoinDirect { code } => sync::join_direct_vault(&code)?,
                        SyncAction::TelegramCreate { token, chat } => {
                            sync::create_telegram_vault(&token, &chat)?.0
                        }
                        SyncAction::TelegramJoin { code } => sync::join_telegram_vault(&code)?,
                        SyncAction::Run => {
                            let cfg = config.as_ref().ok_or("Not connected to a vault.")?;
                            reload = true;
                            update.outcome = Some(exchange(s, cfg)?);
                            return Ok(());
                        }
                        SyncAction::Leave => {
                            invitation = None;
                            sync::clear_config()?;
                            config = None;
                            reload = true;
                            return s.reset_sync();
                        }
                    };
                    sync::save_config(&next)?;
                    config = Some(next.clone());
                    reload = true;
                    s.reset_sync()?;
                    if next.role == SyncRole::Telegram {
                        deliver(
                            &out,
                            &slot,
                            Msg::Synced(Box::new(SyncUpdate {
                                config: config.clone(),
                                outcome: None,
                                error: None,
                            })),
                        );
                        deliver(
                            &out,
                            &slot,
                            Msg::TelegramProgress(TelegramProgress::default()),
                        );
                    }
                    update.outcome = Some(exchange(s, &next)?);
                    Ok(())
                });
                update.config = config.clone();
                if let Err(e) = res {
                    update.error = Some(e);
                }
                sync_failed = update.error.is_some();
                telegram = update.outcome.as_ref().and_then(|out| out.telegram);
                next_sync = sync_deadline(telegram);
                if hosting && update.error.is_none() {
                    pending.push_front(Job::Pair(true));
                }
                deliver(&out, &slot, Msg::Synced(Box::new(update)));
                if reload {
                    let res = ensure_store(&mut store, &db).and_then(|s| {
                        deliver_allowances(&out, &slot);
                        s.report_query(&query)
                    });
                    match res {
                        Ok(report) => deliver(&out, &slot, Msg::Loaded(Box::new(report))),
                        Err(e) => deliver(&out, &slot, Msg::Failed(format!("load report: {e}"))),
                    }
                }
            }
        }
    }
}
