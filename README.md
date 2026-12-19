# BoolBot 2.0

A Discord bot that finds the day the crew can hang out (bool), and the day and start time
the crew can play a game together (game nights). It's a Rust rewrite of
[anelson1/boolbot](https://github.com/anelson1/boolbot), built on [poise](https://github.com/serenity-rs/poise)
and [serenity](https://github.com/serenity-rs/serenity), with SQLite for storage.

## How it works

1. **Ask.** `/bool start` (or the weekly auto-poll) DMs everyone with the **boolin** role. Each DM has a
   day picker for the week (multi-select, one option per remaining day) and a **Can't make it** button.
2. **Collect.** Each answer is posted to **#boolin_updates** with a live tally:
   ```
   ✅ @alex can bool on Tue 8 · Fri 11
   Tally: 3/6 answered
   `Tue 8 ` ▰▰▱ 2  @alex @sam
   `Fri 11` ▰▰▰ 3 ✅ @alex @sam @jo
   ```
   **Changing your answer:** people can change their answer as often as they like, in three ways:
   - **In the DM:** pick again from the menu, or hit **Can't make it**. The DM updates in place to show your current answer.
   - **In #boolin_updates:** every post has a **📅 Pick / change my days** button. It opens a private
     picker with your current answer preselected.
   - **Anywhere in the server:** `/bool respond` opens the same private picker.

   Each change is posted as "🔁 @alex changed their days to …", and the bool is re-checked.
3. **Confirm.** When **3** people (`MIN_BOOLERS`) share a day, the earliest such day is locked in.
   The bot pings everyone on the roster, posts a Discord timestamp that shows in each person's
   own time zone, and creates a **Discord scheduled event** so people get Discord's own reminders.

After a bool is locked in:

- **Late joiners** who add that day are added to the roster, with a "👥 Roster update" post.
- **The day stays put** while it still has enough people, even if an earlier day fills up later.
  This keeps plans from shifting under people.
- **If people drop out** and the day falls below the threshold, the bool moves to the next earliest
  day that has enough people. If no day does, it's cancelled. Both get posted, and the event is moved or deleted.

## Game nights

`/game start game:Valorant role:@valorant` plans a session for one game. It works like a bool,
except people pick **start times**, and a session is locked in once **3** people (`MIN_GAMERS`,
or `min_players` on the command) pick the same day **and** start time.

1. **Ask.** Everyone with the role you name gets a DM. Each day has its own dropdown of start times
   (`GAME_TIMES`, e.g. 6pm to 10pm on the hour). Discord fits 4 dropdowns in a message, so
   **Weekdays** / **Weekend** buttons switch between Mon–Thu and Fri–Sun:
   ```
   🎮 When can you play Valorant this week?
   [ Monday, December 14: 7 PM, 9 PM        ▾ ]
   [ Tuesday, December 15: pick start times  ▾ ]
   [ Wednesday, December 16: 8 PM           ▾ ]
   [ Thursday, December 17: pick start times ▾ ]
   [ Weekdays ✓ ] [ Weekend ] [ 😔 Can't play this week ]
   ```
   Picks save as you go and stay selected when you come back. The DM shows times in the
   server's `TIMEZONE`, plus a Discord timestamp that converts the first time to your own zone.
2. **Collect.** Answers go to **#gaming** (`GAMING_CHANNEL`) with a tally of every slot someone
   picked. Since filling in a week means touching several dropdowns, the bot waits until you've
   stopped changing your picks for ~20 seconds and then posts one update for you, not one per dropdown.
3. **Confirm.** The earliest day + start time with enough people wins:
   "🎮 We're gaming! **Valorant** on **Wed, Dec 16 8 PM**: @a @b @c", with a Discord timestamp
   and a scheduled event (`GAME_EVENT_HOURS` long).

Roster updates, moves and cancellations work exactly like bools. Several games can have polls
open at once; starting a new poll for the same game closes the old one.

## Commands

| Command | Who | What it does |
|---|---|---|
| `/bool start [week] [note]` | boolin role | DM everyone with the role. `week` is *This week* or *Next week*. The default is this week, or next week on Sat/Sun. `note` is added to the invite. |
| `/bool respond` | boolin role | Pick or change your days in the server (private message), for people with DMs closed. |
| `/bool status` | anyone | Tally of who can make which day, who can't, and who hasn't answered. |
| `/bool remind` | boolin role | DM a nudge to everyone who hasn't answered. |
| `/bool end` | boolin role | Close the poll early and post a summary. |
| `/bool history` | anyone | The last 10 bools and who was in. |

| `/game start game role [week] [min_players] [note]` | anyone with `role` | DM everyone with `role` and ask which days and start times they can play `game`. |
| `/game respond [game]` | the game's role | Pick or change your times in the server (private message). |
| `/game status [game]` | anyone | Tally of who can play when. |
| `/game remind [game]` | the game's role | DM a nudge to everyone who hasn't answered. |
| `/game end [game]` | the game's role | Close a game poll early and post a summary. |
| `/game history` | anyone | The last 10 game nights and who played. |

The `game` option autocompletes from open polls and can be left out when only one is open.

Background jobs (checked every minute):

- **Auto-poll** (`AUTO_POLL="sun 18"`): starts next week's poll in every server, unless someone already did.
- **Auto-reminder** (`AUTO_REMIND_HOURS=24`): one nudge to people who haven't answered.
- **Auto-close**: a poll closes with a summary once its last day has passed.
- **Catch-up check**: every open poll is re-checked, so nothing is missed if the bot restarts mid-answer.

Auto-poll is for bools only; game polls are started by hand.

## What changed from v1

- Answers are no longer matched against weekday names. Each answer stores real dates, so this fixes
  the v1 bug where the posted bool date could be the wrong day.
- The bool day is the **earliest** day with enough people, not the most popular one.
- Picks are preselected when you reopen the menu, and you can answer with "can't make it".
- Updates show a tally, not just "X can bool on …".
- Scheduled events, Discord timestamps, auto-poll, reminders, `/bool respond` for closed DMs.
- No hardcoded server, channel or role ids. The role and channel are found by name in any server the bot is in.
- Starting a new poll closes the old one with a summary. Bool history is kept per server.

## Setup

### 1. Create the Discord application

1. Go to <https://discord.com/developers/applications> → **New Application**.
2. **Bot** tab: reset and copy the token. Under **Privileged Gateway Intents**, turn on
   **Server Members Intent**. The bot needs it to find everyone with the role.
3. **OAuth2 → URL Generator**: scopes `bot` and `applications.commands`. Bot permissions:
   - View Channels, Send Messages, Embed Links
   - Mention @everyone, @here, and All Roles (so the kickoff can ping the role)
   - Create Events and Manage Events (for scheduled events; optional)
4. Open the generated URL and add the bot to your server.

### 2. Prepare the server

- A role named **boolin**, given to everyone who should get the DM.
- A text channel named **#boolin_updates** the bot can post in.
- For game nights: a text channel named **#gaming**, and a role per game (or one shared gamer role).

The names can be changed with `BOOL_ROLE`, `UPDATES_CHANNEL` and `GAMING_CHANNEL`.

### 3. Run it

```powershell
Copy-Item .env.example .env   # then paste your token into .env
cargo run --release
```

The database file is created and migrated automatically on first run.

Global slash commands can take a while to show up the first time. While testing, set `DEV_GUILD_ID` to
your server's id so commands register there right away.

#### Docker

```sh
docker build -t boolbot .
docker run -d --name boolbot --env-file .env -v boolbot-data:/data boolbot
```

## Configuration

All settings are environment variables. They can also go in `.env`, as shown in [.env.example](.env.example).

| Variable | Default | Meaning |
|---|---|---|
| `DISCORD_TOKEN` | *(required)* | Bot token |
| `DATABASE_URL` | `sqlite://boolbot.db` | SQLite database |
| `BOOL_ROLE` | `boolin` | Role that gets invited |
| `UPDATES_CHANNEL` | `boolin_updates` | Channel for answers and confirmations |
| `MIN_BOOLERS` | `3` | People needed on the same day |
| `TIMEZONE` | `America/New_York` | IANA zone used for "today", auto-poll, and bool time |
| `BOOL_TIME` | `16:00` | Bool start time, used for the event and timestamps |
| `EVENT_DURATION_HOURS` | `4` | Event length |
| `CREATE_EVENTS` | `true` | Create Discord scheduled events |
| `EVENT_LOCATION` | `TBD` | Location shown on the event |
| `AUTO_POLL` | *(off)* | e.g. `sun 18` = start next week's poll Sundays at 6pm |
| `AUTO_REMIND_HOURS` | `24` | Hours before nudging people who haven't answered (`0` = off) |
| `GAMING_CHANNEL` | `gaming` | Channel for game-night answers and announcements |
| `GAME_TIMES` | `18:00,19:00,20:00,21:00,22:00` | Start times offered in the game picker (HH:MM, max 25) |
| `MIN_GAMERS` | `3` | People needed on the same day and start time |
| `GAME_EVENT_HOURS` | `3` | Game-night event length |
| `DEV_GUILD_ID` | *(unset)* | Register commands to one server right away |
| `RUST_LOG` | `info,serenity=warn` | Log level |

## Development

```powershell
cargo test     # scheduling logic, date handling, config parsing, storage
cargo clippy
```

Code map:

- `src/tally.rs`: pure "which slot wins" logic (a slot is a day, or a day + start time), unit tested
- `src/week.rs`: which days to offer, and date formatting
- `src/poll.rs`: the lifecycle: start, record answers, confirm, move, cancel, remind, close
- `src/ui.rs`: every embed and component
- `src/commands.rs`: slash commands (`/bool` and `/game`)
- `src/scheduler.rs`: auto-poll, reminders, auto-close
- `src/db.rs` and `migrations/`: SQLite storage
