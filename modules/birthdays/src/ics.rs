//! iCalendar (RFC 5545) export: one all-day, yearly event per birthday

use chrono::{DateTime, Utc};

pub struct Entry<'a> {
    pub guild_id: u64,
    pub user_id: u64,
    pub name: &'a str,
    pub month: u32,
    pub day: u32,
}

pub fn calendar(calendar_name: &str, entries: &[Entry], now: DateTime<Utc>) -> String {
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//ferris//birthdays//EN".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
        format!("X-WR-CALNAME:{}", escape(calendar_name)),
    ];
    let stamp = now.format("%Y%m%dT%H%M%SZ");

    for entry in entries {
        // Start in a leap year so February 29 is a valid start date; for it, recur on the last
        // day of February so non-leap years still get an event
        let rule = if entry.month == 2 && entry.day == 29 {
            "RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1"
        } else {
            "RRULE:FREQ=YEARLY"
        };
        lines.extend([
            "BEGIN:VEVENT".to_string(),
            format!("UID:birthday-{}-{}@ferris", entry.guild_id, entry.user_id),
            format!("DTSTAMP:{stamp}"),
            format!("DTSTART;VALUE=DATE:2000{:02}{:02}", entry.month, entry.day),
            rule.to_string(),
            format!("SUMMARY:{}", escape(&format!("🎂 {}'s birthday", entry.name))),
            "TRANSP:TRANSPARENT".to_string(),
            "END:VEVENT".to_string(),
        ]);
    }
    lines.push("END:VCALENDAR".to_string());

    lines.iter().map(|line| fold(line)).collect::<Vec<_>>().join("")
}

/// Escape text values (RFC 5545 §3.3.11)
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace(['\r', '\n'], "\\n")
}

/// Fold a content line to at most 75 octets per line, without splitting a UTF-8 character, and
/// terminate it with CRLF (RFC 5545 §3.1)
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut width = 0;
    for c in line.chars() {
        let len = c.len_utf8();
        // Continuation lines start with a space, which counts toward their 75
        if width + len > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += len;
    }
    out.push_str("\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-11-29T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn builds_yearly_events() {
        let ics = calendar("Test, server", &[
            Entry { guild_id: 1, user_id: 2, name: "b¡ka", month: 3, day: 4 },
            Entry { guild_id: 1, user_id: 3, name: "leap", month: 2, day: 29 },
        ], now());

        assert!(ics.starts_with("BEGIN:VCALENDAR\r\n"));
        assert!(ics.ends_with("END:VCALENDAR\r\n"));
        assert!(ics.contains("X-WR-CALNAME:Test\\, server\r\n"));
        assert!(ics.contains("DTSTART;VALUE=DATE:20000304\r\nRRULE:FREQ=YEARLY\r\n"));
        assert!(ics.contains("DTSTART;VALUE=DATE:20000229\r\nRRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1\r\n"));
        assert!(ics.contains("UID:birthday-1-2@ferris\r\n"));
        assert!(ics.contains("SUMMARY:🎂 b¡ka's birthday\r\n"));
        assert_eq!(ics.matches("BEGIN:VEVENT").count(), 2);
    }

    #[test]
    fn escapes_and_folds() {
        assert_eq!(escape("a;b,c\\d\ne"), "a\\;b\\,c\\\\d\\ne");

        let long = format!("SUMMARY:{}", "é".repeat(60)); // 128 octets
        let folded = fold(&long);
        for line in folded.trim_end_matches("\r\n").split("\r\n") {
            assert!(line.len() <= 75, "line of {} octets", line.len());
        }
        // Unfolding restores the original
        assert_eq!(folded.trim_end_matches("\r\n").replace("\r\n ", ""), long);
    }
}
