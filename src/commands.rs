use poise::serenity_prelude::{self as serenity, GuildId};
use poise::CreateReply;

use crate::db;
use crate::discord;
use crate::poll;
use crate::ui;
use crate::week::{self, WeekChoice};
use crate::{Context, Error};

fn guild(ctx: Context<'_>) -> Result<GuildId, Error> {
    ctx.guild_id()
        .ok_or_else(|| anyhow::anyhow!("This command only works inside a server."))
}

/// Only members with the bool role can start, end or nudge polls.
async fn has_bool_role(ctx: Context<'_>) -> Result<bool, Error> {
    let Some(guild_id) = ctx.guild_id() else {
        return Ok(false);
    };
    let Some(member) = ctx.author_member().await else {
        return Ok(false);
    };
    let role = discord::find_role(ctx.http(), guild_id, &ctx.data().config.role_name).await?;
    Ok(role.is_some_and(|r| member.roles.contains(&r.id)))
}

async fn display_name(ctx: Context<'_>) -> String {
    match ctx.author_member().await {
        Some(member) => member.display_name().to_string(),
        None => ctx.author().name.clone(),
    }
}

/// Plan the next bool with everyone who has the bool role
#[poise::command(
    slash_command,
    guild_only,
    rename = "bool",
    subcommands("start", "status", "respond", "remind", "end", "history"),
    subcommand_required
)]
pub async fn bool_cmd(_: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// DM everyone with the bool role and ask which days they're free
#[poise::command(slash_command, guild_only, check = "has_bool_role")]
pub async fn start(
    ctx: Context<'_>,
    #[description = "Which week to plan (default: this week, or next week on weekends)"]
    week: Option<WeekChoice>,
    #[description = "Optional note for the invite, like the plan or the spot"]
    #[max_length = 200]
    note: Option<String>,
) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;
    let guild_id = guild(ctx)?;
    let name = display_name(ctx).await;
    let report = poll::start_poll(
        ctx.http(),
        ctx.data(),
        guild_id,
        Some((ctx.author().id, name)),
        week,
        note,
        None,
    )
    .await?;

    let cfg = &ctx.data().config;
    let mut lines = vec![format!(
        "✅ Asked **{}** boolers about **{}**.",
        report.invited,
        week::list(&report.poll.days())
    )];
    if !report.dm_failed.is_empty() {
        let ids: Vec<u64> = report.dm_failed.iter().map(|u| u.get()).collect();
        lines.push(format!(
            "⚠️ I couldn't DM {} (DMs closed?). They can answer with `/bool respond`.",
            discord::mentions(&ids, 1500)
        ));
    }
    if !report.announced {
        lines.push(format!(
            "⚠️ I couldn't find a **#{}** channel, so updates won't be posted anywhere. \
             Create it (or set `UPDATES_CHANNEL`) and make sure I can post there.",
            cfg.updates_channel
        ));
    }
    ctx.send(CreateReply::default().content(lines.join("\n")).ephemeral(true))
        .await?;
    Ok(())
}

/// See who can make which day for the current bool
#[poise::command(slash_command, guild_only)]
pub async fn status(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = guild(ctx)?;
    let data = ctx.data();
    let Some(poll) = db::open_poll(&data.db, guild_id).await? else {
        ctx.send(
            CreateReply::default()
                .content("No bool poll is running. Start one with `/bool start`.")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    let answers = db::responses(&data.db, poll.id).await?;
    let invitees = db::invitees(&data.db, poll.id).await?;
    ctx.send(CreateReply::default().embed(ui::status_embed(&poll, &answers, &invitees, &data.config)))
        .await?;
    Ok(())
}

/// Pick or change your days right here (handy if your DMs are closed)
#[poise::command(slash_command, guild_only, check = "has_bool_role")]
pub async fn respond(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = guild(ctx)?;
    let data = ctx.data();
    let Some(poll) = db::open_poll(&data.db, guild_id).await? else {
        ctx.send(
            CreateReply::default()
                .content("No bool poll is running. Start one with `/bool start`.")
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    };
    let answer = db::response(&data.db, poll.id, ctx.author().id).await?;
    ctx.send(
        CreateReply::default()
            .embed(ui::invite_embed(&poll, answer.as_deref(), false, &data.config))
            .components(ui::picker(&poll, answer.as_deref(), None))
            .ephemeral(true),
    )
    .await?;
    Ok(())
}

/// DM a nudge to everyone who hasn't answered yet
#[poise::command(slash_command, guild_only, check = "has_bool_role")]
pub async fn remind(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;
    let guild_id = guild(ctx)?;
    let data = ctx.data();
    let Some(poll) = db::open_poll(&data.db, guild_id).await? else {
        ctx.say("No bool poll is running.").await?;
        return Ok(());
    };
    let (sent, failed) = poll::remind(ctx.http(), data, &poll).await?;
    let text = match (sent, failed) {
        (0, 0) => "🙌 Everyone has already answered.".to_string(),
        (sent, 0) => format!("⏰ Nudged **{sent}** people."),
        (sent, failed) => format!("⏰ Nudged **{sent}** people. **{failed}** have DMs closed."),
    };
    ctx.say(text).await?;
    Ok(())
}

/// Close the current bool poll and post a summary
#[poise::command(slash_command, guild_only, check = "has_bool_role")]
pub async fn end(ctx: Context<'_>) -> Result<(), Error> {
    ctx.defer_ephemeral().await?;
    let guild_id = guild(ctx)?;
    let data = ctx.data();
    let Some(poll) = db::open_poll(&data.db, guild_id).await? else {
        ctx.say("No bool poll is running.").await?;
        return Ok(());
    };
    let reason = format!("Closed early by {}.", display_name(ctx).await);
    poll::close_poll(ctx.http(), data, &poll, &reason).await?;
    ctx.say("🏁 Closed the bool poll.").await?;
    Ok(())
}

/// Look back at past bools and who showed up
#[poise::command(slash_command, guild_only)]
pub async fn history(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = guild(ctx)?;
    let polls = db::history(&ctx.data().db, guild_id, "bool", 10).await?;
    let guild_name = polls
        .first()
        .map(|p| p.guild_name.clone())
        .unwrap_or_default();
    ctx.send(CreateReply::default().embed(ui::history_embed(&guild_name, &polls, false)))
        .await?;
    Ok(())
}

// ---------------------------------------------------------------- /game

/// Open game polls whose name contains what's been typed so far.
async fn autocomplete_game(ctx: Context<'_>, partial: &str) -> Vec<String> {
    let Some(guild_id) = ctx.guild_id() else {
        return Vec::new();
    };
    let partial = partial.to_lowercase();
    db::open_game_polls(&ctx.data().db, guild_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.game)
        .filter(|g| g.to_lowercase().contains(&partial))
        .take(25)
        .collect()
}

/// Finds the open game poll a command is about: the named game, or the only one open.
/// Replies for the person and returns `None` if there isn't exactly one.
async fn pick_game_poll(ctx: Context<'_>, game: Option<String>) -> Result<Option<db::Poll>, Error> {
    let guild_id = guild(ctx)?;
    let data = ctx.data();
    let found = match game.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        Some(name) => db::open_game_poll(&data.db, guild_id, name).await?,
        None => {
            let mut open = db::open_game_polls(&data.db, guild_id).await?;
            if open.len() > 1 {
                let names: Vec<String> = open
                    .iter()
                    .map(|p| format!("**{}**", p.game_name()))
                    .collect();
                ctx.send(
                    CreateReply::default()
                        .content(format!(
                            "There's more than one game poll open ({}). Pick one with the `game` option.",
                            names.join(", ")
                        ))
                        .ephemeral(true),
                )
                .await?;
                return Ok(None);
            }
            open.pop()
        }
    };
    if found.is_none() {
        let text = match game {
            Some(name) => format!("No **{name}** poll is running. Start one with `/game start`."),
            None => "No game poll is running. Start one with `/game start`.".to_string(),
        };
        ctx.send(CreateReply::default().content(text).ephemeral(true))
            .await?;
    }
    Ok(found)
}

/// Whether the person running the command has `role`.
async fn author_has_role(ctx: Context<'_>, role: u64) -> bool {
    ctx.author_member()
        .await
        .is_some_and(|m| m.roles.iter().any(|r| r.get() == role))
}

/// Replies and returns false unless the author has the poll's game role.
async fn require_game_role(ctx: Context<'_>, poll: &db::Poll) -> Result<bool, Error> {
    let Some(role) = poll.role_id else {
        return Ok(true);
    };
    if author_has_role(ctx, role as u64).await {
        return Ok(true);
    }
    ctx.send(
        CreateReply::default()
            .content(format!(
                "🔒 Only members with the <@&{role}> role can do that for **{}**.",
                poll.game_name()
            ))
            .ephemeral(true),
    )
    .await?;
    Ok(false)
}

/// Find a day and start time the crew can play a game together
#[poise::command(
    slash_command,
    guild_only,
    rename = "game",
    subcommands("game_start", "game_status", "game_respond", "game_remind", "game_end", "game_history"),
    subcommand_required
)]
pub async fn game_cmd(_: Context<'_>) -> Result<(), Error> {
    Ok(())
}

/// DM everyone with a role and ask which days and start times they can play
#[poise::command(slash_command, guild_only, rename = "start")]
pub async fn game_start(
    ctx: Context<'_>,
    #[description = "The game, like Valorant or Lethal Company"]
    #[max_length = 50]
    game: String,
    #[description = "Who to ask: everyone with this role gets a DM"] role: serenity::Role,
    #[description = "Which week to plan (default: this week, or next week on weekends)"]
    week: Option<WeekChoice>,
    #[description = "People needed on the same day and time (default from MIN_GAMERS)"]
    #[min = 2]
    #[max = 25]
    min_players: Option<u8>,
    #[description = "Optional note for the invite, like the mode or the plan"]
    #[max_length = 200]
    note: Option<String>,
) -> Result<(), Error> {
    let game = game.trim().to_string();
    if game.is_empty() {
        ctx.send(CreateReply::default().content("Give the game a name.").ephemeral(true))
            .await?;
        return Ok(());
    }
    if !author_has_role(ctx, role.id.get()).await {
        ctx.send(
            CreateReply::default()
                .content(format!(
                    "🔒 You need the <@&{}> role yourself to start a poll for it.",
                    role.id
                ))
                .ephemeral(true),
        )
        .await?;
        return Ok(());
    }
    ctx.defer_ephemeral().await?;
    let guild_id = guild(ctx)?;
    let name = display_name(ctx).await;
    let report = poll::start_poll(
        ctx.http(),
        ctx.data(),
        guild_id,
        Some((ctx.author().id, name)),
        week,
        note,
        Some(poll::GameStart {
            name: game.clone(),
            role: role.id,
            min_people: min_players.map(usize::from),
        }),
    )
    .await?;

    let cfg = &ctx.data().config;
    let mut lines = vec![format!(
        "🎮 Asked **{}** people when they can play **{game}** on **{}**.",
        report.invited,
        week::list(&report.poll.days())
    )];
    if !report.dm_failed.is_empty() {
        let ids: Vec<u64> = report.dm_failed.iter().map(|u| u.get()).collect();
        lines.push(format!(
            "⚠️ I couldn't DM {} (DMs closed?). They can answer with `/game respond`.",
            discord::mentions(&ids, 1500)
        ));
    }
    if !report.announced {
        lines.push(format!(
            "⚠️ I couldn't find a **#{}** channel, so updates won't be posted anywhere. \
             Create it (or set `GAMING_CHANNEL`) and make sure I can post there.",
            cfg.gaming_channel
        ));
    }
    ctx.send(CreateReply::default().content(lines.join("\n")).ephemeral(true))
        .await?;
    Ok(())
}

/// See who can play when
#[poise::command(slash_command, guild_only, rename = "status")]
pub async fn game_status(
    ctx: Context<'_>,
    #[description = "Which game (only needed if more than one poll is open)"]
    #[autocomplete = "autocomplete_game"]
    game: Option<String>,
) -> Result<(), Error> {
    let Some(poll) = pick_game_poll(ctx, game).await? else {
        return Ok(());
    };
    let data = ctx.data();
    let answers = db::responses(&data.db, poll.id).await?;
    let invitees = db::invitees(&data.db, poll.id).await?;
    ctx.send(CreateReply::default().embed(ui::status_embed(&poll, &answers, &invitees, &data.config)))
        .await?;
    Ok(())
}

/// Pick or change your times right here (handy if your DMs are closed)
#[poise::command(slash_command, guild_only, rename = "respond")]
pub async fn game_respond(
    ctx: Context<'_>,
    #[description = "Which game (only needed if more than one poll is open)"]
    #[autocomplete = "autocomplete_game"]
    game: Option<String>,
) -> Result<(), Error> {
    let Some(poll) = pick_game_poll(ctx, game).await? else {
        return Ok(());
    };
    if !require_game_role(ctx, &poll).await? {
        return Ok(());
    }
    let data = ctx.data();
    let answer = db::response(&data.db, poll.id, ctx.author().id).await?;
    ctx.send(
        CreateReply::default()
            .embed(ui::invite_embed(&poll, answer.as_deref(), false, &data.config))
            .components(ui::picker(&poll, answer.as_deref(), None))
            .ephemeral(true),
    )
    .await?;
    Ok(())
}

/// DM a nudge to everyone who hasn't picked times yet
#[poise::command(slash_command, guild_only, rename = "remind")]
pub async fn game_remind(
    ctx: Context<'_>,
    #[description = "Which game (only needed if more than one poll is open)"]
    #[autocomplete = "autocomplete_game"]
    game: Option<String>,
) -> Result<(), Error> {
    let Some(poll) = pick_game_poll(ctx, game).await? else {
        return Ok(());
    };
    if !require_game_role(ctx, &poll).await? {
        return Ok(());
    }
    ctx.defer_ephemeral().await?;
    let (sent, failed) = poll::remind(ctx.http(), ctx.data(), &poll).await?;
    let text = match (sent, failed) {
        (0, 0) => "🙌 Everyone has already answered.".to_string(),
        (sent, 0) => format!("⏰ Nudged **{sent}** people about **{}**.", poll.game_name()),
        (sent, failed) => format!(
            "⏰ Nudged **{sent}** people about **{}**. **{failed}** have DMs closed.",
            poll.game_name()
        ),
    };
    ctx.say(text).await?;
    Ok(())
}

/// Close a game poll and post a summary
#[poise::command(slash_command, guild_only, rename = "end")]
pub async fn game_end(
    ctx: Context<'_>,
    #[description = "Which game (only needed if more than one poll is open)"]
    #[autocomplete = "autocomplete_game"]
    game: Option<String>,
) -> Result<(), Error> {
    let Some(poll) = pick_game_poll(ctx, game).await? else {
        return Ok(());
    };
    if !require_game_role(ctx, &poll).await? {
        return Ok(());
    }
    ctx.defer_ephemeral().await?;
    let reason = format!("Closed early by {}.", display_name(ctx).await);
    poll::close_poll(ctx.http(), ctx.data(), &poll, &reason).await?;
    ctx.say(format!("🏁 Closed the **{}** poll.", poll.game_name()))
        .await?;
    Ok(())
}

/// Look back at past game nights and who played
#[poise::command(slash_command, guild_only, rename = "history")]
pub async fn game_history(ctx: Context<'_>) -> Result<(), Error> {
    let guild_id = guild(ctx)?;
    let polls = db::history(&ctx.data().db, guild_id, "game", 10).await?;
    let guild_name = polls
        .first()
        .map(|p| p.guild_name.clone())
        .unwrap_or_default();
    ctx.send(CreateReply::default().embed(ui::history_embed(&guild_name, &polls, true)))
        .await?;
    Ok(())
}
