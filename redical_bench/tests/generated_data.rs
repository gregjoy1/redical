//! Check generated data against the real parser and RRULE engine in redical_core.

use std::collections::HashSet;

use redical_bench::generate::{generate_calendar, GeneratedEvent};
use redical_bench::tier::{calendar_specs, Tier};
use redical_core::{Event, EventOccurrenceOverride};

fn parse_event(event: &GeneratedEvent) -> Event {
    let mut parsed = Event::parse_ical(&event.uid, &event.properties.join(" "))
        .unwrap_or_else(|error| panic!("{} failed to parse: {error}", event.uid));

    parsed
        .validate()
        .unwrap_or_else(|error| panic!("{} failed to validate: {error}", event.uid));

    parsed
}

/// The UTC timestamps of the Event's Occurrences, up to `until`.
fn occurrences_until(event: &Event, until: i64) -> HashSet<i64> {
    let rrule_set = event.schedule_properties.parsed_rrule_set.as_ref().unwrap();

    rrule_set
        .into_iter()
        .map(|date_time| date_time.timestamp())
        .take_while(|timestamp| *timestamp <= until)
        .collect()
}

fn utc_timestamp(date: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(date, "%Y%m%dT%H%M%SZ")
        .unwrap()
        .and_utc()
        .timestamp()
}

#[test]
fn events_and_overrides_parse_and_overrides_fall_on_real_occurrences() {
    let specs = calendar_specs(Tier::Scaled(1));

    for (index, spec) in specs.iter().enumerate().take(18) {
        let calendar = generate_calendar(11, index, spec);

        for event in &calendar.events {
            let parsed = parse_event(event);

            let dates: Vec<i64> = event
                .overrides
                .iter()
                .map(|event_override| utc_timestamp(&event_override.date))
                .chain(event.free_dates.iter().map(|date| utc_timestamp(date)))
                .collect();

            let Some(latest) = dates.iter().max() else {
                continue;
            };

            let occurrences = occurrences_until(&parsed, *latest);

            for date in &dates {
                assert!(
                    occurrences.contains(date),
                    "{} has no Occurrence at {date}: {:?}",
                    event.uid,
                    event.properties
                );
            }

            for event_override in &event.overrides {
                EventOccurrenceOverride::parse_ical(
                    &event_override.date,
                    &event_override.properties.join(" "),
                )
                .unwrap_or_else(|error| panic!("{} override failed: {error}", event.uid));
            }
        }
    }
}

#[test]
fn passive_properties_survive_parsing() {
    let spec = &calendar_specs(Tier::Scaled(1))[16];
    let calendar = generate_calendar(11, 16, spec);

    let mut names = HashSet::new();

    for event in &calendar.events {
        for property in parse_event(event).passive_properties.properties {
            names.insert(property.get_property_name());
        }
    }

    for expected in [
        "ORGANIZER",
        "SUMMARY",
        "X-EVENT-TYPE",
        "LOCATION",
        "IMAGE",
        "X-TICKET",
    ] {
        assert!(
            names.contains(expected),
            "{expected} missing from {names:?}"
        );
    }
}
