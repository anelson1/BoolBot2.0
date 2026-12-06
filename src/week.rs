use chrono::{Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

/// Which week `/bool start` should plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, poise::ChoiceParameter)]
pub enum WeekChoice {
    #[name = "This week"]
    This,
    #[name = "Next week"]
    Next,
}

pub fn today(tz: Tz) -> NaiveDate {
    Utc::now().with_timezone(&tz).date_naive()
}

pub fn monday_of(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

/// Returns the Monday of the planned week and the days people can pick.
///
/// "This week" offers today through Sunday. With no choice given we plan
/// this week, unless it's already the weekend, in which case next week.
pub fn plan(today: NaiveDate, choice: Option<WeekChoice>) -> (NaiveDate, Vec<NaiveDate>) {
    let next = match choice {
        Some(WeekChoice::Next) => true,
        Some(WeekChoice::This) => false,
        None => today.weekday().num_days_from_monday() >= 5,
    };
    let monday = monday_of(today) + Duration::days(if next { 7 } else { 0 });
    let days = (0..7)
        .map(|i| monday + Duration::days(i))
        .filter(|d| *d >= today)
        .collect();
    (monday, days)
}

/// "Wed 9"
pub fn short(d: NaiveDate) -> String {
    d.format("%a %-d").to_string()
}

/// "Wed, Dec 9"
pub fn medium(d: NaiveDate) -> String {
    d.format("%a, %b %-d").to_string()
}

/// "Wednesday, December 9"
pub fn long(d: NaiveDate) -> String {
    d.format("%A, %B %-d").to_string()
}

/// "Mon 7 · Wed 9"
pub fn list(days: &[NaiveDate]) -> String {
    days.iter().map(|d| short(*d)).collect::<Vec<_>>().join(" · ")
}

/// Unix time of `time` on `day` in `tz`.
pub fn unix_at(day: NaiveDate, time: NaiveTime, tz: Tz) -> i64 {
    let naive = day.and_time(time);
    tz.from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.timestamp())
        // The time doesn't exist (DST gap): fall back to reading it as UTC.
        .unwrap_or_else(|| naive.and_utc().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn this_week_starts_today() {
        // 2026-12-09 is a Wednesday.
        let (monday, days) = plan(d("2026-12-09"), None);
        assert_eq!(monday, d("2026-12-07"));
        assert_eq!(days.first(), Some(&d("2026-12-09")));
        assert_eq!(days.last(), Some(&d("2026-12-13")));
        assert_eq!(days.len(), 5);
    }

    #[test]
    fn weekend_defaults_to_next_week() {
        // 2026-12-06 is a Sunday.
        let (monday, days) = plan(d("2026-12-06"), None);
        assert_eq!(monday, d("2026-12-07"));
        assert_eq!(days.len(), 7);
    }

    #[test]
    fn explicit_choice_wins() {
        let (_, days) = plan(d("2026-12-06"), Some(WeekChoice::This));
        assert_eq!(days, vec![d("2026-12-06")]);
        let (monday, days) = plan(d("2026-12-07"), Some(WeekChoice::Next));
        assert_eq!(monday, d("2026-12-14"));
        assert_eq!(days.len(), 7);
    }

    #[test]
    fn formats() {
        assert_eq!(short(d("2026-12-09")), "Wed 9");
        assert_eq!(medium(d("2026-12-09")), "Wed, Dec 9");
        assert_eq!(long(d("2026-12-09")), "Wednesday, December 9");
    }
}
