//! Embeds and components. Everything people see lives here.
//!
//! Bool polls and game polls share these; wording and pickers change with
//! `poll.is_game()`.

use chrono::{Datelike, NaiveDate, NaiveTime};
use poise::serenity_prelude::{
    ButtonStyle, CreateActionRow, CreateButton, CreateEmbed, CreateEmbedFooter, CreateSelectMenu,
    CreateSelectMenuKind, CreateSelectMenuOption, Timestamp, UserId,
};

use crate::config::Config;
use crate::db::Poll;
use crate::discord::{mention, mentions};
use crate::tally::{self, Slot};
use crate::week;

pub const GOLD: u32 = 0xF5B301;
pub const GREEN: u32 = 0x57F287;
pub const RED: u32 = 0xED4245;
pub const BLURPLE: u32 = 0x5865F2;
pub const GREY: u32 = 0x99AAB5;
pub const PURPLE: u32 = 0x9B59B6;

const FIELD_MAX: usize = 1024;

// ---------------------------------------------------------------- custom ids

pub fn custom_id(action: &str, poll_id: i64) -> String {
    format!("bool:{action}:{poll_id}")
}

pub fn custom_id_arg(action: &str, poll_id: i64, arg: &str) -> String {
    format!("bool:{action}:{poll_id}:{arg}")
}

/// `bool:<action>:<poll>[:<arg>]` → (action, poll, arg).
pub fn parse_custom_id(id: &str) -> Option<(&str, i64, Option<&str>)> {
    let rest = id.strip_prefix("bool:")?;
    let (action, rest) = rest.split_once(':')?;
    let (poll, arg) = match rest.split_once(':') {
        Some((poll, arg)) => (poll, Some(arg)),
        None => (rest, None),
    };
    Some((action, poll.parse().ok()?, arg))
}

// ---------------------------------------------------------------- helpers

fn footer(poll: &Poll) -> CreateEmbedFooter {
    let bot = if poll.is_game() { "BoolBot game night" } else { "BoolBot" };
    CreateEmbedFooter::new(format!("{bot} • {}", poll.guild_name))
}

fn answer_text(poll: &Poll, answer: &[Slot]) -> String {
    match (answer.is_empty(), poll.is_game()) {
        (true, false) => "😔 Can't make it this week".to_string(),
        (true, true) => "😔 No times picked (can't play this week)".to_string(),
        (false, _) => format!("✅ {}", week::slot_list(answer)),
    }
}

/// "Wednesday, December 9" for a bool, "Wednesday, December 9 at 8 PM" for a game.
fn slot_long(slot: Slot) -> String {
    match slot.time {
        Some(t) => format!("{} at {}", week::long(slot.day), week::time_label(t)),
        None => week::long(slot.day),
    }
}

/// "Wed, Dec 9" or "Wed, Dec 9 8 PM".
fn slot_medium(slot: Slot) -> String {
    match slot.time {
        Some(t) => format!("{} {}", week::medium(slot.day), week::time_label(t)),
        None => week::medium(slot.day),
    }
}

/// A line telling people what time zone the picker's times are in, with a Discord
/// timestamp that shows the first offered time in each reader's own zone.
fn timezone_hint(poll: &Poll, cfg: &Config) -> Option<String> {
    let day = *poll.days().first()?;
    let time = *poll.times().first()?;
    let ts = week::unix_at(day, time, cfg.timezone);
    Some(format!(
        "-# Times are **{}** time. {} there is <t:{ts}:t> where you are.",
        cfg.timezone.name(),
        week::time_label(time)
    ))
}

fn times_line(poll: &Poll) -> String {
    poll.times()
        .into_iter()
        .map(week::time_label)
        .collect::<Vec<_>>()
        .join(" · ")
}

// ---------------------------------------------------------------- invites

/// The DM (or ephemeral message) that asks someone when they're free.
pub fn invite_embed(poll: &Poll, answer: Option<&[Slot]>, nudge: bool, cfg: &Config) -> CreateEmbed {
    let min = poll.min(cfg);
    let channel = poll.channel(cfg);
    let (title, description) = if poll.is_game() {
        let game = poll.game_name();
        let title = if nudge {
            format!("⏰ Still need your times for {game}!")
        } else {
            format!("🎮 When can you play {game} this week?")
        };
        let mut description = format!(
            "**{}** wants to get a **{game}** session going in **{}** for the week of **{}**.\n\n\
             Each day has its own dropdown: pick every start time you could play. \
             Use **Weekdays** / **Weekend** to switch days. Picks save as you go and you can \
             change them any time.\n\n\
             Once **{min}** people pick the same day *and* start time, it's locked in and \
             announced in **#{channel}**.",
            poll.created_by_name,
            poll.guild_name,
            week::medium(poll.week_start()),
        );
        if let Some(hint) = timezone_hint(poll, cfg) {
            description.push_str("\n\n");
            description.push_str(&hint);
        }
        (title, description)
    } else {
        let title = if nudge {
            "⏰ Still need your days for the bool!".to_string()
        } else {
            "🍻 Are you down to bool this week?".to_string()
        };
        let description = format!(
            "**{}** wants to get the crew together in **{}** for the week of **{}**.\n\n\
             Pick every day you're free from the menu below. You can change your answer \
             any time. Once **{min}** people line up on the same day, the bool is locked in and \
             announced in **#{channel}**.",
            poll.created_by_name,
            poll.guild_name,
            week::medium(poll.week_start()),
        );
        (title, description)
    };
    let mut embed = CreateEmbed::new()
        .title(title)
        .description(description)
        .colour(if answer.is_some() { GREEN } else if poll.is_game() { PURPLE } else { GOLD })
        .footer(footer(poll))
        .timestamp(Timestamp::now());
    if let Some(note) = &poll.note {
        embed = embed.field("📝 Note", note, false);
    }
    if let Some(answer) = answer {
        let hint = if poll.is_game() {
            "Changed your mind? Change any day's dropdown, or hit **Can't play this week**."
        } else {
            "Changed your mind? Pick again from the menu, or hit **Can't make it**."
        };
        let label = if poll.is_game() { "Your times" } else { "Your answer" };
        embed = embed.field(label, format!("{}\n-# {hint}", answer_text(poll, answer)), false);
    }
    if let Some(slot) = poll.confirmed_slot() {
        embed = embed.field(
            "📅 Current plan",
            format!("Locked in for **{}**", slot_long(slot)),
            false,
        );
    }
    embed
}

/// A "Pick / change" button for posts in the updates channel. Clicking it
/// opens a private picker preloaded with the clicker's current answer.
pub fn change_row(poll: &Poll) -> Vec<CreateActionRow> {
    let (label, emoji) = if poll.is_game() {
        ("Pick / change my times", '🎮')
    } else {
        ("Pick / change my days", '📅')
    };
    let button = CreateButton::new(custom_id("open", poll.id))
        .label(label)
        .emoji(emoji)
        .style(ButtonStyle::Primary);
    vec![CreateActionRow::Buttons(vec![button])]
}

/// The picker for `poll`, preselected with `answer`. `page` picks which days a
/// game picker shows; `None` shows the first page that has days.
pub fn picker(poll: &Poll, answer: Option<&[Slot]>, page: Option<Page>) -> Vec<CreateActionRow> {
    if poll.is_game() {
        game_components(poll, answer, page)
    } else {
        bool_components(poll, answer)
    }
}

/// Day picker plus a "can't make it" button. The current answer is preselected.
fn bool_components(poll: &Poll, answer: Option<&[Slot]>) -> Vec<CreateActionRow> {
    let options: Vec<CreateSelectMenuOption> = poll
        .days()
        .into_iter()
        .map(|day| {
            CreateSelectMenuOption::new(week::long(day), day.to_string())
                .emoji('📅')
                .default_selection(answer.is_some_and(|a| a.contains(&Slot::day(day))))
        })
        .collect();
    let max = options.len().clamp(1, 25) as u8;
    let menu = CreateSelectMenu::new(custom_id("pick", poll.id), CreateSelectMenuKind::String { options })
        .placeholder("Pick every day you're free")
        .min_values(1)
        .max_values(max);
    let none = CreateButton::new(custom_id("none", poll.id))
        .label("Can't make it this week")
        .emoji('😔')
        .style(ButtonStyle::Secondary);
    vec![
        CreateActionRow::SelectMenu(menu),
        CreateActionRow::Buttons(vec![none]),
    ]
}

/// Which days a game picker shows. Discord allows 5 rows per message, so a week
/// is split into Mon–Thu (4 dropdowns) and Fri–Sun (3), plus a row of buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Weekdays,
    Weekend,
}

impl Page {
    pub fn of(day: NaiveDate) -> Self {
        if day.weekday().num_days_from_monday() >= 4 {
            Page::Weekend
        } else {
            Page::Weekdays
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "wk" => Some(Page::Weekdays),
            "we" => Some(Page::Weekend),
            _ => None,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Page::Weekdays => "wk",
            Page::Weekend => "we",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Page::Weekdays => "Weekdays",
            Page::Weekend => "Weekend",
        }
    }
}

/// The days on `page`, and the page actually shown (falls back to whichever
/// page has days, e.g. a poll started on Saturday has no weekdays).
pub fn page_days(days: &[NaiveDate], page: Option<Page>) -> (Page, Vec<NaiveDate>) {
    let on = |p: Page| -> Vec<NaiveDate> { days.iter().copied().filter(|d| Page::of(*d) == p).collect() };
    let wanted = page.unwrap_or(Page::Weekdays);
    let shown = on(wanted);
    if !shown.is_empty() {
        return (wanted, shown);
    }
    let other = if wanted == Page::Weekdays { Page::Weekend } else { Page::Weekdays };
    (other, on(other))
}

/// One dropdown of start times per day on the page, then a row with the page
/// switch and "can't play".
fn game_components(poll: &Poll, answer: Option<&[Slot]>, page: Option<Page>) -> Vec<CreateActionRow> {
    let days = poll.days();
    let times = poll.times();
    let (page, shown) = page_days(&days, page);
    let mut rows: Vec<CreateActionRow> = shown
        .iter()
        .map(|day| CreateActionRow::SelectMenu(day_menu(poll, *day, &times, answer)))
        .collect();

    let mut buttons = Vec::new();
    let has = |p: Page| days.iter().any(|d| Page::of(*d) == p);
    if has(Page::Weekdays) && has(Page::Weekend) {
        for p in [Page::Weekdays, Page::Weekend] {
            let current = p == page;
            buttons.push(
                CreateButton::new(custom_id_arg("gpage", poll.id, p.id()))
                    .label(if current { format!("{} ✓", p.label()) } else { p.label().to_string() })
                    .style(if current { ButtonStyle::Success } else { ButtonStyle::Secondary })
                    .disabled(current),
            );
        }
    }
    buttons.push(
        CreateButton::new(custom_id("none", poll.id))
            .label("Can't play this week")
            .emoji('😔')
            .style(ButtonStyle::Secondary),
    );
    rows.push(CreateActionRow::Buttons(buttons));
    rows
}

fn day_menu(poll: &Poll, day: NaiveDate, times: &[NaiveTime], answer: Option<&[Slot]>) -> CreateSelectMenu {
    let options: Vec<CreateSelectMenuOption> = times
        .iter()
        .map(|t| {
            CreateSelectMenuOption::new(week::time_label(*t), t.format("%H:%M").to_string())
                .default_selection(answer.is_some_and(|a| a.contains(&Slot::at(day, *t))))
        })
        .collect();
    let max = options.len().clamp(1, 25) as u8;
    CreateSelectMenu::new(
        custom_id_arg("gday", poll.id, &day.to_string()),
        CreateSelectMenuKind::String { options },
    )
    .placeholder(format!("{}: pick start times", week::long(day)))
    .min_values(0)
    .max_values(max)
}

// ---------------------------------------------------------------- tallies

/// One line per slot: `Wed 9  ▰▰▰▱  3 ✅  @a @b @c`. Game polls skip slots
/// nobody picked, since there can be dozens.
fn tally_lines(poll: &Poll, answers: &tally::Answers, min: usize, with_names: bool) -> String {
    let game = poll.is_game();
    let rows: Vec<(Slot, Vec<u64>)> = tally::by_slot(&poll.slots(), answers)
        .into_iter()
        .filter(|(_, people)| !game || !people.is_empty())
        .collect();
    if rows.is_empty() {
        return "Nobody has picked a time yet.".to_string();
    }
    let width = rows
        .iter()
        .map(|(_, p)| p.len())
        .max()
        .unwrap_or(0)
        .max(min)
        .min(10);
    let label_width = if game { 12 } else { 6 };
    let confirmed = poll.confirmed_slot();
    rows.iter()
        .map(|(slot, people)| {
            let n = people.len();
            let bar = format!(
                "{}{}",
                "▰".repeat(n.min(width)),
                "▱".repeat(width.saturating_sub(n))
            );
            let mark = if Some(*slot) == confirmed {
                " ⭐"
            } else if n >= min {
                " ✅"
            } else {
                ""
            };
            let names = if with_names && n > 0 {
                format!(" {}", mentions(people, 200))
            } else {
                String::new()
            };
            format!("`{:<label_width$}` {bar} **{n}**{mark}{names}", week::slot_short(*slot))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tally_field(poll: &Poll, answers: &tally::Answers, min: usize) -> String {
    let full = tally_lines(poll, answers, min, true);
    if full.len() <= FIELD_MAX {
        return full;
    }
    clip(tally_lines(poll, answers, min, false), FIELD_MAX)
}

/// Cuts `s` to at most `max` bytes without splitting a character.
fn clip(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

struct Breakdown {
    cant: Vec<u64>,
    waiting: Vec<u64>,
}

fn breakdown(answers: &tally::Answers, invitees: &[u64]) -> Breakdown {
    let cant = answers
        .iter()
        .filter(|(_, slots)| slots.is_empty())
        .map(|(u, _)| *u)
        .collect();
    let waiting = invitees
        .iter()
        .filter(|u| !answers.iter().any(|(a, _)| a == *u))
        .copied()
        .collect();
    Breakdown { cant, waiting }
}

/// Full picture of a poll, used by `/bool status`, `/game status` and closing summaries.
pub fn status_embed(poll: &Poll, answers: &tally::Answers, invitees: &[u64], cfg: &Config) -> CreateEmbed {
    let min = poll.min(cfg);
    let b = breakdown(answers, invitees);
    let (who, same) = if poll.is_game() {
        ("players", "day and start time")
    } else {
        ("boolers", "day")
    };
    let description = match poll.confirmed_slot() {
        Some(slot) => format!(
            "🎉 Locked in for **{}** with **{}** {who}.",
            slot_long(slot),
            poll.confirmed_users().len()
        ),
        None => format!(
            "Need **{min}** people on the same {same}. **{}/{}** have answered so far.",
            answers.len(),
            invitees.len().max(answers.len()),
        ),
    };
    let title = if poll.is_game() {
        format!("🎮 {} status: week of {}", poll.game_name(), week::medium(poll.week_start()))
    } else {
        format!("📊 Bool status: week of {}", week::medium(poll.week_start()))
    };
    let mut embed = CreateEmbed::new()
        .title(title)
        .description(description)
        .colour(if poll.confirmed().is_some() { GOLD } else { BLURPLE })
        .field("Availability", tally_field(poll, answers, min), false)
        .footer(footer(poll))
        .timestamp(Timestamp::now());
    if !b.cant.is_empty() {
        let label = if poll.is_game() { "😔 Can't play" } else { "😔 Can't make it" };
        embed = embed.field(label, mentions(&b.cant, FIELD_MAX), false);
    }
    if !b.waiting.is_empty() && poll.is_open() {
        embed = embed.field("⏳ Still waiting on", mentions(&b.waiting, FIELD_MAX), false);
    }
    if let Some(note) = &poll.note {
        embed = embed.field("📝 Note", note, false);
    }
    embed
}

/// Posted to the updates channel whenever someone answers.
pub fn response_embed(
    poll: &Poll,
    user: UserId,
    answer: &[Slot],
    changed: bool,
    answers: &tally::Answers,
    invitees: &[u64],
    cfg: &Config,
) -> CreateEmbed {
    let who = mention(user.get());
    let list = week::slot_list(answer);
    let (description, colour) = match (answer.is_empty(), changed, poll.is_game()) {
        (true, _, false) => (format!("😔 {who} can't make it this week."), RED),
        (true, _, true) => (format!("😔 {who} can't play {} this week.", poll.game_name()), RED),
        (false, false, false) => (format!("✅ {who} can bool on **{list}**"), GREEN),
        (false, false, true) => (format!("✅ {who} can play **{list}**"), GREEN),
        (false, true, false) => (format!("🔁 {who} changed their days to **{list}**"), BLURPLE),
        (false, true, true) => (format!("🔁 {who} changed their times to **{list}**"), BLURPLE),
    };
    let total = invitees.len().max(answers.len());
    let same = if poll.is_game() { "day + start time" } else { "day" };
    let footer_text = match poll.confirmed_slot() {
        Some(slot) => format!("Locked in for {}", slot_medium(slot)),
        None => format!("{} on the same {same} locks it in", poll.min(cfg)),
    };
    CreateEmbed::new()
        .description(description)
        .colour(colour)
        .field(
            format!("Tally: {}/{} answered", answers.len(), total),
            tally_field(poll, answers, poll.min(cfg)),
            false,
        )
        .footer(CreateEmbedFooter::new(footer_text))
        .timestamp(Timestamp::now())
}

// ---------------------------------------------------------------- lifecycle

pub fn kickoff_embed(poll: &Poll, invited: usize, cfg: &Config) -> CreateEmbed {
    let min = poll.min(cfg);
    let mut embed = if poll.is_game() {
        let mut description = format!(
            "**{}** asked **{invited}** people when they can play **{}**. \
             Check your DMs, or hit the button below.\n\n\
             Answers show up in this channel, and the first day + start time **{min}** people \
             share gets locked in.",
            poll.created_by_name,
            poll.game_name(),
        );
        if let Some(hint) = timezone_hint(poll, cfg) {
            description.push_str("\n\n");
            description.push_str(&hint);
        }
        CreateEmbed::new()
            .title(format!(
                "🎮 {} poll is open: week of {}",
                poll.game_name(),
                week::medium(poll.week_start())
            ))
            .description(description)
            .field("Days", week::list(&poll.days()), false)
            .field("Start times", times_line(poll), false)
            .colour(PURPLE)
    } else {
        CreateEmbed::new()
            .title(format!("📣 Bool poll is open: week of {}", week::medium(poll.week_start())))
            .description(format!(
                "**{}** asked **{invited}** boolers which days they're free. \
                 Check your DMs, or hit the button below.\n\n\
                 Answers show up in this channel, and the first day **{min}** people share gets locked in.",
                poll.created_by_name
            ))
            .field("Days on the table", week::list(&poll.days()), false)
            .colour(GOLD)
    };
    embed = embed.footer(footer(poll)).timestamp(Timestamp::now());
    if let Some(note) = &poll.note {
        embed = embed.field("📝 Note", note, false);
    }
    embed
}

/// The top line of a confirmation post, with mentions.
pub fn confirmed_content(poll: &Poll, slot: Slot, people: &[u64], moved: bool) -> String {
    let who = mentions(people, 1700);
    match (poll.is_game(), moved) {
        (false, false) => format!("🎉 {who} the bool is ON!"),
        (false, true) => format!("📅 {who} heads up, the bool moved!"),
        (true, false) => format!(
            "🎮 We're gaming! **{}** on **{}**: {who}",
            poll.game_name(),
            slot_medium(slot)
        ),
        (true, true) => format!(
            "📅 {who} heads up, **{}** moved to **{}**!",
            poll.game_name(),
            slot_medium(slot)
        ),
    }
}

pub fn confirmed_embed(
    poll: &Poll,
    slot: Slot,
    people: &[u64],
    event_url: Option<&str>,
    moved_from: Option<Slot>,
    cfg: &Config,
) -> CreateEmbed {
    let ts = week::slot_unix(slot, cfg.bool_time, cfg.timezone);
    let game = poll.is_game();
    let title = match (moved_from, game) {
        (Some(_), false) => format!("📅 Bool moved to {}", slot_long(slot)),
        (None, false) => format!("🎉 Bool confirmed for {}", slot_long(slot)),
        (Some(_), true) => format!("📅 {} moved to {}", poll.game_name(), slot_long(slot)),
        (None, true) => format!("🎮 {} is on for {}", poll.game_name(), slot_long(slot)),
    };
    let mut description = String::new();
    if let Some(old) = moved_from {
        description.push_str(&format!(
            "Not enough people can still make **{}**, so it moved.\n\n",
            slot_long(old)
        ));
    }
    let verb = if game { "Starting" } else { "Kicking off" };
    description.push_str(&format!(
        "**{}** people are in. {verb} <t:{ts}:F> (<t:{ts}:R>).",
        people.len()
    ));
    let (roster, join_hint) = if game {
        (
            "🎮 Who's playing",
            "Hit **Pick / change my times** below (or `/game respond`) and add this time to join the roster.",
        )
    } else {
        (
            "🍻 Who's coming",
            "Hit **Pick / change my days** below (or `/bool respond`) to add this day and you'll join the roster.",
        )
    };
    let mut embed = CreateEmbed::new()
        .title(title)
        .description(description)
        .field(roster, mentions(people, FIELD_MAX), false)
        .field("Not on the list?", join_hint, false)
        .colour(GOLD)
        .footer(footer(poll))
        .timestamp(Timestamp::now());
    if let Some(url) = event_url {
        embed = embed.field("🗓️ Event", format!("[Mark yourself interested]({url})"), false);
    }
    embed
}

pub fn roster_embed(poll: &Poll, slot: Slot, joined: &[u64], left: &[u64], people: &[u64]) -> CreateEmbed {
    let mut lines = Vec::new();
    if !joined.is_empty() {
        lines.push(format!("➕ {} joined", mentions(joined, 900)));
    }
    if !left.is_empty() {
        lines.push(format!("➖ {} dropped out", mentions(left, 900)));
    }
    let title = if poll.is_game() {
        format!("👥 {} roster update for {}", poll.game_name(), slot_medium(slot))
    } else {
        format!("👥 Roster update for {}", slot_medium(slot))
    };
    let label = if poll.is_game() { "Now playing" } else { "Now coming" };
    CreateEmbed::new()
        .title(title)
        .description(lines.join("\n"))
        .field(format!("{label} ({})", people.len()), mentions(people, FIELD_MAX), false)
        .colour(BLURPLE)
        .footer(footer(poll))
        .timestamp(Timestamp::now())
}

pub fn cancelled_embed(poll: &Poll, slot: Slot, cfg: &Config) -> CreateEmbed {
    let min = poll.min(cfg);
    let (title, description) = if poll.is_game() {
        (
            format!("💔 {} on {} is off", poll.game_name(), slot_long(slot)),
            format!(
                "Too many people dropped out, and no other day + start time has **{min}** people yet. \
                 Change your times with the button below (or `/game respond`) to bring it back."
            ),
        )
    } else {
        (
            format!("💔 The bool on {} is off", slot_long(slot)),
            format!(
                "Too many people dropped out, and no other day has **{min}** people yet. \
                 Change your days with the button below (or `/bool respond`) to bring it back."
            ),
        )
    };
    CreateEmbed::new()
        .title(title)
        .description(description)
        .colour(RED)
        .footer(footer(poll))
        .timestamp(Timestamp::now())
}

pub fn history_embed(guild_name: &str, polls: &[Poll], games: bool) -> CreateEmbed {
    let body = if polls.is_empty() {
        if games {
            "No game nights on record yet. Start one with `/game start`.".to_string()
        } else {
            "No bools on record yet. Start one with `/bool start`.".to_string()
        }
    } else {
        polls
            .iter()
            .filter_map(|p| {
                let slot = p.confirmed_slot()?;
                let people = p.confirmed_users();
                let when = match slot.time {
                    Some(t) => format!("{} {}", slot.day.format("%a, %b %-d %Y"), week::time_label(t)),
                    None => slot.day.format("%a, %b %-d %Y").to_string(),
                };
                Some(if games {
                    format!(
                        "**{when}** · {} · {} players · {}",
                        p.game_name(),
                        people.len(),
                        mentions(&people, 300)
                    )
                } else {
                    format!("**{when}** · {} boolers · {}", people.len(), mentions(&people, 300))
                })
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (title, bot) = if games {
        ("📜 Game night history", "BoolBot game night")
    } else {
        ("📜 Bool history", "BoolBot")
    };
    CreateEmbed::new()
        .title(title)
        .description(clip(body, 4000))
        .colour(GREY)
        .footer(CreateEmbedFooter::new(format!("{bot} • {guild_name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn custom_ids_round_trip() {
        assert_eq!(parse_custom_id(&custom_id("pick", 42)), Some(("pick", 42, None)));
        assert_eq!(
            parse_custom_id(&custom_id_arg("gday", 7, "2026-12-09")),
            Some(("gday", 7, Some("2026-12-09")))
        );
        assert_eq!(parse_custom_id("other:pick:1"), None);
        assert_eq!(parse_custom_id("bool:pick:x"), None);
    }

    #[test]
    fn week_splits_into_pages_that_fit() {
        // 2026-12-14 is a Monday.
        let week: Vec<NaiveDate> = (14..=20).map(|n| d(&format!("2026-12-{n}"))).collect();
        let (page, days) = page_days(&week, None);
        assert_eq!(page, Page::Weekdays);
        assert_eq!(days, week[..4]);
        let (page, days) = page_days(&week, Some(Page::Weekend));
        assert_eq!(page, Page::Weekend);
        assert_eq!(days, week[4..]);
        // Discord allows 5 rows: at most 4 dropdowns plus the button row.
        assert!(days.len() <= 4);
    }

    #[test]
    fn empty_page_falls_back() {
        // Started on a Saturday: only the weekend is left.
        let days = vec![d("2026-12-19"), d("2026-12-20")];
        let (page, shown) = page_days(&days, Some(Page::Weekdays));
        assert_eq!(page, Page::Weekend);
        assert_eq!(shown, days);
    }
}
