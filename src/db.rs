use std::str::FromStr;

use anyhow::Result;
use chrono::{NaiveDate, Utc};
use poise::serenity_prelude::{GuildId, UserId};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::SqlitePool;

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

    pub fn confirmed(&self) -> Option<NaiveDate> {
        self.confirmed_day.as_deref().and_then(|s| s.parse().ok())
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
}

pub async fn create_poll(db: &SqlitePool, p: NewPoll<'_>) -> Result<i64> {
    let res = sqlx::query(
        "INSERT INTO polls (guild_id, guild_name, created_by, created_by_name, week_start, days, note, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id(p.guild_id.get()))
    .bind(p.guild_name)
    .bind(p.created_by)
    .bind(p.created_by_name)
    .bind(p.week_start.to_string())
    .bind(join_days(p.days))
    .bind(p.note)
    .bind(now())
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

pub async fn open_poll(db: &SqlitePool, guild: GuildId) -> Result<Option<Poll>> {
    Ok(sqlx::query_as(
        "SELECT * FROM polls WHERE guild_id = ? AND status = 'open' ORDER BY id DESC LIMIT 1",
    )
    .bind(id(guild.get()))
    .fetch_optional(db)
    .await?)
}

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
        "SELECT * FROM polls WHERE guild_id = ? AND week_start = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(id(guild.get()))
    .bind(week_start.to_string())
    .fetch_optional(db)
    .await?)
}

pub async fn history(db: &SqlitePool, guild: GuildId, limit: i64) -> Result<Vec<Poll>> {
    Ok(sqlx::query_as(
        "SELECT * FROM polls WHERE guild_id = ? AND confirmed_day IS NOT NULL
         ORDER BY confirmed_day DESC LIMIT ?",
    )
    .bind(id(guild.get()))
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
    day: Option<NaiveDate>,
    users: &[u64],
    event_id: Option<i64>,
) -> Result<()> {
    sqlx::query(
        "UPDATE polls SET confirmed_day = ?, confirmed_users = ?, event_id = ? WHERE id = ?",
    )
    .bind(day.map(|d| d.to_string()))
    .bind(day.map(|_| join_ids(users)))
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
pub async fn responses(db: &SqlitePool, poll_id: i64) -> Result<Vec<(u64, Vec<NaiveDate>)>> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT user_id, days FROM responses WHERE poll_id = ? ORDER BY responded_at, rowid",
    )
    .bind(poll_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(u, days)| (u as u64, parse_days(&days)))
        .collect())
}

pub async fn response(db: &SqlitePool, poll_id: i64, user: UserId) -> Result<Option<Vec<NaiveDate>>> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT days FROM responses WHERE poll_id = ? AND user_id = ?")
            .bind(poll_id)
            .bind(id(user.get()))
            .fetch_optional(db)
            .await?;
    Ok(row.map(|(days,)| parse_days(&days)))
}

/// Saves an answer and returns the previous one, if there was one.
pub async fn upsert_response(
    db: &SqlitePool,
    poll_id: i64,
    user: UserId,
    days: &[NaiveDate],
) -> Result<Option<Vec<NaiveDate>>> {
    let previous = response(db, poll_id, user).await?;
    let ts = now();
    sqlx::query(
        "INSERT INTO responses (poll_id, user_id, days, responded_at, updated_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (poll_id, user_id) DO UPDATE SET days = excluded.days, updated_at = excluded.updated_at",
    )
    .bind(poll_id)
    .bind(id(user.get()))
    .bind(join_days(days))
    .bind(ts)
    .bind(ts)
    .execute(db)
    .await?;
    Ok(previous)
}
