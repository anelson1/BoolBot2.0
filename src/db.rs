use std::str::FromStr;

use anyhow::Result;
use chrono::{NaiveDate, NaiveTime, Utc};
use poise::serenity_prelude::{GuildId, UserId};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

use crate::config::Config;
use crate::tally::Slot;

pub async fn connect(url: &str) -> Result<SqlitePool> {
    let options = SqliteConnectOptions::from_str(url)?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

fn now() -> i64 {
    Utc::now().timestamp()
}

fn id(v: u64) -> i64 {
    v as i64
}

pub fn parse_days(s: &str) -> Vec<NaiveDate> {
    s.split(',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect()
}

pub fn join_days(days: &[NaiveDate]) -> String {
    days.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(",")
}

pub fn parse_slots(s: &str) -> Vec<Slot> {
    s.split(',').filter_map(Slot::parse).collect()
}

pub fn join_slots(slots: &[Slot]) -> String {
    slots.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(",")
}

pub fn parse_times(s: &str) -> Vec<NaiveTime> {
    s.split(',')
        .filter_map(|t| NaiveTime::parse_from_str(t, "%H:%M").ok())
        .collect()
}

pub fn join_times(times: &[NaiveTime]) -> String {
    times
        .iter()
        .map(|t| t.format("%H:%M").to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_ids(s: &str) -> Vec<u64> {
    s.split(',').filter_map(|p| p.parse().ok()).collect()
}

fn join_ids(ids: &[u64]) -> String {
    ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Poll {
    pub id: i64,
    pub guild_id: i64,
    pub guild_name: String,
    /// User id of whoever started it (0 for the scheduler). Kept for auditing.
    #[allow(dead_code)]
    pub created_by: i64,
    pub created_by_name: String,
    pub week_start: String,
    pub days: String,
    pub note: Option<String>,
    pub status: String,
    pub confirmed_day: Option<String>,
    pub confirmed_users: Option<String>,
    pub event_id: Option<i64>,
    pub reminded: bool,
    pub created_at: i64,
    /// `bool` or `game`.
    pub kind: String,
    pub game: Option<String>,
    pub role_id: Option<i64>,
    pub times: Option<String>,
    pub min_people: Option<i64>,
    pub confirmed_time: Option<String>,
}

impl Poll {
    pub fn guild(&self) -> GuildId {
        GuildId::new(self.guild_id as u64)
    }

    pub fn days(&self) -> Vec<NaiveDate> {
        parse_days(&self.days)
    }

    pub fn week_start(&self) -> NaiveDate {
        self.week_start
            .parse()
            .unwrap_or_else(|_| self.days().first().copied().unwrap_or_default())
    }

    pub fn is_open(&self) -> bool {
        self.status == "open"
    }

    pub fn is_game(&self) -> bool {
        self.kind == "game"
    }

    /// The game's name, or "the bool" for bool polls.
    pub fn game_name(&self) -> &str {
        self.game.as_deref().unwrap_or("the bool")
    }

    /// Start times offered (game polls only).
    pub fn times(&self) -> Vec<NaiveTime> {
        self.times.as_deref().map(parse_times).unwrap_or_default()
    }

    /// Everything people can pick: each day for bools, each day × start time for games.
    pub fn slots(&self) -> Vec<Slot> {
        let days = self.days();
        if !self.is_game() {
            return days.into_iter().map(Slot::day).collect();
        }
        let times = self.times();
        days.into_iter()
            .flat_map(|day| times.iter().map(move |t| Slot::at(day, *t)))
            .collect()
    }

    /// People needed on the same slot to lock it in.
    pub fn min(&self, cfg: &Config) -> usize {
        match self.min_people {
            Some(n) if n > 0 => n as usize,
            _ if self.is_game() => cfg.min_gamers,
            _ => cfg.min_boolers,
        }
    }

    /// Channel name (without `#`) where this poll's updates go.
    pub fn channel<'a>(&self, cfg: &'a Config) -> &'a str {
        if self.is_game() {
            &cfg.gaming_channel
        } else {
            &cfg.updates_channel
        }
    }

    /// The locked-in day, if any.
    pub fn confirmed(&self) -> Option<NaiveDate> {
        self.confirmed_day.as_deref().and_then(|s| s.parse().ok())
    }

    /// The locked-in slot (day, plus start time for games), if any.
    pub fn confirmed_slot(&self) -> Option<Slot> {
        let day = self.confirmed()?;
        let time = self
            .confirmed_time
            .as_deref()
            .and_then(|t| NaiveTime::parse_from_str(t, "%H:%M").ok());
        Some(Slot { day, time })
    }

    pub fn confirmed_users(&self) -> Vec<u64> {
        self.confirmed_users.as_deref().map(parse_ids).unwrap_or_default()
    }
}

pub struct NewPoll<'a> {
    pub guild_id: GuildId,
    pub guild_name: &'a str,
    pub created_by: i64,
    pub created_by_name: &'a str,
    pub week_start: NaiveDate,
    pub days: &'a [NaiveDate],
    pub note: Option<&'a str>,
    pub game: Option<GameSpec<'a>>,
}

/// What makes a poll a game-night poll.
pub struct GameSpec<'a> {
    pub name: &'a str,
    pub role: u64,
    pub times: &'a [NaiveTime],
    pub min_people: Option<usize>,
}

pub async fn create_poll(db: &SqlitePool, p: NewPoll<'_>) -> Result<i64> {
    let res = sqlx::query(
        "INSERT INTO polls (guild_id, guild_name, created_by, created_by_name, week_start, days, note, created_at,
                            kind, game, role_id, times, min_people)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id(p.guild_id.get()))
    .bind(p.guild_name)
    .bind(p.created_by)
    .bind(p.created_by_name)
    .bind(p.week_start.to_string())
    .bind(join_days(p.days))
    .bind(p.note)
    .bind(now())
    .bind(if p.game.is_some() { "game" } else { "bool" })
    .bind(p.game.as_ref().map(|g| g.name))
    .bind(p.game.as_ref().map(|g| id(g.role)))
    .bind(p.game.as_ref().map(|g| join_times(g.times)))
    .bind(p.game.as_ref().and_then(|g| g.min_people).map(|n| n as i64))
    .execute(db)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn get_poll(db: &SqlitePool, poll_id: i64) -> Result<Option<Poll>> {
    Ok(sqlx::query_as("SELECT * FROM polls WHERE id = ?")
        .bind(poll_id)
        .fetch_optional(db)
        .await?)
}

/// The open bool poll in `guild`, if any.
pub async fn open_poll(db: &SqlitePool, guild: GuildId) -> Result<Option<Poll>> {
    Ok(sqlx::query_as(
        "SELECT * FROM polls WHERE guild_id = ? AND kind = 'bool' AND status = 'open'
         ORDER BY id DESC LIMIT 1",
    )
    .bind(id(guild.get()))
    .fetch_optional(db)
    .await?)
}

/// Open game polls in `guild`, newest first.
pub async fn open_game_polls(db: &SqlitePool, guild: GuildId) -> Result<Vec<Poll>> {
    Ok(sqlx::query_as(
        "SELECT * FROM polls WHERE guild_id = ? AND kind = 'game' AND status = 'open' ORDER BY id DESC",
    )
    .bind(id(guild.get()))
    .fetch_all(db)
    .await?)
}

/// The open poll for one game (name matched case-insensitively).
pub async fn open_game_poll(db: &SqlitePool, guild: GuildId, game: &str) -> Result<Option<Poll>> {
    Ok(sqlx::query_as(
        "SELECT * FROM polls WHERE guild_id = ? AND kind = 'game' AND status = 'open'
         AND lower(game) = lower(?) ORDER BY id DESC LIMIT 1",
    )
    .bind(id(guild.get()))
    .bind(game.trim())
    .fetch_optional(db)
    .await?)
}

/// Every open poll of any kind, in any guild (for the scheduler).
pub async fn open_polls(db: &SqlitePool) -> Result<Vec<Poll>> {
    Ok(sqlx::query_as("SELECT * FROM polls WHERE status = 'open'")
        .fetch_all(db)
        .await?)
}

pub async fn poll_for_week(
    db: &SqlitePool,
    guild: GuildId,
    week_start: NaiveDate,
) -> Result<Option<Poll>> {
    Ok(sqlx::query_as(
        "SELECT * FROM polls WHERE guild_id = ? AND kind = 'bool' AND week_start = ?
         ORDER BY id DESC LIMIT 1",
    )
    .bind(id(guild.get()))
    .bind(week_start.to_string())
    .fetch_optional(db)
    .await?)
}

/// Past polls of `kind` that got locked in, newest first.
pub async fn history(db: &SqlitePool, guild: GuildId, kind: &str, limit: i64) -> Result<Vec<Poll>> {
    Ok(sqlx::query_as(
        "SELECT * FROM polls WHERE guild_id = ? AND kind = ? AND confirmed_day IS NOT NULL
         ORDER BY confirmed_day DESC, confirmed_time DESC LIMIT ?",
    )
    .bind(id(guild.get()))
    .bind(kind)
    .bind(limit)
    .fetch_all(db)
    .await?)
}

pub async fn set_status(db: &SqlitePool, poll_id: i64, status: &str) -> Result<()> {
    sqlx::query("UPDATE polls SET status = ? WHERE id = ?")
        .bind(status)
        .bind(poll_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn mark_reminded(db: &SqlitePool, poll_id: i64) -> Result<()> {
    sqlx::query("UPDATE polls SET reminded = 1 WHERE id = ?")
        .bind(poll_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_confirmation(
    db: &SqlitePool,
    poll_id: i64,
    slot: Option<Slot>,
    users: &[u64],
    event_id: Option<i64>,
) -> Result<()> {
    sqlx::query(
        "UPDATE polls SET confirmed_day = ?, confirmed_time = ?, confirmed_users = ?, event_id = ?
         WHERE id = ?",
    )
    .bind(slot.map(|s| s.day.to_string()))
    .bind(slot.and_then(|s| s.time).map(|t| t.format("%H:%M").to_string()))
    .bind(slot.map(|_| join_ids(users)))
    .bind(event_id)
    .bind(poll_id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn add_invite(db: &SqlitePool, poll_id: i64, user: UserId, dm_ok: bool) -> Result<()> {
    sqlx::query(
        "INSERT INTO invites (poll_id, user_id, dm_ok) VALUES (?, ?, ?)
         ON CONFLICT (poll_id, user_id) DO UPDATE SET dm_ok = excluded.dm_ok",
    )
    .bind(poll_id)
    .bind(id(user.get()))
    .bind(dm_ok)
    .execute(db)
    .await?;
    Ok(())
}

/// Adds someone who answered without being DM'd (e.g. via `/bool respond`).
pub async fn ensure_invite(db: &SqlitePool, poll_id: i64, user: UserId) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO invites (poll_id, user_id, dm_ok) VALUES (?, ?, 1)")
        .bind(poll_id)
        .bind(id(user.get()))
        .execute(db)
        .await?;
    Ok(())
}

pub async fn invitees(db: &SqlitePool, poll_id: i64) -> Result<Vec<u64>> {
    let rows: Vec<(i64,)> =
        sqlx::query_as("SELECT user_id FROM invites WHERE poll_id = ? ORDER BY rowid")
            .bind(poll_id)
            .fetch_all(db)
            .await?;
    Ok(rows.into_iter().map(|(u,)| u as u64).collect())
}

/// Every answer for a poll, in the order people first answered.
pub async fn responses(db: &SqlitePool, poll_id: i64) -> Result<Vec<(u64, Vec<Slot>)>> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT user_id, days FROM responses WHERE poll_id = ? ORDER BY responded_at, rowid",
    )
    .bind(poll_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(u, slots)| (u as u64, parse_slots(&slots)))
        .collect())
}

pub async fn response(db: &SqlitePool, poll_id: i64, user: UserId) -> Result<Option<Vec<Slot>>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT days FROM responses WHERE poll_id = ? AND user_id = ?")
            .bind(poll_id)
            .bind(id(user.get()))
            .fetch_optional(db)
            .await?;
    Ok(row.map(|(slots,)| parse_slots(&slots)))
}

/// Saves an answer and returns the previous one, if there was one.
pub async fn upsert_response(
    db: &SqlitePool,
    poll_id: i64,
    user: UserId,
    slots: &[Slot],
) -> Result<Option<Vec<Slot>>> {
    let previous = response(db, poll_id, user).await?;
    let ts = now();
    sqlx::query(
        "INSERT INTO responses (poll_id, user_id, days, responded_at, updated_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (poll_id, user_id) DO UPDATE SET days = excluded.days, updated_at = excluded.updated_at",
    )
    .bind(poll_id)
    .bind(id(user.get()))
    .bind(join_slots(slots))
    .bind(ts)
    .bind(ts)
    .execute(db)
    .await?;
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> NaiveTime {
        NaiveTime::parse_from_str(s, "%H:%M").unwrap()
    }

    #[tokio::test]
    async fn game_polls_store_slots() -> Result<()> {
        let path = std::env::temp_dir().join(format!("boolbot-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let db = connect(&format!("sqlite://{}", path.display())).await?;
        let guild = GuildId::new(1);
        let days: Vec<NaiveDate> = vec!["2026-12-16".parse()?, "2026-12-19".parse()?];
        let times = [t("19:00"), t("20:30")];

        let bool_id = create_poll(
            &db,
            NewPoll {
                guild_id: guild,
                guild_name: "G",
                created_by: 0,
                created_by_name: "BoolBot",
                week_start: "2026-12-14".parse()?,
                days: &days,
                note: None,
                game: None,
            },
        )
        .await?;
        let game_id = create_poll(
            &db,
            NewPoll {
                guild_id: guild,
                guild_name: "G",
                created_by: 0,
                created_by_name: "BoolBot",
                week_start: "2026-12-14".parse()?,
                days: &days,
                note: None,
                game: Some(GameSpec {
                    name: "Valorant",
                    role: 99,
                    times: &times,
                    min_people: Some(4),
                }),
            },
        )
        .await?;

        // Bool and game polls don't get in each other's way.
        assert_eq!(open_poll(&db, guild).await?.map(|p| p.id), Some(bool_id));
        let game = open_game_poll(&db, guild, " valorant ").await?.expect("found by name");
        assert_eq!(game.id, game_id);
        assert!(game.is_game());
        assert_eq!(game.role_id, Some(99));
        assert_eq!(game.slots().len(), 4);
        let bool_poll = get_poll(&db, bool_id).await?.unwrap();
        assert_eq!(bool_poll.slots(), days.iter().map(|d| Slot::day(*d)).collect::<Vec<_>>());

        let picked = vec![Slot::at(days[0], t("20:30")), Slot::at(days[1], t("19:00"))];
        assert_eq!(upsert_response(&db, game_id, UserId::new(5), &picked).await?, None);
        assert_eq!(response(&db, game_id, UserId::new(5)).await?, Some(picked.clone()));

        set_confirmation(&db, game_id, Some(picked[0]), &[5, 6, 7], None).await?;
        let game = get_poll(&db, game_id).await?.unwrap();
        assert_eq!(game.confirmed_slot(), Some(picked[0]));
        assert_eq!(game.confirmed_users(), vec![5, 6, 7]);
        assert_eq!(history(&db, guild, "game", 10).await?.len(), 1);
        assert_eq!(history(&db, guild, "bool", 10).await?.len(), 0);

        db.close().await;
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    #[tokio::test]
    async fn upgrades_a_v2_0_database() -> Result<()> {
        let path = std::env::temp_dir().join(format!("boolbot-upgrade-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let url = format!("sqlite://{}", path.display());

        // A database as 2.0.0 left it: only the first migration, with a bool answer in it.
        let old = SqlitePoolOptions::new()
            .connect_with(SqliteConnectOptions::from_str(&url)?.create_if_missing(true))
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0001_init.sql")).execute(&old).await?;
        sqlx::query(
            "INSERT INTO polls (guild_id, guild_name, created_by, created_by_name, week_start, days, created_at, confirmed_day, confirmed_users)
             VALUES (1, 'G', 0, 'BoolBot', '2026-12-07', '2026-12-09,2026-12-10', 0, '2026-12-09', '5,6,7')",
        )
        .execute(&old)
        .await?;
        sqlx::query("INSERT INTO responses VALUES (1, 5, '2026-12-09,2026-12-10', 0, 0)")
            .execute(&old)
            .await?;
        old.close().await;

        let db = connect(&url).await?;
        let poll = get_poll(&db, 1).await?.expect("old poll survives");
        assert_eq!(poll.kind, "bool");
        assert_eq!(poll.confirmed_slot(), Some(Slot::day("2026-12-09".parse()?)));
        assert_eq!(
            response(&db, 1, UserId::new(5)).await?,
            Some(vec![Slot::day("2026-12-09".parse()?), Slot::day("2026-12-10".parse()?)])
        );
        assert_eq!(history(&db, GuildId::new(1), "bool", 10).await?.len(), 1);

        db.close().await;
        let _ = std::fs::remove_file(&path);
        Ok(())
    }
}
