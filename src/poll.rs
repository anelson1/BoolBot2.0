//! The bool lifecycle: ask, collect, decide, announce.

use std::collections::HashSet;

use anyhow::{anyhow, bail, Result};
use chrono::{NaiveDate, Utc};
use poise::serenity_prelude::{
    ComponentInteraction, ComponentInteractionDataKind, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, CreateScheduledEvent, GuildId, Http, Message,
    ScheduledEventId, ScheduledEventType, Timestamp, UserId,
};
use tracing::{info, warn};

use crate::db::{self, NewPoll, Poll};
use crate::discord::{self, mentions};
use crate::tally;
use crate::ui;
use crate::week::{self, WeekChoice};
use crate::Data;

pub struct StartReport {
    pub poll: Poll,
    pub invited: usize,
    pub dm_failed: Vec<UserId>,
    pub announced: bool,
}

/// Opens a new poll for `guild` and DMs everyone with the bool role.
/// Any poll already open in the guild is closed first.
pub async fn start_poll(
    http: &Http,
    data: &Data,
    guild: GuildId,
    inviter: Option<(UserId, String)>,
    choice: Option<WeekChoice>,
    note: Option<String>,
) -> Result<StartReport> {
    let cfg = &data.config;
    let role = discord::find_role(http, guild, &cfg.role_name)
        .await?
        .ok_or_else(|| anyhow!("I couldn't find a role named **{}** in this server.", cfg.role_name))?;
    let members = discord::members_with_role(http, guild, role.id).await?;
    if members.is_empty() {
        bail!("Nobody has the **{}** role yet, so there's nobody to ask.", cfg.role_name);
    }
    let guild_name = guild
        .to_partial_guild(http)
        .await
        .map(|g| g.name)
        .unwrap_or_else(|_| "the server".to_string());

    if let Some(previous) = db::open_poll(&data.db, guild).await? {
        close_poll(http, data, &previous, "A new bool poll was started.").await?;
    }

    let (week_start, days) = week::plan(week::today(cfg.timezone), choice);
    let (created_by, created_by_name) = match inviter {
        Some((id, name)) => (id.get() as i64, name),
        None => (0, "BoolBot".to_string()),
    };
    let poll_id = db::create_poll(
        &data.db,
        NewPoll {
            guild_id: guild,
            guild_name: &guild_name,
            created_by,
            created_by_name: &created_by_name,
            week_start,
            days: &days,
            note: note.as_deref(),
        },
    )
    .await?;
    let poll = db::get_poll(&data.db, poll_id)
        .await?
        .ok_or_else(|| anyhow!("poll {poll_id} disappeared right after it was created"))?;

    let mut dm_failed = Vec::new();
    for member in &members {
        let user = member.user.id;
        let ok = match send_invite(http, data, &poll, user, None, false).await {
            Ok(_) => true,
            Err(e) => {
                warn!(%user, error = %e, "couldn't DM bool invite");
                dm_failed.push(user);
                false
            }
        };
        db::add_invite(&data.db, poll.id, user, ok).await?;
    }
    info!(poll = poll.id, %guild, invited = members.len(), failed = dm_failed.len(), "bool poll started");

    let kickoff = CreateMessage::new()
        .content(format!("<@&{}>", role.id))
        .embed(ui::kickoff_embed(&poll, members.len(), cfg))
        .components(ui::change_row(poll.id));
    let announced = discord::post_update(http, cfg, guild, kickoff).await?.is_some();

    Ok(StartReport {
        poll,
        invited: members.len(),
        dm_failed,
        announced,
    })
}

/// DMs one person the day picker (preselected with their answer, if any).
pub async fn send_invite(
    http: &Http,
    data: &Data,
    poll: &Poll,
    user: UserId,
    answer: Option<&[NaiveDate]>,
    nudge: bool,
) -> Result<Message> {
    let dm = user.create_dm_channel(http).await?;
    let message = CreateMessage::new()
        .embed(ui::invite_embed(poll, answer, nudge, &data.config))
        .components(ui::invite_components(poll, answer));
    Ok(dm.id.send_message(http, message).await?)
}

/// Handles a click on a day picker or "can't make it" button, in a DM or in the server.
pub async fn handle_component(http: &Http, data: &Data, c: &ComponentInteraction) -> Result<()> {
    let Some((action, poll_id)) = ui::parse_custom_id(&c.data.custom_id) else {
        return Ok(());
    };
    if action == "open" {
        return open_private_picker(http, data, c, poll_id).await;
    }
    let picked: Vec<NaiveDate> = match (action, &c.data.kind) {
        ("pick", ComponentInteractionDataKind::StringSelect { values }) => {
            values.iter().filter_map(|v| v.parse().ok()).collect()
        }
        ("none", ComponentInteractionDataKind::Button) => Vec::new(),
        _ => return Ok(()),
    };

    let Some(poll) = db::get_poll(&data.db, poll_id).await? else {
        return reply_ephemeral(http, c, "🤔 I can't find that bool poll anymore.").await;
    };
    if !poll.is_open() {
        return reply_ephemeral(
            http,
            c,
            "🔒 That bool poll is closed. Keep an eye out for the next one!",
        )
        .await;
    }

    let offered = poll.days();
    let mut answer: Vec<NaiveDate> = picked.into_iter().filter(|d| offered.contains(d)).collect();
    answer.sort();
    answer.dedup();

    let user = c.user.id;
    let previous = db::upsert_response(&data.db, poll.id, user, &answer).await?;
    db::ensure_invite(&data.db, poll.id, user).await?;

    c.create_response(
        http,
        CreateInteractionResponse::UpdateMessage(
            CreateInteractionResponseMessage::new()
                .embed(ui::invite_embed(&poll, Some(&answer), false, &data.config))
                .components(ui::invite_components(&poll, Some(&answer))),
        ),
    )
    .await?;
    info!(poll = poll.id, %user, days = ?answer, "recorded bool answer");

    if previous.as_deref() == Some(answer.as_slice()) {
        return Ok(()); // Same answer as before: nothing new to report.
    }
    announce_answer(http, data, &poll, user, &answer, previous.is_some()).await?;
    evaluate(http, data, poll.id).await
}

/// "Pick / change my days" button in the updates channel: shows the clicker a
/// private day picker preloaded with their current answer.
async fn open_private_picker(
    http: &Http,
    data: &Data,
    c: &ComponentInteraction,
    poll_id: i64,
) -> Result<()> {
    let Some(poll) = db::get_poll(&data.db, poll_id).await? else {
        return reply_ephemeral(http, c, "🤔 I can't find that bool poll anymore.").await;
    };
    if !poll.is_open() {
        return reply_ephemeral(
            http,
            c,
            "🔒 That bool poll is closed. Keep an eye out for the next one!",
        )
        .await;
    }
    let cfg = &data.config;
    let role = discord::find_role(http, poll.guild(), &cfg.role_name).await?;
    let allowed = match (&c.member, role) {
        (Some(member), Some(role)) => member.roles.contains(&role.id),
        _ => false,
    };
    if !allowed {
        return reply_ephemeral(
            http,
            c,
            &format!("🔒 Only members with the **{}** role can answer.", cfg.role_name),
        )
        .await;
    }
    let answer = db::response(&data.db, poll.id, c.user.id).await?;
    c.create_response(
        http,
        CreateInteractionResponse::Message(
            CreateInteractionResponseMessage::new()
                .embed(ui::invite_embed(&poll, answer.as_deref(), false, cfg))
                .components(ui::invite_components(&poll, answer.as_deref()))
                .ephemeral(true),
        ),
    )
    .await?;
    Ok(())
}

async fn reply_ephemeral(http: &Http, c: &ComponentInteraction, text: &str) -> Result<()> {
    c.create_response(
        http,
        CreateInteractionResponse::Message(
            CreateInteractionResponseMessage::new()
                .content(text)
                .ephemeral(true),
        ),
    )
    .await?;
    Ok(())
}

async fn announce_answer(
    http: &Http,
    data: &Data,
    poll: &Poll,
    user: UserId,
    answer: &[NaiveDate],
    changed: bool,
) -> Result<()> {
    let answers = db::responses(&data.db, poll.id).await?;
    let invitees = db::invitees(&data.db, poll.id).await?;
    let embed = ui::response_embed(poll, user, answer, changed, &answers, &invitees, &data.config);
    let message = CreateMessage::new()
        .embed(embed)
        .components(ui::change_row(poll.id));
    discord::post_update(http, &data.config, poll.guild(), message).await?;
    Ok(())
}

/// Re-checks the answers and confirms, moves, updates or cancels the bool.
pub async fn evaluate(http: &Http, data: &Data, poll_id: i64) -> Result<()> {
    // One evaluation at a time, so two quick answers can't both "confirm".
    let _guard = data.lock.lock().await;
    let cfg = &data.config;
    let Some(poll) = db::get_poll(&data.db, poll_id).await? else {
        return Ok(());
    };
    if !poll.is_open() {
        return Ok(());
    }
    let answers = db::responses(&data.db, poll.id).await?;
    let current = poll.confirmed();
    let previous_people = poll.confirmed_users();
    let next = tally::decide(&poll.days(), &answers, cfg.min_boolers, current);

    match (current, next) {
        (None, None) => {}

        (None, Some((day, people))) => {
            let event = create_event(http, data, &poll, day, people.len()).await;
            db::set_confirmation(&data.db, poll.id, Some(day), &people, event).await?;
            info!(poll = poll.id, %day, people = people.len(), "bool confirmed");
            let url = event.map(|e| event_url(poll.guild(), e));
            let message = CreateMessage::new()
                .content(format!("🎉 {} the bool is ON!", mentions(&people, 1900)))
                .embed(ui::confirmed_embed(&poll, day, &people, url.as_deref(), None, cfg))
                .components(ui::change_row(poll.id));
            discord::post_update(http, cfg, poll.guild(), message).await?;
        }

        (Some(old), Some((day, people))) if old == day => {
            let before: HashSet<u64> = previous_people.iter().copied().collect();
            let after: HashSet<u64> = people.iter().copied().collect();
            if before != after {
                let joined: Vec<u64> = people.iter().copied().filter(|u| !before.contains(u)).collect();
                let left: Vec<u64> = previous_people.iter().copied().filter(|u| !after.contains(u)).collect();
                db::set_confirmation(&data.db, poll.id, Some(day), &people, poll.event_id).await?;
                let embed = ui::roster_embed(&poll, day, &joined, &left, &people);
                let message = CreateMessage::new()
                    .embed(embed)
                    .components(ui::change_row(poll.id));
                discord::post_update(http, cfg, poll.guild(), message).await?;
            }
        }

        (Some(old), Some((day, people))) => {
            delete_event(http, &poll).await;
            let event = create_event(http, data, &poll, day, people.len()).await;
            db::set_confirmation(&data.db, poll.id, Some(day), &people, event).await?;
            info!(poll = poll.id, from = %old, to = %day, "bool moved");
            let url = event.map(|e| event_url(poll.guild(), e));
            let message = CreateMessage::new()
                .content(format!("📅 {} heads up, the bool moved!", mentions(&people, 1900)))
                .embed(ui::confirmed_embed(&poll, day, &people, url.as_deref(), Some(old), cfg))
                .components(ui::change_row(poll.id));
            discord::post_update(http, cfg, poll.guild(), message).await?;
        }

        (Some(old), None) => {
            delete_event(http, &poll).await;
            db::set_confirmation(&data.db, poll.id, None, &[], None).await?;
            info!(poll = poll.id, day = %old, "bool cancelled");
            let message = CreateMessage::new()
                .content(mentions(&previous_people, 1900))
                .embed(ui::cancelled_embed(&poll, old, cfg))
                .components(ui::change_row(poll.id));
            discord::post_update(http, cfg, poll.guild(), message).await?;
        }
    }
    Ok(())
}

fn event_url(guild: GuildId, event: i64) -> String {
    format!("https://discord.com/events/{}/{}", guild.get(), event)
}

/// Creates a Discord scheduled event for the bool. Failures are logged, not fatal.
async fn create_event(http: &Http, data: &Data, poll: &Poll, day: NaiveDate, people: usize) -> Option<i64> {
    let cfg = &data.config;
    if !cfg.create_events {
        return None;
    }
    let start = week::unix_at(day, cfg.bool_time, cfg.timezone);
    if start <= Utc::now().timestamp() + 60 {
        return None; // Discord won't create events in the past.
    }
    let end = start + cfg.event_hours.max(1) * 3600;
    let builder = CreateScheduledEvent::new(
        ScheduledEventType::External,
        "🍻 The Bool",
        Timestamp::from_unix_timestamp(start).ok()?,
    )
    .end_time(Timestamp::from_unix_timestamp(end).ok()?)
    .location(cfg.event_location.clone())
    .description(format!(
        "Locked in by BoolBot with {people} boolers. Use /bool status in the server for the roster."
    ));
    match poll.guild().create_scheduled_event(http, builder).await {
        Ok(event) => Some(event.id.get() as i64),
        Err(e) => {
            warn!(error = %e, "couldn't create scheduled event (does the bot have Create Events?)");
            None
        }
    }
}

async fn delete_event(http: &Http, poll: &Poll) {
    if let Some(id) = poll.event_id {
        if let Err(e) = poll
            .guild()
            .delete_scheduled_event(http, ScheduledEventId::new(id as u64))
            .await
        {
            warn!(error = %e, "couldn't delete scheduled event");
        }
    }
}

/// DMs everyone who hasn't answered yet. Returns (sent, failed).
pub async fn remind(http: &Http, data: &Data, poll: &Poll) -> Result<(usize, usize)> {
    let answered: HashSet<u64> = db::responses(&data.db, poll.id)
        .await?
        .into_iter()
        .map(|(u, _)| u)
        .collect();
    let (mut sent, mut failed) = (0, 0);
    for user in db::invitees(&data.db, poll.id).await? {
        if answered.contains(&user) {
            continue;
        }
        match send_invite(http, data, poll, UserId::new(user), None, true).await {
            Ok(_) => sent += 1,
            Err(e) => {
                warn!(user, error = %e, "couldn't DM bool reminder");
                failed += 1;
            }
        }
    }
    info!(poll = poll.id, sent, failed, "sent bool reminders");
    Ok((sent, failed))
}

/// Closes a poll and posts a final summary.
pub async fn close_poll(http: &Http, data: &Data, poll: &Poll, reason: &str) -> Result<()> {
    db::set_status(&data.db, poll.id, "closed").await?;
    let Some(poll) = db::get_poll(&data.db, poll.id).await? else {
        return Ok(());
    };
    let answers = db::responses(&data.db, poll.id).await?;
    let invitees = db::invitees(&data.db, poll.id).await?;
    let embed = ui::status_embed(&poll, &answers, &invitees, &data.config)
        .title(format!("🏁 Bool poll closed: week of {}", week::medium(poll.week_start())))
        .field("Why", reason, false);
    discord::post_update(http, &data.config, poll.guild(), CreateMessage::new().embed(embed)).await?;
    info!(poll = poll.id, reason, "bool poll closed");
    Ok(())
}
