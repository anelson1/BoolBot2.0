use poise::serenity_prelude::GuildId;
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
            .components(ui::invite_components(&poll, answer.as_deref()))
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
    let polls = db::history(&ctx.data().db, guild_id, 10).await?;
    let guild_name = polls
        .first()
        .map(|p| p.guild_name.clone())
        .unwrap_or_default();
    ctx.send(CreateReply::default().embed(ui::history_embed(&guild_name, &polls)))
        .await?;
    Ok(())
}
