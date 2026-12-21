//! The timeline's periods: a week or a month of days, a quarter of weeks, a
//! year of months. Squares follow the local calendar, so a day can be 23 or
//! 25 hours long.

use jiff::ToSpan;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeriodKind {
    Week,
    Month,
    Quarter,
    Year,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Period {
    pub kind: PeriodKind,
    /// First local day of each square, plus the day after the last one.
    pub days: Vec<Date>,
    /// The same edges as UTC unix seconds.
    pub edges: Vec<i64>,
}

fn out_of_range(e: jiff::Error) -> Error {
    Error::Invalid(format!("date out of range: {e}"))
}

impl Period {
    /// The period whose last square holds `last`.
    pub fn ending(kind: PeriodKind, last: Date, tz: &TimeZone) -> Result<Period> {
        let (first, step, slots) = match kind {
            PeriodKind::Week => (last.checked_sub(6.days()), 1.day(), 7),
            PeriodKind::Month => (last.checked_sub(29.days()), 1.day(), 30),
            PeriodKind::Quarter => {
                let into_week = i64::from(last.weekday().to_monday_zero_offset());
                (last.checked_sub((12 * 7 + into_week).days()), 1.week(), 13)
            }
            PeriodKind::Year => (last.first_of_month().checked_sub(11.months()), 1.month(), 12),
        };
        let first = first.map_err(out_of_range)?;
        let days = (0..=slots)
            .map(|i| first.checked_add(step.checked_mul(i)?))
            .collect::<std::result::Result<Vec<Date>, _>>()
            .map_err(out_of_range)?;
        let edges = days
            .iter()
            .map(|d| Ok(d.to_zoned_datetime(tz.clone())?.timestamp().as_second()))
            .collect::<std::result::Result<Vec<i64>, _>>()
            .map_err(out_of_range)?;
        Ok(Period { kind, days, edges })
    }

    pub fn slots(&self) -> usize {
        self.edges.len() - 1
    }

    /// The start (inclusive) and the end (exclusive).
    pub fn bounds(&self) -> (i64, i64) {
        (self.edges[0], self.edges[self.slots()])
    }

    pub fn slot_of(&self, at: i64) -> Option<usize> {
        let (from, to) = self.bounds();
        (from..to).contains(&at).then(|| self.edges.partition_point(|e| *e <= at) - 1)
    }
}

/// `last` moved by `by` whole periods.
pub fn shift(kind: PeriodKind, last: Date, by: i32) -> Result<Date> {
    let by = i64::from(by);
    let span = match kind {
        PeriodKind::Week => (7 * by).days(),
        PeriodKind::Month => (30 * by).days(),
        PeriodKind::Quarter => (91 * by).days(),
        PeriodKind::Year => (12 * by).months(),
    };
    last.checked_add(span).map_err(out_of_range)
}

#[cfg(test)]
mod tests {
    use jiff::civil::{Date, date};
    use jiff::tz::TimeZone;

    use super::*;

    fn period(kind: PeriodKind, last: Date) -> Period {
        Period::ending(kind, last, &TimeZone::get("Europe/Helsinki").unwrap()).unwrap()
    }

    #[test]
    fn week_ends_on_the_last_day() {
        let p = period(PeriodKind::Week, date(2026, 12, 21));
        assert_eq!(p.slots(), 7);
        assert_eq!((p.days[0], p.days[7]), (date(2026, 12, 15), date(2026, 12, 22)));
    }

    #[test]
    fn month_is_thirty_days() {
        let p = period(PeriodKind::Month, date(2026, 12, 21));
        assert_eq!(p.slots(), 30);
        assert_eq!(p.days[0], date(2026, 11, 22));
    }

    #[test]
    fn quarter_is_thirteen_monday_weeks() {
        let p = period(PeriodKind::Quarter, date(2026, 12, 23));
        assert_eq!(p.slots(), 13);
        assert_eq!((p.days[0], p.days[12], p.days[13]), (date(2026, 9, 28), date(2026, 12, 21), date(2026, 12, 28)));
    }

    #[test]
    fn year_is_twelve_calendar_months() {
        let p = period(PeriodKind::Year, date(2026, 12, 21));
        assert_eq!(p.slots(), 12);
        assert_eq!((p.days[0], p.days[12]), (date(2026, 1, 1), date(2027, 1, 1)));
    }

    #[test]
    fn clock_changes_make_long_and_short_days() {
        let hours = |p: &Period, day: Date| {
            let i = p.days.iter().position(|d| *d == day).unwrap();
            (p.edges[i + 1] - p.edges[i]) / 3600
        };
        assert_eq!(hours(&period(PeriodKind::Week, date(2026, 10, 27)), date(2026, 10, 25)), 25);
        assert_eq!(hours(&period(PeriodKind::Week, date(2026, 3, 31)), date(2026, 3, 29)), 23);
    }

    #[test]
    fn a_square_holds_its_start_but_not_its_end() {
        let p = period(PeriodKind::Week, date(2026, 12, 21));
        assert_eq!(p.slot_of(p.edges[0]), Some(0));
        assert_eq!(p.slot_of(p.edges[1]), Some(1));
        assert_eq!(p.slot_of(p.edges[7] - 1), Some(6));
        assert_eq!(p.slot_of(p.edges[0] - 1), None);
        assert_eq!(p.slot_of(p.edges[7]), None);
        assert_eq!(p.bounds(), (p.edges[0], p.edges[7]));
    }

    #[test]
    fn shift_moves_whole_periods() {
        let back = |kind| shift(kind, date(2026, 12, 21), -1).unwrap();
        assert_eq!(back(PeriodKind::Week), date(2026, 12, 14));
        assert_eq!(back(PeriodKind::Month), date(2026, 11, 21));
        assert_eq!(back(PeriodKind::Quarter), date(2026, 9, 21));
        assert_eq!(back(PeriodKind::Year), date(2025, 12, 21));
    }
}
