-- One row per weekly "when can you bool?" poll.
CREATE TABLE IF NOT EXISTS polls (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    guild_id        INTEGER NOT NULL,
    guild_name      TEXT    NOT NULL,
    created_by      INTEGER NOT NULL,          -- 0 when the scheduler started it
    created_by_name TEXT    NOT NULL,
    week_start      TEXT    NOT NULL,          -- ISO date of that week's Monday
    days            TEXT    NOT NULL,          -- comma-separated ISO dates offered
    note            TEXT,
    status          TEXT    NOT NULL DEFAULT 'open',  -- open | closed
    confirmed_day   TEXT,                      -- ISO date once a bool is locked in
    confirmed_users TEXT,                      -- comma-separated user ids
    event_id        INTEGER,                   -- Discord scheduled event, if created
    reminded        INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL           -- unix seconds
);

CREATE INDEX IF NOT EXISTS polls_guild_status ON polls (guild_id, status);

-- Everyone who was asked (or answered via /bool respond).
CREATE TABLE IF NOT EXISTS invites (
    poll_id INTEGER NOT NULL REFERENCES polls (id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL,
    dm_ok   INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (poll_id, user_id)
);

-- Each person's current answer. Empty `days` means "can't make it".
CREATE TABLE IF NOT EXISTS responses (
    poll_id      INTEGER NOT NULL REFERENCES polls (id) ON DELETE CASCADE,
    user_id      INTEGER NOT NULL,
    days         TEXT    NOT NULL,
    responded_at INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    PRIMARY KEY (poll_id, user_id)
);
