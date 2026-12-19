-- Game nights: polls that pick a day *and* a start time for one game.
--
-- Answers for these polls store slots like `2026-12-09T20:00` in responses.days;
-- bool answers keep storing plain dates.
ALTER TABLE polls ADD COLUMN kind TEXT NOT NULL DEFAULT 'bool';   -- bool | game
ALTER TABLE polls ADD COLUMN game TEXT;                           -- game name, for game polls
ALTER TABLE polls ADD COLUMN role_id INTEGER;                     -- role that was asked, for game polls
ALTER TABLE polls ADD COLUMN times TEXT;                          -- comma-separated HH:MM start times offered
ALTER TABLE polls ADD COLUMN min_people INTEGER;                  -- overrides the configured minimum
ALTER TABLE polls ADD COLUMN confirmed_time TEXT;                 -- HH:MM once a game time is locked in

CREATE INDEX IF NOT EXISTS polls_guild_kind_status ON polls (guild_id, kind, status);
