//! Pure scheduling logic: who can make which slot, and which slot wins.
//!
//! A slot is a day (for bools) or a day plus a start time (for game nights).

use std::fmt;

use chrono::{NaiveDate, NaiveTime};

/// One thing people can say they're free for.
///
/// Ordering is by day, then time, so "earliest" means the earliest day and,
/// within a day, the earliest start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Slot {
    pub day: NaiveDate,
    pub time: Option<NaiveTime>,
}

impl Slot {
    pub fn day(day: NaiveDate) -> Self {
        Self { day, time: None }
    }

    pub fn at(day: NaiveDate, time: NaiveTime) -> Self {
        Self {
            day,
            time: Some(time),
        }
    }

    /// Reads `2026-12-09` or `2026-12-09T20:00`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.split_once('T') {
            Some((day, time)) => Some(Self::at(
                day.parse().ok()?,
                NaiveTime::parse_from_str(time, "%H:%M").ok()?,
            )),
            None => Some(Self::day(s.parse().ok()?)),
        }
    }
}

/// Written as `2026-12-09` or `2026-12-09T20:00`, the format `parse` reads.
impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.time {
            Some(time) => write!(f, "{}T{}", self.day, time.format("%H:%M")),
            None => write!(f, "{}", self.day),
        }
    }
}

/// A user id and the slots they said they're free for (empty = can't make it).
pub type Answers = [(u64, Vec<Slot>)];

/// For each offered slot, the people free then, in answer order.
pub fn by_slot(slots: &[Slot], answers: &Answers) -> Vec<(Slot, Vec<u64>)> {
    slots
        .iter()
        .map(|slot| {
            let people = answers
                .iter()
                .filter(|(_, free)| free.contains(slot))
                .map(|(user, _)| *user)
                .collect();
            (*slot, people)
        })
        .collect()
}

/// Picks the winning slot: the earliest one at least `min` people share.
///
/// A slot that is already locked in (`current`) is kept as long as it still has
/// enough people, so a late answer can't yank the plan out from under everyone.
pub fn decide(
    slots: &[Slot],
    answers: &Answers,
    min: usize,
    current: Option<Slot>,
) -> Option<(Slot, Vec<u64>)> {
    let min = min.max(1);
    let mut slots = slots.to_vec();
    slots.sort();
    let tally = by_slot(&slots, answers);
    if let Some(current) = current {
        if let Some((slot, people)) = tally
            .iter()
            .find(|(slot, people)| *slot == current && people.len() >= min)
        {
            return Some((*slot, people.clone()));
        }
    }
    tally.into_iter().find(|(_, people)| people.len() >= min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Slot {
        Slot::day(s.parse().unwrap())
    }

    fn at(day: &str, time: &str) -> Slot {
        Slot::at(
            day.parse().unwrap(),
            NaiveTime::parse_from_str(time, "%H:%M").unwrap(),
        )
    }

    fn week() -> Vec<Slot> {
        (7..=13).map(|n| d(&format!("2026-12-{n:02}"))).collect()
    }

    #[test]
    fn slots_round_trip() {
        for s in ["2026-12-09", "2026-12-09T20:00", "2026-12-09T07:30"] {
            assert_eq!(Slot::parse(s).unwrap().to_string(), s);
        }
        assert_eq!(Slot::parse("nope"), None);
        assert_eq!(Slot::parse("2026-12-09T25:00"), None);
    }

    #[test]
    fn needs_enough_people() {
        let answers = vec![(1, vec![d("2026-12-09")]), (2, vec![d("2026-12-09")])];
        assert_eq!(decide(&week(), &answers, 3, None), None);
    }

    #[test]
    fn picks_earliest_shared_day() {
        let answers = vec![
            (1, vec![d("2026-12-08"), d("2026-12-11")]),
            (2, vec![d("2026-12-11"), d("2026-12-12")]),
            (3, vec![d("2026-12-08"), d("2026-12-11"), d("2026-12-12")]),
            (4, vec![d("2026-12-12")]),
        ];
        // Tue 8 has 2 people, Fri 11 has 3, Sat 12 has 3: Friday wins.
        assert_eq!(
            decide(&week(), &answers, 3, None),
            Some((d("2026-12-11"), vec![1, 2, 3]))
        );
    }

    #[test]
    fn cant_make_it_answers_do_not_count() {
        let answers = vec![
            (1, vec![d("2026-12-09")]),
            (2, vec![]),
            (3, vec![d("2026-12-09")]),
        ];
        assert_eq!(decide(&week(), &answers, 3, None), None);
    }

    #[test]
    fn locked_day_sticks_while_it_has_quorum() {
        let mut answers = vec![
            (1, vec![d("2026-12-08"), d("2026-12-11")]),
            (2, vec![d("2026-12-08"), d("2026-12-11")]),
            (3, vec![d("2026-12-11")]),
        ];
        let locked = decide(&week(), &answers, 3, None).unwrap().0;
        assert_eq!(locked, d("2026-12-11"));

        // Person 3 now also offers Tuesday: Tuesday reaches quorum, but Friday stays.
        answers[2].1.push(d("2026-12-08"));
        assert_eq!(
            decide(&week(), &answers, 3, Some(locked)).map(|(slot, _)| slot),
            Some(d("2026-12-11"))
        );

        // Person 1 drops Friday: Friday loses quorum, so it moves to Tuesday.
        answers[0].1 = vec![d("2026-12-08")];
        assert_eq!(
            decide(&week(), &answers, 3, Some(locked)),
            Some((d("2026-12-08"), vec![1, 2, 3]))
        );
    }

    #[test]
    fn game_slots_need_the_same_day_and_time() {
        let slots = vec![
            at("2026-12-09", "19:00"),
            at("2026-12-09", "20:00"),
            at("2026-12-10", "19:00"),
            at("2026-12-10", "20:00"),
        ];
        // Same day, different start times: no match.
        let mut answers = vec![
            (1, vec![at("2026-12-09", "19:00")]),
            (2, vec![at("2026-12-09", "20:00")]),
            (3, vec![at("2026-12-09", "19:00"), at("2026-12-10", "20:00")]),
        ];
        assert_eq!(decide(&slots, &answers, 3, None), None);

        // Person 2 adds Wed 7pm: three people share it.
        answers[1].1.push(at("2026-12-09", "19:00"));
        assert_eq!(
            decide(&slots, &answers, 3, None),
            Some((at("2026-12-09", "19:00"), vec![1, 2, 3]))
        );
    }

    #[test]
    fn earliest_time_wins_within_a_day() {
        // Offered out of order on purpose.
        let slots = vec![at("2026-12-09", "21:00"), at("2026-12-09", "19:00")];
        let both = vec![at("2026-12-09", "19:00"), at("2026-12-09", "21:00")];
        let answers = vec![(1, both.clone()), (2, both.clone()), (3, both)];
        assert_eq!(
            decide(&slots, &answers, 3, None).map(|(slot, _)| slot),
            Some(at("2026-12-09", "19:00"))
        );
    }
}
