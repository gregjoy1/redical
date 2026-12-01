//! The manifest the seeder writes next to the RESP file. The driver reads it to pick Calendars,
//! Events, and filter values that exist in the seeded data.

use serde::{Deserialize, Serialize};

use crate::generate::{GeneratedCalendar, GeneratedEvent};

pub const SAMPLE_EVENTS_PER_CALENDAR: usize = 100;
const TOP_VALUES: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub tier: String,
    pub seed: u64,
    pub now: String,
    pub calendars: Vec<CalendarManifest>,
    pub stats: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarManifest {
    pub key: String,
    pub event_count: usize,
    pub override_count: usize,
    /// The most used X-CALENDAR Related-To values, most used first.
    pub x_calendars: Vec<String>,
    /// The most used categories, most used first.
    pub categories: Vec<String>,
    pub geo: Vec<(f64, f64)>,
    pub samples: Vec<SampleEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleEvent {
    pub uid: String,
    pub recurring: bool,
    pub properties: Vec<String>,
    /// UTC starts of seeded Overrides, up to 20.
    pub override_dates: Vec<String>,
    pub override_count: usize,
    /// UTC starts of Occurrences without an Override.
    pub free_dates: Vec<String>,
}

fn most_used<'a>(values: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut counts = std::collections::HashMap::<&String, usize>::new();

    for value in values {
        *counts.entry(value).or_default() += 1;
    }

    let mut sorted: Vec<(&String, usize)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));

    sorted
        .into_iter()
        .take(TOP_VALUES)
        .map(|(value, _)| value.clone())
        .collect()
}

fn sample(event: &GeneratedEvent) -> SampleEvent {
    SampleEvent {
        uid: event.uid.clone(),
        recurring: event.recurring,
        properties: event.properties.clone(),
        override_dates: event
            .overrides
            .iter()
            .take(20)
            .map(|event_override| event_override.date.clone())
            .collect(),
        override_count: event.overrides.len(),
        free_dates: event.free_dates.clone(),
    }
}

impl CalendarManifest {
    pub fn from_calendar(calendar: &GeneratedCalendar) -> Self {
        let events = &calendar.events;

        let step = (events.len() / SAMPLE_EVENTS_PER_CALENDAR).max(1);

        let mut samples: Vec<SampleEvent> = events.iter().step_by(step).map(sample).collect();

        // Always include the Events with the most Overrides, as they are the costly ones.
        let mut heaviest: Vec<&GeneratedEvent> = events.iter().collect();
        heaviest.sort_by_key(|event| std::cmp::Reverse(event.overrides.len()));

        for event in heaviest.into_iter().take(3) {
            if !samples.iter().any(|sample| sample.uid == event.uid) {
                samples.push(sample(event));
            }
        }

        let mut geo: Vec<(f64, f64)> = events.iter().filter_map(|event| event.geo).collect();
        geo.dedup();
        geo.truncate(TOP_VALUES);

        CalendarManifest {
            key: calendar.key.clone(),
            event_count: events.len(),
            override_count: calendar.override_count(),
            x_calendars: most_used(events.iter().map(|event| &event.x_calendar)),
            categories: most_used(events.iter().flat_map(|event| &event.categories)),
            geo,
            samples,
        }
    }
}
