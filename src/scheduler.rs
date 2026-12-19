//! Background jobs: weekly auto-polls, reminders, catch-up checks, and closing finished weeks.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use chrono::{Datelike, NaiveDate, Timelike, Utc};
use poise::serenity_prelude::Http;
use tracing::{info, warn};

use crate::{db, poll, week, Data};

pub async fn run(http: Arc<Http>, data: Data) {
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    let mut last_auto_poll: Option<NaiveDate> = None;
    loop {
        tick.tick().await;
        if let Err(e) = step(&http, &data, &mut last_auto_poll).await {
            warn!(error = %e, "scheduler step failed");
        }
    }
}

async fn step(http: &Http, data: &Data, last_auto_poll: &mut Option<NaiveDate>) -> Result<()> {
    let cfg = &data.config;
    let now = Utc::now();
    let local = now.with_timezone(&cfg.timezone);
    let today = local.date_naive();

    for poll in db::open_polls(&data.db).await? {
        if poll.days().last().is_none_or(|last| *last < today) {
            poll::close_poll(http, data, &poll, "That week is over.").await?;
            continue;
        }
        // Catch anything missed (e.g. answers saved just before a restart),
        // unless a game answer is still settling and will check on its own.
        let settling = data
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .any(|(p, _)| *p == poll.id);
        if !settling {
            poll::evaluate(http, data, poll.id).await?;
        }
        let due = poll.created_at + cfg.auto_remind_hours * 3600;
        if cfg.auto_remind_hours > 0 && !poll.reminded && now.timestamp() >= due {
            // Mark first so a DM failure can't cause a reminder storm.
            db::mark_reminded(&data.db, poll.id).await?;
            poll::remind(http, data, &poll).await?;
        }
    }

    if let Some((weekday, hour)) = cfg.auto_poll {
        let due = local.weekday() == weekday && local.hour() == hour;
        if due && *last_auto_poll != Some(today) {
            *last_auto_poll = Some(today);
            let (week_start, _) = week::plan(today, None);
            for guild in http.get_guilds(None, None).await? {
                if db::poll_for_week(&data.db, guild.id, week_start).await?.is_some() {
                    continue; // Someone already started this week's poll.
                }
                match poll::start_poll(http, data, guild.id, None, None, None, None).await {
                    Ok(report) => info!(guild = %guild.id, invited = report.invited, "auto-started bool poll"),
                    Err(e) => warn!(guild = %guild.id, error = %e, "couldn't auto-start bool poll"),
                }
            }
        }
    }
    Ok(())
}
