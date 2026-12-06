//! Small helpers over the Discord HTTP API.

use anyhow::Result;
use poise::serenity_prelude::{
    ChannelId, ChannelType, CreateMessage, GuildId, Http, Member, Message, Role, RoleId, UserId,
};
use tracing::warn;

use crate::config::Config;

pub async fn find_role(http: &Http, guild: GuildId, name: &str) -> Result<Option<Role>> {
    let roles = guild.roles(http).await?;
    Ok(roles
        .into_values()
        .find(|r| r.name.eq_ignore_ascii_case(name)))
}

/// Every non-bot member of `guild` who has `role`.
pub async fn members_with_role(http: &Http, guild: GuildId, role: RoleId) -> Result<Vec<Member>> {
    const PAGE: u64 = 1000;
    let mut out = Vec::new();
    let mut after: Option<UserId> = None;
    loop {
        let page = guild.members(http, Some(PAGE), after).await?;
        let fetched = page.len() as u64;
        after = page.last().map(|m| m.user.id);
        out.extend(
            page.into_iter()
                .filter(|m| !m.user.bot && m.roles.contains(&role)),
        );
        if fetched < PAGE {
            break;
        }
    }
    Ok(out)
}

pub async fn find_channel(http: &Http, guild: GuildId, name: &str) -> Result<Option<ChannelId>> {
    let channels = guild.channels(http).await?;
    Ok(channels
        .into_values()
        .find(|c| {
            matches!(c.kind, ChannelType::Text | ChannelType::News)
                && c.name.eq_ignore_ascii_case(name)
        })
        .map(|c| c.id))
}

/// Posts to the updates channel. Returns `None` if the channel doesn't exist.
pub async fn post_update(
    http: &Http,
    cfg: &Config,
    guild: GuildId,
    message: CreateMessage,
) -> Result<Option<Message>> {
    match find_channel(http, guild, &cfg.updates_channel).await? {
        Some(channel) => Ok(Some(channel.send_message(http, message).await?)),
        None => {
            warn!(%guild, channel = %cfg.updates_channel, "updates channel not found, skipping post");
            Ok(None)
        }
    }
}

pub fn mention(user: u64) -> String {
    format!("<@{user}>")
}

/// Space-separated mentions, cut short with "+N more" to stay under `limit` chars.
pub fn mentions(users: &[u64], limit: usize) -> String {
    let mut out = String::new();
    for (i, user) in users.iter().enumerate() {
        let next = mention(*user);
        let rest = users.len() - i;
        let tail = format!(" +{rest} more");
        if out.len() + next.len() + 1 + tail.len() > limit {
            out.push_str(&tail);
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&next);
    }
    out
}
