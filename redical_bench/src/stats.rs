//! Summaries of generated data, so a run can be checked against the target distributions.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::generate::{GeneratedCalendar, PUBLIC_CLASS};
use crate::schedule::Bound;

/// The value at quantile `q` of sorted `values`.
pub fn quantile<T: Copy + Default>(sorted: &[T], q: f64) -> T {
    if sorted.is_empty() {
        return T::default();
    }

    let index = ((sorted.len() - 1) as f64 * q).round() as usize;

    sorted[index]
}

fn summary(mut values: Vec<usize>) -> Value {
    values.sort_unstable();

    let total: usize = values.iter().sum();

    json!({
        "count": values.len(),
        "total": total,
        "p50": quantile(&values, 0.5),
        "p90": quantile(&values, 0.9),
        "p99": quantile(&values, 0.99),
        "max": values.last().copied().unwrap_or(0),
    })
}

#[derive(Default)]
pub struct GenerationStats {
    events_per_calendar: Vec<usize>,
    overrides_per_calendar: Vec<usize>,
    overrides_per_event: Vec<usize>,
    exdates_per_event: Vec<usize>,
    categories_per_event: Vec<usize>,
    properties_per_event: Vec<usize>,
    recurring: usize,
    frequencies: BTreeMap<String, usize>,
    bounds: BTreeMap<String, usize>,
    timezones: BTreeMap<String, usize>,
    durations: BTreeMap<u32, usize>,
    location_types: BTreeMap<String, usize>,
    dtstart_2026: usize,
    with_geo: usize,
    public: usize,
}

fn share(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        return 0.0;
    }

    (part as f64 / whole as f64 * 1_000.0).round() / 1_000.0
}

fn shares<K: ToString>(counts: &BTreeMap<K, usize>, whole: usize) -> Value {
    counts
        .iter()
        .map(|(key, count)| (key.to_string(), json!(share(*count, whole))))
        .collect::<serde_json::Map<String, Value>>()
        .into()
}

impl GenerationStats {
    pub fn add(&mut self, calendar: &GeneratedCalendar) {
        self.events_per_calendar.push(calendar.events.len());
        self.overrides_per_calendar.push(calendar.override_count());

        for event in &calendar.events {
            self.overrides_per_event.push(event.overrides.len());
            self.properties_per_event.push(event.properties.len());
            self.categories_per_event.push(event.categories.len());

            if event.exdate_count > 0 {
                self.exdates_per_event.push(event.exdate_count);
            }

            if event.recurring {
                self.recurring += 1;
            }

            if let Some(frequency) = event.frequency {
                *self.frequencies.entry(frequency.name().into()).or_default() += 1;
            }

            if let Some(bound) = event.bound {
                let name = match bound {
                    Bound::Unbounded => "UNBOUNDED",
                    Bound::Until(_) => "UNTIL",
                    Bound::Count(_) => "COUNT",
                };

                *self.bounds.entry(name.into()).or_default() += 1;
            }

            *self.timezones.entry(event.tz.name().into()).or_default() += 1;
            *self.durations.entry(event.duration_minutes).or_default() += 1;

            if let Some(location_type) = event.location_type {
                *self.location_types.entry(location_type.into()).or_default() += 1;
            }

            if event.dtstart_year == 2026 {
                self.dtstart_2026 += 1;
            }

            if event.geo.is_some() {
                self.with_geo += 1;
            }

            if event.class == PUBLIC_CLASS {
                self.public += 1;
            }
        }
    }

    pub fn to_json(&self) -> Value {
        let events = self.overrides_per_event.len();
        let without_overrides = self
            .overrides_per_event
            .iter()
            .filter(|count| **count == 0)
            .count();

        let with_overrides: Vec<usize> = self
            .overrides_per_event
            .iter()
            .copied()
            .filter(|count| *count > 0)
            .collect();

        let with_categories: Vec<usize> = self
            .categories_per_event
            .iter()
            .copied()
            .filter(|count| *count > 0)
            .collect();

        json!({
            "calendars": self.events_per_calendar.len(),
            "events_per_calendar": summary(self.events_per_calendar.clone()),
            "overrides_per_calendar": summary(self.overrides_per_calendar.clone()),
            "events_without_overrides_share": share(without_overrides, events),
            "overrides_per_event_when_any": summary(with_overrides.clone()),
            "exdate_share": share(self.exdates_per_event.len(), events),
            "exdates_per_event_when_any": summary(self.exdates_per_event.clone()),
            "categories_share": share(with_categories.len(), events),
            "categories_per_event_when_any": summary(with_categories),
            "properties_per_event": summary(self.properties_per_event.clone()),
            "recurring_share": share(self.recurring, events),
            "frequency_shares_of_rules": shares(&self.frequencies, self.recurring),
            "bound_shares_of_rules": shares(&self.bounds, self.recurring),
            "dtstart_2026_share": share(self.dtstart_2026, events),
            "timezone_shares": shares(&self.timezones, events),
            "duration_minute_shares": shares(&self.durations, events),
            "location_type_shares": shares(&self.location_types, events),
            "geo_share": share(self.with_geo, events),
            "public_class_share": share(self.public, events),
        })
    }
}
