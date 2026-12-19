//! The poll lifecycle: ask, collect, decide, announce.
//!
//! Bool polls pick a day; game polls pick a day and a start time. Both run
//! through the same code, with `poll.is_game()` deciding the picker and wording.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use chrono::{NaiveDate, NaiveTime, Utc};
use poise::serenity_prelude::{
    ComponentInteraction, ComponentInteractionDataKind, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, CreateScheduledEvent, GuildId, Http, Message,
    RoleId, ScheduledEventId, ScheduledEventType, Timestamp, UserId,
};
use tracing::{info, warn};

use crate::db::{self, GameSpec, NewPoll, Poll};
use crate::discord::{self, mentions};
use crate::tally::{self, Slot};
use crate::ui::{self, Page};
use crate::week::{self, WeekChoice};
use crate::Data;

/// How long a game answer waits for more changes before it's posted. Picking
/// times touches one dropdown per day, and each touch is its own interaction.
const GAME_SETTLE: Duration = Duration::from_secs(20);

/// What makes a new poll a game-night poll.
pub struct GameStart {
    pub name: String,
    pub role: RoleId,
    pub min_people: Option<usize>,
}

pub struct StartReport {
    pub poll: Poll,
    pub invited: usize,
    pub dm_failed: Vec<UserId>,
    pub announced: bool,
}

/// Opens a new poll for `guild` and DMs everyone with the role: the bool role,
/// or the game's role for a game poll. An open poll for the same thing (the
/// bool, or the same game) is closed first.
pub async fn start_poll(
    http: &Http,
    data: &Data,
    guild: GuildId,
    inviter: Option<(UserId, String)>,
    choice: Option<WeekChoice>,
    note: Option<String>,
    game: Option<GameStart>,
) -> Result<StartReport> {
    let cfg = &data.config;
    let role = match &game {
        Some(g) => g.role,
        None => {
            discord::find_role(http, guild, &cfg.role_name)
                .await?
                .ok_or_else(|| anyhow!("I couldn't find a role named **{}** in this server.", cfg.role_name))?
                .id
        }
    };
    let members = discord::members_with_role(http, guild, role).await?;
    if members.is_empty() {
        bail!("Nobody has the <@&{role}> role yet, so there's nobody to ask.");
    }
    let guild_name = guild
        .to_partial_guild(http)
        .await
        .map(|g| g.name)
        .unwrap_or_else(|_| "the server".to_string());

    let previous = match &game {
        Some(g) => db::open_game_poll(&data.db, guild, &g.name).await?,
        None => db::open_poll(&data.db, guild).await?,
    };
    if let Some(previous) = previous {
        let reason = match &game {
            Some(g) => format!("A new {} poll was started.", g.name),
            None => "A new bool poll was started.".to_string(),
        };
        close_poll(http, data, &previous, &reason).await?;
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
            game: game.as_ref().map(|g| GameSpec {
                name: &g.name,
                role: g.role.get(),
                times: &cfg.game_times,
                min_people: g.min_people,
            }),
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
                warn!(%user, error = %e, "couldn't DM invite");
                dm_failed.push(user);
                false
            }
        };
        db::add_invite(&data.db, poll.id, user, ok).await?;
    }
    info!(poll = poll.id, %guild, kind = %poll.kind, game = ?poll.game, invited = members.len(),
          failed = dm_failed.len(), "poll started");

    let kickoff = CreateMessage::new()
        .content(format!("<@&{role}>"))
        .embed(ui::kickoff_embed(&poll, members.len(), cfg))
        .components(ui::change_row(&poll));
    let announced = discord::post_update(http, guild, poll.channel(cfg), kickoff)
        .await?
        .is_some();

    Ok(StartReport {
        poll,
        invited: members.len(),
        dm_failed,
        announced,
    })
}

/// DMs one person the picker (preselected with their answer, if any).
pub async fn send_invite(
    http: &Http,
    data: &Data,
    poll: &Poll,
    user: UserId,
    answer: Option<&[Slot]>,
    nudge: bool,
) -> Result<Message> {
    let dm = user.create_dm_channel(http).await?;
    let message = CreateMessage::new()
        .embed(ui::invite_embed(poll, answer, nudge, &data.config))
        .components(ui::picker(poll, answer, None));
    Ok(dm.id.send_message(http, message).await?)
}

/// What a click on a picker asks for.
enum Change {
    /// Bool: the full set of days.
    Days(Vec<NaiveDate>),
    /// Game: the start times for one day (replaces that day's picks).
    DayTimes(NaiveDate, Vec<NaiveTime>),
    /// "Can't make it / can't play".
    Nothing,
}

/// Handles a click on a picker, page switch or "can't make it" button, in a DM or in the server.
pub async fn handle_component(http: Arc<Http>, data: &Data, c: &ComponentInteraction) -> Result<()> {
    let Some((action, poll_id, arg)) = ui::parse_custom_id(&c.data.custom_id) else {
        return Ok(());
    };
    let change = match (action, &c.data.kind) {
        ("open", _) => return open_private_picker(&http, data, c, poll_id).await,
        ("gpage", ComponentInteractionDataKind::Button) => {
            return switch_page(&http, data, c, poll_id, arg.and_then(Page::parse)).await
        }
        ("pick", ComponentInteractionDataKind::StringSelect { values }) => {
            Change::Days(values.iter().filter_map(|v| v.parse().ok()).collect())
        }
        ("gday", ComponentInteractionDataKind::StringSelect { values }) => {
            let Some(day) = arg.and_then(|a| a.parse().ok()) else {
                return Ok(());
            };
            let times = values
                .iter()
                .filter_map(|v| NaiveTime::parse_from_str(v, "%H:%M").ok())
                .collect();
            Change::DayTimes(day, times)
        }
        ("none", ComponentInteractionDataKind::Button) => Change::Nothing,
        _ => return Ok(()),
    };

    let Some(poll) = live_poll(&http, c, data, poll_id).await? else {
        return Ok(());
    };
    let user = c.user.id;
    let offered: HashSet<Slot> = poll.slots().into_iter().collect();

    // Read-modify-write under a lock so two quick dropdown changes can't lose one.
    let (answer, previous, page) = {
        let _guard = data.answer_lock.lock().await;
        let previous = db::response(&data.db, poll.id, user).await?;
        let (mut answer, page): (Vec<Slot>, Option<Page>) = match change {
            Change::Days(days) => (days.into_iter().map(Slot::day).collect(), None),
            Change::DayTimes(day, times) => {
                let mut answer: Vec<Slot> = previous
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|s| s.day != day)
                    .collect();
                answer.extend(times.into_iter().map(|t| Slot::at(day, t)));
                (answer, Some(Page::of(day)))
            }
            Change::Nothing => (Vec::new(), None),
        };
        answer.retain(|s| offered.contains(s));
        answer.sort();
        answer.dedup();
        db::upsert_response(&data.db, poll.id, user, &answer).await?;
        db::ensure_invite(&data.db, poll.id, user).await?;
        (answer, previous, page)
    };

    c.create_response(
        &http,
        CreateInteractionResponse::UpdateMessage(
            CreateInteractionResponseMessage::new()
                .embed(ui::invite_embed(&poll, Some(&answer), false, &data.config))
                .components(ui::picker(&poll, Some(&answer), page)),
        ),
    )
    .await?;
    info!(poll = poll.id, %user, slots = %db::join_slots(&answer), "recorded answer");

    if poll.is_game() {
        // Wait for the person to finish with the other days before posting.
        queue_game_announce(http, data.clone(), poll.id, user, previous);
        return Ok(());
    }
    if previous.as_deref() == Some(answer.as_slice()) {
        return Ok(()); // Same answer as before: nothing new to report.
    }
    announce_answer(&http, data, &poll, user, &answer, previous.is_some()).await?;
    evaluate(&http, data, poll.id).await
}

/// Loads a poll for an interaction, replying for the person if it's gone or closed.
async fn live_poll(http: &Http, c: &ComponentInteraction, data: &Data, poll_id: i64) -> Result<Option<Poll>> {
    let Some(poll) = db::get_poll(&data.db, poll_id).await? else {
        reply_ephemeral(http, c, "🤔 I can't find that poll anymore.").await?;
        return Ok(None);
    };
    if !poll.is_open() {
        reply_ephemeral(http, c, "🔒 That poll is closed. Keep an eye out for the next one!").await?;
        return Ok(None);
    }
    Ok(Some(poll))
}

/// Weekdays / Weekend buttons on a game picker: re-draws it on the other page.
async fn switch_page(
    http: &Http,
    data: &Data,
    c: &ComponentInteraction,
    poll_id: i64,
    page: Option<Page>,
) -> Result<()> {
    let Some(poll) = live_poll(http, c, data, poll_id).await? else {
        return Ok(());
    };
    let answer = db::response(&data.db, poll.id, c.user.id).await?;
    c.create_response(
        http,
        CreateInteractionResponse::UpdateMessage(
            CreateInteractionResponseMessage::new()
                .embed(ui::invite_embed(&poll, answer.as_deref(), false, &data.config))
                .components(ui::picker(&poll, answer.as_deref(), page)),
        ),
    )
    .await?;
    Ok(())
}

/// Posts a game answer and re-checks the poll once the person has stopped
/// changing it for `GAME_SETTLE`. Only the last change in a burst gets through,
/// and it's compared with the answer from before the burst.
fn queue_game_announce(http: Arc<Http>, data: Data, poll_id: i64, user: UserId, before: Option<Vec<Slot>>) {
    let key = (poll_id, user.get());
    let generation = {
        let mut pending = data.pending.lock().unwrap_or_else(|e| e.into_inner());
        let entry = pending.entry(key).or_insert((0, before));
        entry.0 += 1;
        entry.0
    };
    tokio::spawn(async move {
        tokio::time::sleep(GAME_SETTLE).await;
        let before = {
            let mut pending = data.pending.lock().unwrap_or_else(|e| e.into_inner());
            match pending.get(&key) {
                Some((g, _)) if *g == generation => pending.remove(&key).map(|(_, b)| b),
                _ => return, // A later change will handle it.
            }
        };
        let result = async {
            let Some(poll) = db::get_poll(&data.db, poll_id).await? else {
                return Ok(());
            };
            if !poll.is_open() {
                return Ok(());
            }
            let answer = db::response(&data.db, poll_id, user).await?.unwrap_or_default();
            let before = before.flatten();
            if before.as_deref() != Some(answer.as_slice()) {
                announce_answer(&http, &data, &poll, user, &answer, before.is_some()).await?;
            }
            evaluate(&http, &data, poll_id).await
        }
        .await;
        if let Err(e) = result {
            warn!(poll = poll_id, %user, error = %e, "couldn't post game answer");
        }
    });
}

/// "Pick / change" button in the updates channel: shows the clicker a private
/// picker preloaded with their current answer.
async fn open_private_picker(http: &Http, data: &Data, c: &ComponentInteraction, poll_id: i64) -> Result<()> {
    let Some(poll) = live_poll(http, c, data, poll_id).await? else {
        return Ok(());
    };
    let cfg = &data.config;
    let role = match poll.role_id {
        Some(id) if poll.is_game() => Some(RoleId::new(id as u64)),
        _ => discord::find_role(http, poll.guild(), &cfg.role_name).await?.map(|r| r.id),
    };
    let allowed = match (&c.member, role) {
        (Some(member), Some(role)) => member.roles.contains(&role),
        _ => false,
    };
    if !allowed {
        let who = match role {
            Some(role) => format!("<@&{role}>"),
            None => format!("**{}**", cfg.role_name),
        };
        return reply_ephemeral(http, c, &format!("🔒 Only members with the {who} role can answer.")).await;
    }
    let answer = db::response(&data.db, poll.id, c.user.id).await?;
    c.create_response(
        http,
        CreateInteractionResponse::Message(
            CreateInteractionResponseMessage::new()
                .embed(ui::invite_embed(&poll, answer.as_deref(), false, cfg))
                .components(ui::picker(&poll, answer.as_deref(), None))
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
    answer: &[Slot],
    changed: bool,
) -> Result<()> {
    let answers = db::responses(&data.db, poll.id).await?;
    let invitees = db::invitees(&data.db, poll.id).await?;
    let embed = ui::response_embed(poll, user, answer, changed, &answers, &invitees, &data.config);
    let message = CreateMessage::new()
        .embed(embed)
        .components(ui::change_row(poll));
    discord::post_update(http, poll.guild(), poll.channel(&data.config), message).await?;
    Ok(())
}

/// Re-checks the answers and confirms, moves, updates or cancels the plan.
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
    let current = poll.confirmed_slot();
    let previous_people = poll.confirmed_users();
    let next = tally::decide(&poll.slots(), &answers, poll.min(cfg), current);
    let channel = poll.channel(cfg);

    match (current, next) {
        (None, None) => {}

        (None, Some((slot, people))) => {
            let event = create_event(http, data, &poll, slot, people.len()).await;
            db::set_confirmation(&data.db, poll.id, Some(slot), &people, event).await?;
            info!(poll = poll.id, slot = %slot, people = people.len(), "plan confirmed");
            let url = event.map(|e| event_url(poll.guild(), e));
            let message = CreateMessage::new()
                .content(ui::confirmed_content(&poll, slot, &people, false))
                .embed(ui::confirmed_embed(&poll, slot, &people, url.as_deref(), None, cfg))
                .components(ui::change_row(&poll));
            discord::post_update(http, poll.guild(), channel, message).await?;
        }

        (Some(old), Some((slot, people))) if old == slot => {
            let before: HashSet<u64> = previous_people.iter().copied().collect();
            let after: HashSet<u64> = people.iter().copied().collect();
            if before != after {
                let joined: Vec<u64> = people.iter().copied().filter(|u| !before.contains(u)).collect();
                let left: Vec<u64> = previous_people.iter().copied().filter(|u| !after.contains(u)).collect();
                db::set_confirmation(&data.db, poll.id, Some(slot), &people, poll.event_id).await?;
                let message = CreateMessage::new()
                    .embed(ui::roster_embed(&poll, slot, &joined, &left, &people))
                    .components(ui::change_row(&poll));
                discord::post_update(http, poll.guild(), channel, message).await?;
            }
        }

        (Some(old), Some((slot, people))) => {
            delete_event(http, &poll).await;
            let event = create_event(http, data, &poll, slot, people.len()).await;
            db::set_confirmation(&data.db, poll.id, Some(slot), &people, event).await?;
            info!(poll = poll.id, from = %old, to = %slot, "plan moved");
            let url = event.map(|e| event_url(poll.guild(), e));
            let message = CreateMessage::new()
                .content(ui::confirmed_content(&poll, slot, &people, true))
                .embed(ui::confirmed_embed(&poll, slot, &people, url.as_deref(), Some(old), cfg))
                .components(ui::change_row(&poll));
            discord::post_update(http, poll.guild(), channel, message).await?;
        }

        (Some(old), None) => {
            delete_event(http, &poll).await;
            db::set_confirmation(&data.db, poll.id, None, &[], None).await?;
            info!(poll = poll.id, slot = %old, "plan cancelled");
            let message = CreateMessage::new()
                .content(mentions(&previous_people, 1900))
                .embed(ui::cancelled_embed(&poll, old, cfg))
                .components(ui::change_row(&poll));
            discord::post_update(http, poll.guild(), channel, message).await?;
        }
    }
    Ok(())
}

fn event_url(guild: GuildId, event: i64) -> String {
    format!("https://discord.com/events/{}/{}", guild.get(), event)
}

/// Creates a Discord scheduled event for the plan. Failures are logged, not fatal.
async fn create_event(http: &Http, data: &Data, poll: &Poll, slot: Slot, people: usize) -> Option<i64> {
    let cfg = &data.config;
    if !cfg.create_events {
        return None;
    }
    let start = week::slot_unix(slot, cfg.bool_time, cfg.timezone);
    if start <= Utc::now().timestamp() + 60 {
        return None; // Discord won't create events in the past.
    }
    let (name, hours, description) = if poll.is_game() {
        (
            format!("🎮 {}", poll.game_name()),
            cfg.game_event_hours,
            format!("Locked in by BoolBot with {people} players. Use /game status in the server for the roster."),
        )
    } else {
        (
            "🍻 The Bool".to_string(),
            cfg.event_hours,
            format!("Locked in by BoolBot with {people} boolers. Use /bool status in the server for the roster."),
        )
    };
    let end = start + hours.max(1) * 3600;
    let builder = CreateScheduledEvent::new(
        ScheduledEventType::External,
        name,
        Timestamp::from_unix_timestamp(start).ok()?,
    )
    .end_time(Timestamp::from_unix_timestamp(end).ok()?)
    .location(cfg.event_location.clone())
    .description(description);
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
                warn!(user, error = %e, "couldn't DM reminder");
                failed += 1;
            }
        }
    }
    info!(poll = poll.id, sent, failed, "sent reminders");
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
    let title = if poll.is_game() {
        format!("🏁 {} poll closed: week of {}", poll.game_name(), week::medium(poll.week_start()))
    } else {
        format!("🏁 Bool poll closed: week of {}", week::medium(poll.week_start()))
    };
    let embed = ui::status_embed(&poll, &answers, &invitees, &data.config)
        .title(title)
        .field("Why", reason, false);
    discord::post_update(http, poll.guild(), poll.channel(&data.config), CreateMessage::new().embed(embed)).await?;
    info!(poll = poll.id, reason, "poll closed");
    Ok(())
}
