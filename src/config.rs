use std::env;

use anyhow::{anyhow, Context as _, Result};
use chrono::{NaiveTime, Weekday};
use chrono_tz::Tz;
use poise::serenity_prelude::GuildId;

/// Runtime settings, read from the environment (or a `.env` file).
#[derive(Debug, Clone)]
pub struct Config {
    pub token: String,
    pub database_url: String,
    /// Members with this role get the weekly DM.
    pub role_name: String,
    /// Text channel where answers and confirmations are posted.
    pub updates_channel: String,
    /// How many people must share a day before the bool is locked in.
    pub min_boolers: usize,
    pub timezone: Tz,
    /// Start time of a bool, used for the scheduled event and timestamps.
    pub bool_time: NaiveTime,
    pub event_hours: i64,
    pub create_events: bool,
    pub event_location: String,
    /// Start a poll automatically every week on this day and hour (local time).
    pub auto_poll: Option<(Weekday, u32)>,
    /// DM people who haven't answered this many hours after a poll starts. 0 = off.
    pub auto_remind_hours: i64,
    /// Register slash commands to this guild only (instant updates while developing).
    pub dev_guild: Option<GuildId>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            token: env::var("DISCORD_TOKEN").context("DISCORD_TOKEN is not set")?,
            database_url: var_or("DATABASE_URL", "sqlite://boolbot.db"),
            role_name: var_or("BOOL_ROLE", "boolin"),
            updates_channel: var_or("UPDATES_CHANNEL", "boolin_updates")
                .trim_start_matches('#')
                .to_string(),
            min_boolers: var_or("MIN_BOOLERS", "3")
                .parse::<usize>()
                .context("MIN_BOOLERS must be a number")?
                .max(1),
            timezone: var_or("TIMEZONE", "America/New_York")
                .parse::<Tz>()
                .map_err(|e| anyhow!("TIMEZONE is not a valid IANA zone: {e}"))?,
            bool_time: NaiveTime::parse_from_str(&var_or("BOOL_TIME", "16:00"), "%H:%M")
                .context("BOOL_TIME must look like 16:00")?,
            event_hours: var_or("EVENT_DURATION_HOURS", "4")
                .parse()
                .context("EVENT_DURATION_HOURS must be a number")?,
            create_events: parse_flag(&var_or("CREATE_EVENTS", "true")),
            event_location: var_or("EVENT_LOCATION", "TBD"),
            auto_poll: parse_auto_poll(env::var("AUTO_POLL").ok())?,
            auto_remind_hours: var_or("AUTO_REMIND_HOURS", "24")
                .parse()
                .context("AUTO_REMIND_HOURS must be a number")?,
            dev_guild: env::var("DEV_GUILD_ID")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().parse::<u64>())
                .transpose()
                .context("DEV_GUILD_ID must be a numeric id")?
                .map(GuildId::new),
        })
    }
}

fn var_or(key: &str, default: &str) -> String {
    env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn parse_flag(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

/// `AUTO_POLL="sun 18"` → every Sunday at 18:00. Empty or "off" disables it.
fn parse_auto_poll(raw: Option<String>) -> Result<Option<(Weekday, u32)>> {
    let Some(raw) = raw.map(|r| r.trim().to_string()).filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    if raw.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    let (day, hour) = raw
        .split_once(char::is_whitespace)
        .ok_or_else(|| anyhow!("AUTO_POLL must look like \"sun 18\""))?;
    let day: Weekday = day
        .parse()
        .map_err(|_| anyhow!("AUTO_POLL has an unknown weekday: {day}"))?;
    let hour: u32 = hour.trim().parse().context("AUTO_POLL hour must be 0-23")?;
    anyhow::ensure!(hour < 24, "AUTO_POLL hour must be 0-23");
    Ok(Some((day, hour)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_poll_parses() {
        assert_eq!(
            parse_auto_poll(Some("sun 18".into())).unwrap(),
            Some((Weekday::Sun, 18))
        );
        assert_eq!(
            parse_auto_poll(Some("Monday 9".into())).unwrap(),
            Some((Weekday::Mon, 9))
        );
        assert_eq!(parse_auto_poll(Some("off".into())).unwrap(), None);
        assert_eq!(parse_auto_poll(None).unwrap(), None);
        assert!(parse_auto_poll(Some("sun 25".into())).is_err());
        assert!(parse_auto_poll(Some("funday 3".into())).is_err());
    }
}
