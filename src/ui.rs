//! Embeds and components. Everything people see lives here.

use chrono::NaiveDate;
use poise::serenity_prelude::{
    ButtonStyle, CreateActionRow, CreateButton, CreateEmbed, CreateEmbedFooter, CreateSelectMenu,
    CreateSelectMenuKind, CreateSelectMenuOption, Timestamp, UserId,
};

use crate::config::Config;
use crate::db::Poll;
use crate::discord::{mention, mentions};
use crate::tally;
use crate::week;

pub const GOLD: u32 = 0xF5B301;
pub const GREEN: u32 = 0x57F287;
pub const RED: u32 = 0xED4245;
pub const BLURPLE: u32 = 0x5865F2;
pub const GREY: u32 = 0x99AAB5;

const FIELD_MAX: usize = 1024;

pub fn custom_id(action: &str, poll_id: i64) -> String {
    format!("bool:{action}:{poll_id}")
}

pub fn parse_custom_id(id: &str) -> Option<(&str, i64)> {
    let rest = id.strip_prefix("bool:")?;
    let (action, poll) = rest.split_once(':')?;
    Some((action, poll.parse().ok()?))
}

fn footer(poll: &Poll) -> CreateEmbedFooter {
    CreateEmbedFooter::new(format!("BoolBot • {}", poll.guild_name))
}

fn answer_text(answer: &[NaiveDate]) -> String {
    if answer.is_empty() {
        "😔 Can't make it this week".to_string()
    } else {
        format!("✅ {}", week::list(answer))
    }
}

// ---------------------------------------------------------------- invites

/// The DM (or ephemeral message) that asks someone for their days.
pub fn invite_embed(
    poll: &Poll,
    answer: Option<&[NaiveDate]>,
    nudge: bool,
    cfg: &Config,
) -> CreateEmbed {
    let title = if nudge {
        "⏰ Still need your days for the bool!"
    } else {
        "🍻 Are you down to bool this week?"
    };
    let description = format!(
        "**{}** wants to get the crew together in **{}** for the week of **{}**.\n\n\
         Pick every day you're free from the menu below. You can change your answer \
         any time. Once **{}** people line up on the same day, the bool is locked in and \
         announced in **#{}**.",
        poll.created_by_name,
        poll.guild_name,
        week::medium(poll.week_start()),
        cfg.min_boolers,
        cfg.updates_channel,
    );
    let mut embed = CreateEmbed::new()
        .title(title)
        .description(description)
        .colour(if answer.is_some() { GREEN } else { GOLD })
        .footer(footer(poll))
        .timestamp(Timestamp::now());
    if let Some(note) = &poll.note {
        embed = embed.field("📝 Note", note, false);
    }
    if let Some(answer) = answer {
        embed = embed.field(
            "Your answer",
            format!(
                "{}
-# Changed your mind? Pick again from the menu, or hit **Can't make it**.",
                answer_text(answer)
            ),
            false,
        );
    }
    if let Some(day) = poll.confirmed() {
        embed = embed.field(
            "📅 Current plan",
            format!("Locked in for **{}**", week::long(day)),
            false,
        );
    }
    embed
}

/// A "Pick / change my days" button for posts in the updates channel. Clicking it
/// opens a private day picker preloaded with the clicker's current answer.
pub fn change_row(poll_id: i64) -> Vec<CreateActionRow> {
    let button = CreateButton::new(custom_id("open", poll_id))
        .label("Pick / change my days")
        .emoji('📅')
        .style(ButtonStyle::Primary);
    vec![CreateActionRow::Buttons(vec![button])]
}

/// Day picker plus a "can't make it" button. The current answer is preselected.
pub fn invite_components(poll: &Poll, answer: Option<&[NaiveDate]>) -> Vec<CreateActionRow> {
    let options: Vec<CreateSelectMenuOption> = poll
        .days()
        .into_iter()
        .map(|day| {
            CreateSelectMenuOption::new(week::long(day), day.to_string())
                .emoji('📅')
                .default_selection(answer.is_some_and(|a| a.contains(&day)))
        })
        .collect();
    let max = options.len().clamp(1, 25) as u8;
    let menu = CreateSelectMenu::new(
        custom_id("pick", poll.id),
        CreateSelectMenuKind::String { options },
    )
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

// ---------------------------------------------------------------- tallies

/// One line per day: `Wed 9  ▰▰▰▱  3 ✅  @a @b @c`
fn tally_lines(poll: &Poll, answers: &tally::Answers, min: usize, with_names: bool) -> String {
    let rows = tally::by_day(&poll.days(), answers);
    let width = rows
        .iter()
        .map(|(_, p)| p.len())
        .max()
        .unwrap_or(0)
        .max(min)
        .min(10);
    let confirmed = poll.confirmed();
    rows.iter()
        .map(|(day, people)| {
            let n = people.len();
            let bar = format!(
                "{}{}",
                "▰".repeat(n.min(width)),
                "▱".repeat(width.saturating_sub(n))
            );
            let mark = if Some(*day) == confirmed {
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
            format!("`{:<6}` {bar} **{n}**{mark}{names}", week::short(*day))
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
        .filter(|(_, days)| days.is_empty())
        .map(|(u, _)| *u)
        .collect();
    let waiting = invitees
        .iter()
        .filter(|u| !answers.iter().any(|(a, _)| a == *u))
        .copied()
        .collect();
    Breakdown { cant, waiting }
}

/// Full picture of a poll, used by `/bool status` and the closing summary.
pub fn status_embed(
    poll: &Poll,
    answers: &tally::Answers,
    invitees: &[u64],
    cfg: &Config,
) -> CreateEmbed {
    let min = cfg.min_boolers;
    let b = breakdown(answers, invitees);
    let description = match poll.confirmed() {
        Some(day) => format!(
            "🎉 Locked in for **{}** with **{}** boolers.",
            week::long(day),
            poll.confirmed_users().len()
        ),
        None => format!(
            "Need **{min}** people on the same day. **{}/{}** have answered so far.",
            answers.len(),
            invitees.len().max(answers.len()),
        ),
    };
    let mut embed = CreateEmbed::new()
        .title(format!(
            "📊 Bool status: week of {}",
            week::medium(poll.week_start())
        ))
        .description(description)
        .colour(if poll.confirmed().is_some() { GOLD } else { BLURPLE })
        .field("Availability", tally_field(poll, answers, min), false)
        .footer(footer(poll))
        .timestamp(Timestamp::now());
    if !b.cant.is_empty() {
        embed = embed.field("😔 Can't make it", mentions(&b.cant, FIELD_MAX), false);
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
    answer: &[NaiveDate],
    changed: bool,
    answers: &tally::Answers,
    invitees: &[u64],
    cfg: &Config,
) -> CreateEmbed {
    let who = mention(user.get());
    let (description, colour) = match (answer.is_empty(), changed) {
        (true, _) => (format!("😔 {who} can't make it this week."), RED),
        (false, false) => (
            format!("✅ {who} can bool on **{}**", week::list(answer)),
            GREEN,
        ),
        (false, true) => (
            format!("🔁 {who} changed their days to **{}**", week::list(answer)),
            BLURPLE,
        ),
    };
    let total = invitees.len().max(answers.len());
    let footer_text = match poll.confirmed() {
        Some(day) => format!("Locked in for {}", week::medium(day)),
        None => format!("{} on the same day locks it in", cfg.min_boolers),
    };
    CreateEmbed::new()
        .description(description)
        .colour(colour)
        .field(
            format!("Tally: {}/{} answered", answers.len(), total),
            tally_field(poll, answers, cfg.min_boolers),
            false,
        )
        .footer(CreateEmbedFooter::new(footer_text))
        .timestamp(Timestamp::now())
}

// ---------------------------------------------------------------- lifecycle

pub fn kickoff_embed(poll: &Poll, invited: usize, cfg: &Config) -> CreateEmbed {
    let mut embed = CreateEmbed::new()
        .title(format!(
            "📣 Bool poll is open: week of {}",
            week::medium(poll.week_start())
        ))
        .description(format!(
            "**{}** asked **{invited}** boolers which days they're free. \
             Check your DMs, or hit the button below.\n\n\
             Answers show up in this channel, and the first day **{}** people share gets locked in.",
            poll.created_by_name, cfg.min_boolers
        ))
        .field("Days on the table", week::list(&poll.days()), false)
        .colour(GOLD)
        .footer(footer(poll))
        .timestamp(Timestamp::now());
    if let Some(note) = &poll.note {
        embed = embed.field("📝 Note", note, false);
    }
    embed
}

pub fn confirmed_embed(
    poll: &Poll,
    day: NaiveDate,
    people: &[u64],
    event_url: Option<&str>,
    moved_from: Option<NaiveDate>,
    cfg: &Config,
) -> CreateEmbed {
    let ts = week::unix_at(day, cfg.bool_time, cfg.timezone);
    let title = match moved_from {
        Some(_) => format!("📅 Bool moved to {}", week::long(day)),
        None => format!("🎉 Bool confirmed for {}", week::long(day)),
    };
    let mut description = String::new();
    if let Some(old) = moved_from {
        description.push_str(&format!(
            "Not enough people can still make **{}**, so it moved.\n\n",
            week::long(old)
        ));
    }
    description.push_str(&format!(
        "**{}** people are in. Kicking off <t:{ts}:F> (<t:{ts}:R>).",
        people.len()
    ));
    let mut embed = CreateEmbed::new()
        .title(title)
        .description(description)
        .field("🍻 Who's coming", mentions(people, FIELD_MAX), false)
        .field(
            "Not on the list?",
            "Hit **Pick / change my days** below (or `/bool respond`) to add this day and you'll join the roster.",
            false,
        )
        .colour(GOLD)
        .footer(footer(poll))
        .timestamp(Timestamp::now());
    if let Some(url) = event_url {
        embed = embed.field("🗓️ Event", format!("[Mark yourself interested]({url})"), false);
    }
    embed
}

pub fn roster_embed(poll: &Poll, day: NaiveDate, joined: &[u64], left: &[u64], people: &[u64]) -> CreateEmbed {
    let mut lines = Vec::new();
    if !joined.is_empty() {
        lines.push(format!("➕ {} joined", mentions(joined, 900)));
    }
    if !left.is_empty() {
        lines.push(format!("➖ {} dropped out", mentions(left, 900)));
    }
    CreateEmbed::new()
        .title(format!("👥 Roster update for {}", week::medium(day)))
        .description(lines.join("\n"))
        .field(
            format!("Now coming ({})", people.len()),
            mentions(people, FIELD_MAX),
            false,
        )
        .colour(BLURPLE)
        .footer(footer(poll))
        .timestamp(Timestamp::now())
}

pub fn cancelled_embed(poll: &Poll, day: NaiveDate, cfg: &Config) -> CreateEmbed {
    CreateEmbed::new()
        .title(format!("💔 The bool on {} is off", week::long(day)))
        .description(format!(
            "Too many people dropped out, and no other day has **{}** people yet. \
             Change your days with the button below (or `/bool respond`) to bring it back.",
            cfg.min_boolers
        ))
        .colour(RED)
        .footer(footer(poll))
        .timestamp(Timestamp::now())
}

pub fn history_embed(guild_name: &str, polls: &[Poll]) -> CreateEmbed {
    let body = if polls.is_empty() {
        "No bools on record yet. Start one with `/bool start`.".to_string()
    } else {
        polls
            .iter()
            .filter_map(|p| {
                let day = p.confirmed()?;
                let people = p.confirmed_users();
                Some(format!(
                    "**{}** · {} boolers · {}",
                    day.format("%a, %b %-d %Y"),
                    people.len(),
                    mentions(&people, 300)
                ))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    CreateEmbed::new()
        .title("📜 Bool history")
        .description(clip(body, 4000))
        .colour(GREY)
        .footer(CreateEmbedFooter::new(format!("BoolBot • {guild_name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_ids_round_trip() {
        assert_eq!(parse_custom_id(&custom_id("pick", 42)), Some(("pick", 42)));
        assert_eq!(parse_custom_id("other:pick:1"), None);
        assert_eq!(parse_custom_id("bool:pick:x"), None);
    }
}
