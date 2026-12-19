//! Display formatting. Timestamps are stored in UTC and shown in local time.

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};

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
    fn splits_highlights() {
        let s = format!("a {}sää{} b", '\u{2}', '\u{3}');
        assert_eq!(
            snippet_segments(&s),
            vec![("a ".to_string(), false), ("sää".to_string(), true), (" b".to_string(), false)]
        );
    }
}
