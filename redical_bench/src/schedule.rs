//! Event Schedules the seeder generates, and the Occurrences they produce.
//!
//! The seeder only generates rule shapes whose Occurrences are easy to compute: each rule
//! repeats DTSTART at a fixed step. So the seeder can pick real Occurrences for EXDATE and
//! Overrides without running the full RRULE engine.

use chrono::{Datelike, Months, NaiveDateTime, TimeDelta, TimeZone, Weekday};
use chrono_tz::Tz;

pub const LOCAL_FORMAT: &str = "%Y%m%dT%H%M%S";
pub const UTC_FORMAT: &str = "%Y%m%dT%H%M%SZ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frequency {
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

impl Frequency {
    pub fn name(self) -> &'static str {
        match self {
            Frequency::Hourly => "HOURLY",
            Frequency::Daily => "DAILY",
            Frequency::Weekly => "WEEKLY",
            Frequency::Monthly => "MONTHLY",
            Frequency::Yearly => "YEARLY",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    Unbounded,
    /// A UTC timestamp.
    Until(i64),
    Count(usize),
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub frequency: Frequency,
    pub interval: u32,
    pub bound: Bound,
    /// The first day is always the DTSTART weekday.
    pub by_day: Vec<Weekday>,
    pub by_month_day: Option<u32>,
    pub week_start: Option<Weekday>,
}

#[derive(Debug, Clone)]
pub struct Schedule {
    pub tz: Tz,
    pub dtstart: NaiveDateTime,
    pub rule: Option<Rule>,
}

fn weekday_code(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "MO",
        Weekday::Tue => "TU",
        Weekday::Wed => "WE",
        Weekday::Thu => "TH",
        Weekday::Fri => "FR",
        Weekday::Sat => "SA",
        Weekday::Sun => "SU",
    }
}

impl Schedule {
    pub fn render_dtstart(&self) -> String {
        format!(
            "DTSTART;TZID={}:{}",
            self.tz.name(),
            self.dtstart.format(LOCAL_FORMAT)
        )
    }

    pub fn render_rrule(&self) -> Option<String> {
        let rule = self.rule.as_ref()?;

        let mut parts = vec![
            format!("FREQ={}", rule.frequency.name()),
            format!("INTERVAL={}", rule.interval),
        ];

        if !rule.by_day.is_empty() {
            let days: Vec<&str> = rule.by_day.iter().map(|day| weekday_code(*day)).collect();

            parts.push(format!("BYDAY={}", days.join(",")));
        }

        if let Some(day) = rule.by_month_day {
            parts.push(format!("BYMONTHDAY={day}"));
        }

        if let Some(week_start) = rule.week_start {
            parts.push(format!("WKST={}", weekday_code(week_start)));
        }

        match rule.bound {
            Bound::Unbounded => {}
            Bound::Until(timestamp) => parts.push(format!("UNTIL={}", format_utc(timestamp))),
            Bound::Count(count) => parts.push(format!("COUNT={count}")),
        }

        Some(format!("RRULE:{}", parts.join(";")))
    }

    fn step_is_exact(&self, rule: &Rule) -> bool {
        rule.frequency != Frequency::Weekly || rule.by_day.len() == 1 || self.is_every_day(rule)
    }

    fn is_every_day(&self, rule: &Rule) -> bool {
        rule.frequency == Frequency::Weekly && rule.by_day.len() == 7 && rule.interval == 1
    }

    /// Whether the seeder may attach EXDATE values and Overrides to this Schedule.
    pub fn supports_picking_occurrences(&self) -> bool {
        match &self.rule {
            None => true,
            Some(rule) => {
                rule.frequency != Frequency::Hourly
                    && (self.step_is_exact(rule) || !matches!(rule.bound, Bound::Count(_)))
            }
        }
    }

    fn local_occurrence(&self, index: usize) -> Option<NaiveDateTime> {
        let Some(rule) = &self.rule else {
            return (index == 0).then_some(self.dtstart);
        };

        let steps = index as u64 * rule.interval as u64;

        match rule.frequency {
            Frequency::Hourly => None,
            Frequency::Daily => self
                .dtstart
                .checked_add_signed(TimeDelta::days(steps as i64)),
            Frequency::Weekly if self.is_every_day(rule) => self
                .dtstart
                .checked_add_signed(TimeDelta::days(index as i64)),
            Frequency::Weekly => self
                .dtstart
                .checked_add_signed(TimeDelta::days(7 * steps as i64)),
            Frequency::Monthly => self
                .dtstart
                .checked_add_months(Months::new(u32::try_from(steps).ok()?)),
            Frequency::Yearly => self
                .dtstart
                .checked_add_months(Months::new(u32::try_from(steps * 12).ok()?)),
        }
    }

    /// The UTC timestamp of the Occurrence at `index`, ignoring the bound.
    fn unbounded_occurrence(&self, index: usize) -> Option<i64> {
        if let Some(Rule {
            frequency: Frequency::Hourly,
            interval,
            ..
        }) = &self.rule
        {
            let start = self.to_utc(self.dtstart)?;

            return Some(start + index as i64 * *interval as i64 * 3_600);
        }

        self.to_utc(self.local_occurrence(index)?)
    }

    fn to_utc(&self, local: NaiveDateTime) -> Option<i64> {
        self.tz
            .from_local_datetime(&local)
            .earliest()
            .map(|date_time| date_time.timestamp())
    }

    pub fn occurrence(&self, index: usize) -> Option<i64> {
        let timestamp = self.unbounded_occurrence(index)?;

        match self.rule.as_ref().map(|rule| rule.bound) {
            Some(Bound::Count(count)) if index >= count => None,
            Some(Bound::Until(until)) if timestamp > until => None,
            _ => Some(timestamp),
        }
    }

    /// The first index whose Occurrence is at or after `timestamp`, searching `0..limit`.
    /// Returns the index of the first missing Occurrence if all are before.
    pub fn first_index_at_or_after(&self, timestamp: i64, limit: usize) -> usize {
        let (mut low, mut high) = (0, limit);

        while low < high {
            let middle = low + (high - low) / 2;

            match self.occurrence(middle) {
                Some(occurrence) if occurrence < timestamp => low = middle + 1,
                _ => high = middle,
            }
        }

        low
    }

    /// How many Occurrences fall before `horizon`, up to `limit`.
    pub fn occurrence_count_before(&self, horizon: i64, limit: usize) -> usize {
        self.first_index_at_or_after(horizon, limit)
    }

    pub fn format_local(&self, timestamp: i64) -> String {
        self.tz
            .timestamp_opt(timestamp, 0)
            .single()
            .map(|date_time| date_time.naive_local().format(LOCAL_FORMAT).to_string())
            .unwrap_or_default()
    }

    pub fn dtstart_weekday(&self) -> Weekday {
        self.dtstart.weekday()
    }
}

pub fn format_utc(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0)
        .map(|date_time| date_time.format(UTC_FORMAT).to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    use chrono::NaiveDate;

    fn local(year: i32, month: u32, day: u32, hour: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, 0, 0)
            .unwrap()
    }

    fn weekly(bound: Bound) -> Schedule {
        Schedule {
            tz: chrono_tz::Europe::London,
            dtstart: local(2026, 1, 5, 9),
            rule: Some(Rule {
                frequency: Frequency::Weekly,
                interval: 1,
                bound,
                by_day: vec![Weekday::Mon],
                by_month_day: None,
                week_start: None,
            }),
        }
    }

    #[test]
    fn weekly_occurrences_keep_local_time_across_daylight_saving() {
        let schedule = weekly(Bound::Unbounded);

        assert_eq!(
            format_utc(schedule.occurrence(0).unwrap()),
            "20260105T090000Z"
        );
        assert_eq!(
            format_utc(schedule.occurrence(20).unwrap()),
            "20260525T080000Z"
        );
    }

    #[test]
    fn count_bound_stops_occurrences() {
        let schedule = weekly(Bound::Count(3));

        assert!(schedule.occurrence(2).is_some());
        assert!(schedule.occurrence(3).is_none());
    }

    #[test]
    fn first_index_at_or_after_finds_the_boundary() {
        let schedule = weekly(Bound::Unbounded);
        let target = schedule.occurrence(10).unwrap();

        assert_eq!(schedule.first_index_at_or_after(target, 1_000), 10);
        assert_eq!(schedule.first_index_at_or_after(target - 1, 1_000), 10);
        assert_eq!(schedule.first_index_at_or_after(target + 1, 1_000), 11);
    }

    #[test]
    fn renders_rrule_with_interval_and_bound() {
        let schedule = weekly(Bound::Count(5));

        assert_eq!(
            schedule.render_rrule().unwrap(),
            "RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO;COUNT=5"
        );
    }
}
