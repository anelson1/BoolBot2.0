//! Pure scheduling logic: who can make which day, and which day wins.

use chrono::NaiveDate;

/// A user id and the days they said they're free (empty = can't make it).
pub type Answers = [(u64, Vec<NaiveDate>)];

/// For each offered day, the people free that day, in answer order.
pub fn by_day(days: &[NaiveDate], answers: &Answers) -> Vec<(NaiveDate, Vec<u64>)> {
    days.iter()
        .map(|day| {
            let people = answers
                .iter()
                .filter(|(_, free)| free.contains(day))
                .map(|(user, _)| *user)
                .collect();
            (*day, people)
        })
        .collect()
}

/// Picks the bool day: the earliest day at least `min` people share.
///
/// A day that is already locked in (`current`) is kept as long as it still has
/// enough people, so a late answer can't yank the plan out from under everyone.
pub fn decide(
    days: &[NaiveDate],
    answers: &Answers,
    min: usize,
    current: Option<NaiveDate>,
) -> Option<(NaiveDate, Vec<u64>)> {
    let min = min.max(1);
    let tally = by_day(days, answers);
    if let Some(current) = current {
        if let Some((day, people)) = tally
            .iter()
            .find(|(day, people)| *day == current && people.len() >= min)
        {
            return Some((*day, people.clone()));
        }
    }
    tally.into_iter().find(|(_, people)| people.len() >= min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn week() -> Vec<NaiveDate> {
        (7..=13).map(|n| d(&format!("2026-12-{n:02}"))).collect()
    }

    #[test]
    fn needs_enough_people() {
        let answers = vec![
            (1, vec![d("2026-12-09")]),
            (2, vec![d("2026-12-09")]),
        ];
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
            decide(&week(), &answers, 3, Some(locked)).map(|(day, _)| day),
            Some(d("2026-12-11"))
        );

        // Person 1 drops Friday: Friday loses quorum, so it moves to Tuesday.
        answers[0].1 = vec![d("2026-12-08")];
        assert_eq!(
            decide(&week(), &answers, 3, Some(locked)),
            Some((d("2026-12-08"), vec![1, 2, 3]))
        );
    }
}
