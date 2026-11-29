//! Birthday date arithmetic. Birthdays are a month and day with no year; February 29 birthdays
//! fall on February 28 in other years.

use chrono::{Datelike, Days, Months, NaiveDate};

/// How far ahead a reminder is sent
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    Month,
    Week,
    Day,
}

impl Lead {
    pub const ALL: [Lead; 3] = [Lead::Month, Lead::Week, Lead::Day];

    pub fn describe(self) -> &'static str {
        match self {
            Lead::Month => "in a month",
            Lead::Week => "in a week",
            Lead::Day => "tomorrow",
        }
    }

    /// The day a reminder for a birthday on `birthday` is sent
    fn reminder_date(self, birthday: NaiveDate) -> Option<NaiveDate> {
        match self {
            // Calendar month: a March 31 birthday is reminded on the last day of February
            Lead::Month => birthday.checked_sub_months(Months::new(1)),
            Lead::Week => birthday.checked_sub_days(Days::new(7)),
            Lead::Day => birthday.checked_sub_days(Days::new(1)),
        }
    }
}

/// Whether `month`/`day` is a real birthday (February 29 included)
pub fn is_valid(month: u32, day: u32) -> bool {
    NaiveDate::from_ymd_opt(2000, month, day).is_some()
}

/// The birthday's date in `year`
pub fn in_year(month: u32, day: u32, year: i32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day).or_else(|| {
        // February 29 in a non-leap year
        (month == 2 && day == 29).then(|| NaiveDate::from_ymd_opt(year, 2, 28)).flatten()
    })
}

/// The first occurrence of the birthday on or after `from`
pub fn next_on_or_after(month: u32, day: u32, from: NaiveDate) -> Option<NaiveDate> {
    let this_year = in_year(month, day, from.year())?;
    if this_year >= from {
        Some(this_year)
    } else {
        in_year(month, day, from.year() + 1)
    }
}

/// Whether the birthday falls on `date`
pub fn is_on(month: u32, day: u32, date: NaiveDate) -> bool {
    in_year(month, day, date.year()) == Some(date)
}

/// If a `lead` reminder for this birthday is due on `today`, the birthday it's for
pub fn reminder_due(month: u32, day: u32, lead: Lead, today: NaiveDate) -> Option<NaiveDate> {
    let birthday = next_on_or_after(month, day, today.succ_opt()?)?;
    (lead.reminder_date(birthday)? == today).then_some(birthday)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn validity() {
        assert!(is_valid(2, 29));
        assert!(is_valid(12, 31));
        assert!(!is_valid(2, 30));
        assert!(!is_valid(4, 31));
        assert!(!is_valid(13, 1));
        assert!(!is_valid(0, 1));
    }

    #[test]
    fn leap_day_birthdays() {
        assert_eq!(in_year(2, 29, 2028), Some(date("2028-02-29")));
        assert_eq!(in_year(2, 29, 2027), Some(date("2027-02-28")));
        assert!(is_on(2, 29, date("2027-02-28")));
        assert!(!is_on(2, 29, date("2028-02-28")));
    }

    #[test]
    fn next_occurrence_wraps_the_year() {
        assert_eq!(next_on_or_after(3, 14, date("2026-03-14")), Some(date("2026-03-14")));
        assert_eq!(next_on_or_after(3, 14, date("2026-03-15")), Some(date("2027-03-14")));
        assert_eq!(next_on_or_after(1, 2, date("2026-12-30")), Some(date("2027-01-02")));
    }

    #[test]
    fn reminders() {
        // Birthday March 14, 2027
        assert_eq!(reminder_due(3, 14, Lead::Month, date("2027-02-14")), Some(date("2027-03-14")));
        assert_eq!(reminder_due(3, 14, Lead::Week, date("2027-03-07")), Some(date("2027-03-14")));
        assert_eq!(reminder_due(3, 14, Lead::Day, date("2027-03-13")), Some(date("2027-03-14")));
        assert_eq!(reminder_due(3, 14, Lead::Day, date("2027-03-14")), None, "not on the day itself");
        assert_eq!(reminder_due(3, 14, Lead::Week, date("2027-03-08")), None);

        // Across the new year
        assert_eq!(reminder_due(1, 3, Lead::Week, date("2026-12-27")), Some(date("2027-01-03")));
        // A month before March 31 is the end of February
        assert_eq!(reminder_due(3, 31, Lead::Month, date("2027-02-28")), Some(date("2027-03-31")));
        // Leap-day birthday in a non-leap year is celebrated, and reminded, around Feb 28
        assert_eq!(reminder_due(2, 29, Lead::Day, date("2027-02-27")), Some(date("2027-02-28")));
    }
}
