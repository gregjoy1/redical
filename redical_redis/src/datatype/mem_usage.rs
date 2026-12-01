//! Estimate how many heap bytes a Calendar holds, for `MEMORY USAGE`.
//!
//! The estimate has two parts:
//!
//! 1. Property payload: the bincode size of the Calendar. This counts the string and list bytes
//!    held by every event and override property without allocating a buffer.
//! 2. Structure: a walk over the events, overrides, collections, and indexes that adds the
//!    fixed size of each struct and an allowance for collection overhead.
//!
//! The result aims to be within 2x of the real heap size. It is O(events + overrides + index
//! entries).

use std::collections::HashMap;
use std::hash::Hash;
use std::mem::{size_of, size_of_val};

use crate::core::{
    Calendar, Event, EventOccurrenceOverride, GeoPoint, IndexedConclusion, IndexedProperties,
    InvertedCalendarIndex, InvertedCalendarIndexTerm, InvertedEventIndex, KeyValuePair,
    PassiveProperties,
};

// A BTreeMap node holds up to 11 entries and is usually part full, so each entry costs more than
// its own size.
const BTREE_ENTRY_OVERHEAD_FACTOR_NUMERATOR: usize = 3;
const BTREE_ENTRY_OVERHEAD_FACTOR_DENOMINATOR: usize = 2;

// The parsed rrule set holds weekday, month, and hour lists that the bincode payload does not see.
const RRULE_HEAP_ALLOWANCE: usize = 256;

pub(crate) fn estimate_calendar_heap_size(calendar: &Calendar) -> usize {
    let payload = serialized_size(calendar);

    let events: usize = calendar
        .events
        .iter()
        .map(|(uid, event)| event_entry_size(uid, event))
        .sum();

    let indexes = calendar_index_size(&calendar.indexed_categories)
        + calendar_index_size(&calendar.indexed_location_type)
        + calendar_index_size(&calendar.indexed_related_to)
        + calendar_index_size(&calendar.indexed_class)
        + geo_index_size(calendar);

    size_of::<Calendar>() + payload + events + indexes
}

fn serialized_size(calendar: &Calendar) -> usize {
    let mut writer = bincode::enc::write::SizeWriter::default();

    match bincode::serde::encode_into_writer(calendar, &mut writer, bincode::config::legacy()) {
        Ok(()) => writer.bytes_written,
        Err(_) => 0,
    }
}

fn btree_entry_size(entry_size: usize) -> usize {
    entry_size * BTREE_ENTRY_OVERHEAD_FACTOR_NUMERATOR / BTREE_ENTRY_OVERHEAD_FACTOR_DENOMINATOR
}

fn hash_map_size<K, V>(map: &HashMap<K, V>) -> usize {
    // hashbrown stores each entry plus one control byte per bucket.
    map.capacity() * (size_of::<(K, V)>() + 1)
}

fn event_entry_size(uid: &String, event: &Event) -> usize {
    let key = btree_entry_size(size_of::<(String, Box<Event>)>()) + uid.capacity();

    let overrides: usize = event.overrides.values().map(override_size).sum::<usize>()
        + btree_entry_size(event.overrides.len() * size_of::<(i64, EventOccurrenceOverride)>());

    let rrule_set = event
        .schedule_properties
        .parsed_rrule_set
        .as_ref()
        .map_or(0, |rrule_set| {
            let rrules = rrule_set.get_rrule().len() + rrule_set.get_exrule().len();
            let dates = rrule_set.get_rdate().len() + rrule_set.get_exdate().len();

            rrule_set.get_rrule().first().map_or(0, |rrule| {
                rrules * (size_of_val(rrule) + RRULE_HEAP_ALLOWANCE)
            }) + dates * size_of_val(rrule_set.get_dt_start())
        });

    let exdates = event
        .schedule_properties
        .exdates
        .as_ref()
        .map_or(0, hash_set_size);

    let event_indexes = event
        .indexed_categories
        .as_ref()
        .map_or(0, event_index_size)
        + event
            .indexed_location_type
            .as_ref()
            .map_or(0, event_index_size)
        + event
            .indexed_related_to
            .as_ref()
            .map_or(0, event_index_size)
        + event.indexed_geo.as_ref().map_or(0, event_index_size)
        + event.indexed_class.as_ref().map_or(0, event_index_size);

    size_of::<Event>()
        + key
        + overrides
        + rrule_set
        + exdates
        + event_indexes
        + properties_size(&event.indexed_properties, &event.passive_properties)
}

fn override_size(event_occurrence_override: &EventOccurrenceOverride) -> usize {
    properties_size(
        &event_occurrence_override.indexed_properties,
        &event_occurrence_override.passive_properties,
    )
}

fn hash_set_size<T>(set: &std::collections::HashSet<T>) -> usize {
    set.capacity() * (size_of::<T>() + 1)
}

fn properties_size(indexed: &IndexedProperties, passive: &PassiveProperties) -> usize {
    let related_to = indexed.related_to.as_ref().map_or(0, hash_set_size);
    let categories = indexed.categories.as_ref().map_or(0, hash_set_size);

    let passive = passive.properties.first().map_or(0, |property| {
        btree_entry_size(passive.properties.len() * size_of_val(property))
    });

    related_to + categories + passive
}

/// Heap bytes an index key holds beyond its own inline size.
trait IndexKeyHeapSize {
    fn heap_size(&self) -> usize;
}

impl IndexKeyHeapSize for String {
    fn heap_size(&self) -> usize {
        self.capacity()
    }
}

impl IndexKeyHeapSize for KeyValuePair {
    fn heap_size(&self) -> usize {
        self.key.capacity() + self.value.capacity()
    }
}

impl IndexKeyHeapSize for GeoPoint {
    fn heap_size(&self) -> usize {
        0
    }
}

fn indexed_conclusion_size(indexed_conclusion: &IndexedConclusion) -> usize {
    match indexed_conclusion {
        IndexedConclusion::Include(exceptions) | IndexedConclusion::Exclude(exceptions) => {
            exceptions.as_ref().map_or(0, hash_set_size)
        }
    }
}

fn event_index_size<K>(index: &InvertedEventIndex<K>) -> usize
where
    K: Hash + Clone + Eq + IndexKeyHeapSize,
{
    let entries: usize = index
        .terms
        .iter()
        .map(|(key, indexed_conclusion)| {
            key.heap_size() + indexed_conclusion_size(indexed_conclusion)
        })
        .sum();

    hash_map_size(&index.terms) + entries
}

fn calendar_index_term_size(term: &InvertedCalendarIndexTerm) -> usize {
    let entries: usize = term
        .events
        .iter()
        .map(|(event_uid, indexed_conclusion)| {
            event_uid.capacity() + indexed_conclusion_size(indexed_conclusion)
        })
        .sum();

    hash_map_size(&term.events) + entries
}

fn calendar_index_size<K>(index: &InvertedCalendarIndex<K>) -> usize
where
    K: Hash + Clone + Eq + IndexKeyHeapSize,
{
    let entries: usize = index
        .terms
        .iter()
        .map(|(key, term)| key.heap_size() + calendar_index_term_size(term))
        .sum();

    hash_map_size(&index.terms) + entries
}

fn geo_index_size(calendar: &Calendar) -> usize {
    let coords = &calendar.indexed_geo.coords;

    let entries: usize = coords
        .iter()
        .map(|entry| size_of_val(entry) + calendar_index_term_size(&entry.data))
        .sum();

    // R-tree parent nodes add roughly a quarter on top of the leaf entries.
    entries + entries / 4
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::alloc_tracking::net_bytes_allocated_during;
    use crate::core::Event;

    fn build_calendar(event_count: usize, overrides_per_event: usize) -> Calendar {
        let mut calendar = Calendar::new(String::from("MEM_USAGE_CALENDAR"));

        for event_index in 0..event_count {
            let mut event = Event::parse_ical(
                &format!("EVENT_{event_index}"),
                &format!(
                    "DTSTART;TZID=Europe/London:20260105T090000 DURATION:PT45M \
                     RRULE:FREQ=WEEKLY;INTERVAL=1;BYDAY=MO \
                     EXDATE;TZID=Europe/London:20260112T090000,20260119T090000 \
                     SUMMARY:Morning class number {event_index} \
                     LOCATION:Studio {event_index}, 1 High Street, London \
                     X-EVENT-TYPE:CLASS \
                     X-TICKET;X-SLUG=ticket-{event_index};X-TYPE=PAID;X-COST=1200:Ticket \
                     CATEGORIES:YOGA,PILATES,CATEGORY_{event_index} \
                     LOCATION-TYPE:IN-PERSON \
                     GEO:51.5{event_index};-0.1{event_index} \
                     CLASS:X-PUB-AVL \
                     RELATED-TO;RELTYPE=X-ACCOUNT:ACCOUNT_{event_index} \
                     RELATED-TO;RELTYPE=X-CALENDAR:CALENDAR_{event_index} \
                     RELATED-TO;RELTYPE=X-ENTRY:ENTRY_{event_index} \
                     LAST-MODIFIED:20260101T000000Z"
                ),
            )
            .unwrap();

            event.validate().unwrap();

            for week in 0..overrides_per_event {
                let event_occurrence_override = EventOccurrenceOverride::parse_ical(
                    &format!("2026{:02}{:02}T090000Z", 2 + week / 4, 2 + (week % 4) * 7),
                    &format!(
                        "RELATED-TO;RELTYPE=X-ACCOUNT:ACCOUNT_{event_index} \
                         RELATED-TO;RELTYPE=X-CALENDAR:CALENDAR_{event_index} \
                         RELATED-TO;RELTYPE=X-ENTRY:ENTRY_{event_index} \
                         RELATED-TO;RELTYPE=X-SCHEDULED-OCCURRENCE:OCCURRENCE_{event_index}_{week} \
                         LAST-MODIFIED:20260101T000000Z"
                    ),
                )
                .unwrap();

                event
                    .override_occurrence(&event_occurrence_override, true)
                    .unwrap();
            }

            calendar.insert_event(event);
        }

        calendar.validate_and_rebuild_indexes().unwrap();

        calendar
    }

    fn assert_within_2x_of_measured(calendar: &Calendar) {
        let mut cloned = None;

        let measured = net_bytes_allocated_during(|| {
            cloned = Some(calendar.clone());
        });

        let estimate = estimate_calendar_heap_size(calendar);

        assert!(
            estimate * 2 >= measured && estimate <= measured * 2,
            "estimate {estimate} is not within 2x of measured {measured}"
        );
    }

    #[test]
    fn estimate_is_within_2x_of_measured_heap_for_events_without_overrides() {
        assert_within_2x_of_measured(&build_calendar(50, 0));
    }

    #[test]
    fn estimate_is_within_2x_of_measured_heap_for_events_with_overrides() {
        assert_within_2x_of_measured(&build_calendar(20, 30));
    }

    #[test]
    fn estimate_grows_with_overrides() {
        let without_overrides = estimate_calendar_heap_size(&build_calendar(10, 0));
        let with_overrides = estimate_calendar_heap_size(&build_calendar(10, 20));

        assert!(with_overrides > without_overrides);
    }

    #[test]
    fn estimate_for_empty_calendar_is_small() {
        let estimate = estimate_calendar_heap_size(&Calendar::new(String::from("EMPTY")));

        assert!(estimate < 4096, "estimate {estimate}");
    }
}
