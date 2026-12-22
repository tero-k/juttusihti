//! Display formatting. Timestamps are stored in UTC and shown in local time.

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use juttusihti_core::timeline_period::{Period, PeriodKind};

pub fn local(ts: i64) -> Option<ZonedDateTime> {
    Timestamp::from_second(ts).ok().map(|t| t.to_zoned_datetime(TimeZone::system()))
}

/// Compact list date: time for today, day and month otherwise.
pub fn list_date(ts: i64) -> String {
    let Some(d) = local(ts) else { return String::new() };
    let now = ZonedDateTime::now();
    if d.date() == now.date() {
        d.strftime("%H:%M").to_string()
    } else if d.year() == now.year() {
        d.strftime("%-d.%-m.").to_string()
    } else {
        d.strftime("%-d.%-m.%Y").to_string()
    }
}

pub fn full_date(ts: i64) -> String {
    local(ts).map(|d| d.strftime("%-d.%-m.%Y %H:%M").to_string()).unwrap_or_default()
}

/// A timeline square's date: "19.12.", "14.12.–20.12." or "12/2026".
pub fn square_date(p: &Period, slot: usize) -> String {
    let day = |d: jiff::civil::Date| d.strftime("%-d.%-m.").to_string();
    let first = p.days[slot];
    match p.kind {
        PeriodKind::Week | PeriodKind::Month => day(first),
        PeriodKind::Quarter => format!("{}–{}", day(first), day(p.days[slot + 1].yesterday().unwrap_or(first))),
        PeriodKind::Year => first.strftime("%-m/%Y").to_string(),
    }
}

/// When an article in a square came: the time in a day's square, else the date too.
pub fn square_time(p: &Period, at: i64) -> String {
    let format = match p.kind {
        PeriodKind::Week | PeriodKind::Month => "%H:%M",
        PeriodKind::Quarter | PeriodKind::Year => "%-d.%-m. %H:%M",
    };
    local(at).map(|d| d.strftime(format).to_string()).unwrap_or_default()
}

/// A period's first and last day.
pub fn period_dates(p: &Period) -> String {
    let day = |d: jiff::civil::Date| d.strftime("%-d.%-m.%Y").to_string();
    let end = p.days[p.slots()];
    format!("{} – {}", day(p.days[0]), day(end.yesterday().unwrap_or(end)))
}

/// "16.11.", with the year when it is not this one.
fn day(d: &ZonedDateTime) -> String {
    let format = if d.year() == ZonedDateTime::now().year() { "%-d.%-m." } else { "%-d.%-m.%Y" };
    d.strftime(format).to_string()
}

/// "16.11. 18:32", with the year when it is not this one.
pub fn day_time(ts: i64) -> String {
    local(ts).map(|d| format!("{} {}", day(&d), d.strftime("%H:%M"))).unwrap_or_default()
}

/// "16.11.–21.12.", or one date when both are the same day.
pub fn date_range(first: i64, last: i64) -> String {
    match (local(first), local(last)) {
        (Some(a), Some(b)) if a.date() != b.date() => format!("{}–{}", day(&a), day(&b)),
        (Some(a), _) => day(&a),
        _ => String::new(),
    }
}

/// How long after an article the next one came: "19 h later".
pub fn later(secs: i64) -> String {
    const HOUR: i64 = 3_600;
    match secs {
        ..60 => "same time".into(),
        60..HOUR => format!("{} min later", secs / 60),
        _ if secs < 48 * HOUR => format!("{} h later", secs / HOUR),
        _ => format!("{} days later", (secs + 12 * HOUR) / (24 * HOUR)),
    }
}

/// Splits a search snippet into (text, highlighted) segments.
pub fn snippet_segments(snippet: &str) -> Vec<(String, bool)> {
    use juttusihti_core::search::{HIGHLIGHT_END, HIGHLIGHT_START};
    let mut out = Vec::new();
    let mut current = String::new();
    let mut highlighted = false;
    for ch in snippet.chars() {
        if ch == HIGHLIGHT_START || ch == HIGHLIGHT_END {
            if !current.is_empty() {
                out.push((std::mem::take(&mut current), highlighted));
            }
            highlighted = ch == HIGHLIGHT_START;
        } else if ch == '\n' {
            current.push(' ');
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        out.push((current, highlighted));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_say_the_year_only_when_it_differs() {
        let now = ZonedDateTime::now().timestamp().as_second();
        let this_year = date_range(now, now);
        assert!(this_year.ends_with('.') && !this_year.contains('–'), "{this_year}");
        assert!(day_time(now).starts_with(&format!("{this_year} ")));
        // 1.6.2020 and 3.6.2020, at noon UTC.
        assert_eq!(date_range(1_591_012_800, 1_591_185_600), "1.6.2020–3.6.2020");
    }

    #[test]
    fn how_much_later() {
        const H: i64 = 3_600;
        let cases = [
            (0, "same time"),
            (59, "same time"),
            (60, "1 min later"),
            (H - 1, "59 min later"),
            (2 * H, "2 h later"),
            (47 * H, "47 h later"),
            (48 * H, "2 days later"),
            (87 * H, "4 days later"),
        ];
        for (secs, want) in cases {
            assert_eq!(later(secs), want);
        }
    }

    #[test]
    fn date_formats_drop_leading_zeros() {
        let d = jiff::civil::date(2026, 3, 7).at(9, 5, 0, 0).to_zoned_datetime(TimeZone::UTC).unwrap();
        assert_eq!(d.strftime("%-d.%-m.%Y %H:%M").to_string(), "7.3.2026 09:05");
        assert_eq!(d.strftime("%-d.%-m.").to_string(), "7.3.");
        assert_eq!(d.strftime("%-m/%Y").to_string(), "3/2026");
    }

    #[test]
    fn local_keeps_the_instant() {
        assert_eq!(local(1_790_812_800).map(|d| d.timestamp().as_second()), Some(1_790_812_800));
    }

    #[test]
    fn squares_are_named_after_their_dates() {
        use jiff::civil::date;
        let p = |kind| Period::ending(kind, date(2026, 12, 21), &TimeZone::system()).unwrap();
        let (week, quarter, year) = (p(PeriodKind::Week), p(PeriodKind::Quarter), p(PeriodKind::Year));
        assert_eq!(square_date(&week, 4), "19.12.");
        assert_eq!(square_date(&quarter, 11), "14.12.–20.12.");
        assert_eq!(square_date(&year, 11), "12/2026");
        let at = week.edges[4] + 21 * 3_600 + 10 * 60;
        assert_eq!(square_time(&week, at), "21:10");
        assert_eq!(square_time(&quarter, at), "19.12. 21:10");
        assert_eq!(period_dates(&week), "15.12.2026 – 21.12.2026");
    }

    #[test]
    fn splits_highlights() {
        let s = format!("a {}sää{} b", '\u{2}', '\u{3}');
        assert_eq!(
            snippet_segments(&s),
            vec![("a ".to_string(), false), ("sää".to_string(), true), (" b".to_string(), false)]
        );
    }
}
