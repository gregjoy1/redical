//! Estimate how many heap bytes a Calendar holds, for `MEMORY USAGE`.
//!
//! The estimate has two parts:
//!
//! 1. Shape: one pass over the Events and the Calendar index terms. It reads only the counts and
//!    table capacities each one holds inline, so it stays cheap on large Calendars.
//! 2. Content: the string and list bytes of Event properties, Overrides, and index entries. The
//!    estimate measures these on a sample and scales them up by the counts from the shape pass.
//!
//! Redis passes the sample size from `MEMORY USAGE key SAMPLES n`, and 5 without the option. For
//! `SAMPLES 0` it passes a huge number, so the estimate measures every Event, Override, and index
//! entry.
//!
//! The result aims to be within 2x of the real heap size.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::mem::{size_of, size_of_val};
use std::sync::Arc;

use serde::Serialize;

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

// Each Redis sample measures this many Events, so the default of 5 measures 100 Events.
const EVENTS_PER_SAMPLE: usize = 20;

// Each Redis sample measures up to this many Overrides and index terms in each measured Event.
const MAX_NESTED_ITEMS_PER_EVENT_PER_SAMPLE: usize = 4;

// An `Arc` allocation holds a strong and a weak count ahead of its value.
const ARC_COUNTS_SIZE: usize = 2 * size_of::<usize>();

// The persistent map of Calendar index terms puts each entry and its leaf node in their own
// allocations, plus a pointer in a branch node. Measured at 73 to 86 bytes per entry beyond the
// entry itself, for 10 to 300k entries.
const PERSISTENT_MAP_ENTRY_OVERHEAD: usize = 80;

/// Estimate the heap bytes of a stored key: the `Box` that holds the `Arc`, the `Arc` counts, and
/// the Calendar. A query that holds a second `Arc` shares the same Calendar, so it adds nothing.
pub(crate) fn estimate_stored_calendar_heap_size(
    calendar: &Arc<Calendar>,
    sample_size: usize,
) -> usize {
    size_of::<Arc<Calendar>>()
        + ARC_COUNTS_SIZE
        + estimate_calendar_heap_size(calendar, sample_size)
}

pub(crate) fn estimate_calendar_heap_size(calendar: &Calendar, sample_size: usize) -> usize {
    let sampling = Sampling::new(calendar.events.len(), sample_size);

    let event_entry_size = btree_entry_size(size_of_btree_map_entry(&calendar.events));

    let mut events = EventsEstimate::default();

    for (position, (uid, event)) in calendar.events.iter().enumerate() {
        events.add_shape(uid, event, event_entry_size);

        if position % sampling.event_stride == 0 {
            events.measure_content(uid, event, sampling.items_per_event);
        }
    }

    let calendar_entry_size = &events.calendar_index_entry;

    let indexes = calendar_index_size(&calendar.indexed_categories, calendar_entry_size)
        + calendar_index_size(&calendar.indexed_location_type, calendar_entry_size)
        + calendar_index_size(&calendar.indexed_related_to, calendar_entry_size)
        + calendar_index_size(&calendar.indexed_class, calendar_entry_size)
        + geo_index_size(calendar, calendar_entry_size);

    size_of::<Calendar>() + serialized_size(&calendar.uid) + events.total() + indexes
}

/// Which Events to measure, and how many Overrides and index terms to measure in each one.
struct Sampling {
    event_stride: usize,
    items_per_event: usize,
}

impl Sampling {
    fn new(event_count: usize, sample_size: usize) -> Self {
        if sample_size == 0 {
            return Sampling {
                event_stride: 1,
                items_per_event: usize::MAX,
            };
        }

        let events_to_measure = sample_size.saturating_mul(EVENTS_PER_SAMPLE);

        Sampling {
            event_stride: event_count.div_ceil(events_to_measure).max(1),
            items_per_event: sample_size.saturating_mul(MAX_NESTED_ITEMS_PER_EVENT_PER_SAMPLE),
        }
    }
}

/// The mean size of the measured items, scaled up to a full count.
#[derive(Default)]
struct Average {
    bytes: usize,
    items: usize,
}

impl Average {
    fn add(&mut self, bytes: usize) {
        self.bytes += bytes;
        self.items += 1;
    }

    fn scaled_to(&self, count: usize) -> usize {
        if self.items == 0 {
            return 0;
        }

        (self.bytes as u128 * count as u128 / self.items as u128) as usize
    }
}

#[derive(Default)]
struct EventsEstimate {
    shape_bytes: usize,

    event_count: usize,
    override_count: usize,
    event_index_term_count: usize,

    event_content: Average,
    override_content: Average,
    event_index_term: Average,
    calendar_index_entry: Average,
}

impl EventsEstimate {
    fn total(&self) -> usize {
        self.shape_bytes
            + self.event_content.scaled_to(self.event_count)
            + self.override_content.scaled_to(self.override_count)
            + self.event_index_term.scaled_to(self.event_index_term_count)
    }

    fn add_shape(&mut self, uid: &String, event: &Event, event_entry_size: usize) {
        let key = event_entry_size + uid.capacity();

        let overrides =
            btree_entry_size(event.overrides.len() * size_of_btree_map_entry(&event.overrides));

        let exdates = event
            .schedule_properties
            .exdates
            .as_ref()
            .map_or(0, hash_set_size);

        let mut event_indexes = EventIndexesShape::default();

        event_indexes.add(&event.indexed_categories);
        event_indexes.add(&event.indexed_location_type);
        event_indexes.add(&event.indexed_related_to);
        event_indexes.add(&event.indexed_geo);
        event_indexes.add(&event.indexed_class);

        self.shape_bytes += ARC_COUNTS_SIZE
            + size_of::<Event>()
            + key
            + overrides
            + exdates
            + event_indexes.table_bytes
            + properties_size(&event.indexed_properties, &event.passive_properties);

        self.event_count += 1;
        self.override_count += event.overrides.len();
        self.event_index_term_count += event_indexes.terms;
    }

    fn measure_content(&mut self, uid: &String, event: &Event, items_per_event: usize) {
        // Serialize the fields one by one so an Event with many Overrides stays cheap to measure.
        let payload = serialized_size(uid)
            + serialized_size(&event.uid)
            + serialized_size(&event.last_modified)
            + serialized_size(&event.schedule_properties)
            + serialized_size(&event.indexed_properties)
            + serialized_size(&event.passive_properties);

        self.event_content.add(payload + rrule_set_size(event));

        for (timestamp, event_occurrence_override) in event.overrides.iter().take(items_per_event) {
            self.override_content.add(
                serialized_size(timestamp)
                    + serialized_size(event_occurrence_override)
                    + override_size(event_occurrence_override),
            );
        }

        self.measure_event_index(uid, &event.indexed_categories, items_per_event);
        self.measure_event_index(uid, &event.indexed_location_type, items_per_event);
        self.measure_event_index(uid, &event.indexed_related_to, items_per_event);
        self.measure_event_index(uid, &event.indexed_geo, items_per_event);
        self.measure_event_index(uid, &event.indexed_class, items_per_event);
    }

    // Each Event index term has a matching entry, keyed by the Event UID, in the Calendar index.
    fn measure_event_index<K>(
        &mut self,
        uid: &String,
        index: &Option<InvertedEventIndex<K>>,
        items_per_event: usize,
    ) where
        K: Hash + Clone + Eq + IndexKeyHeapSize,
    {
        let Some(index) = index else {
            return;
        };

        for (key, indexed_conclusion) in index.terms.iter().take(items_per_event) {
            let conclusion = indexed_conclusion_size(indexed_conclusion);

            self.event_index_term.add(key.heap_size() + conclusion);
            self.calendar_index_entry.add(uid.capacity() + conclusion);
        }
    }
}

#[derive(Default)]
struct EventIndexesShape {
    table_bytes: usize,
    terms: usize,
}

impl EventIndexesShape {
    fn add<K>(&mut self, index: &Option<InvertedEventIndex<K>>)
    where
        K: Hash + Clone + Eq,
    {
        let Some(index) = index else {
            return;
        };

        self.table_bytes += hash_map_size(&index.terms);
        self.terms += index.terms.len();
    }
}

fn serialized_size<T: Serialize + ?Sized>(value: &T) -> usize {
    let mut writer = bincode::enc::write::SizeWriter::default();

    match bincode::serde::encode_into_writer(value, &mut writer, bincode::config::legacy()) {
        Ok(()) => writer.bytes_written,
        Err(_) => 0,
    }
}

fn btree_entry_size(entry_size: usize) -> usize {
    entry_size * BTREE_ENTRY_OVERHEAD_FACTOR_NUMERATOR / BTREE_ENTRY_OVERHEAD_FACTOR_DENOMINATOR
}

fn size_of_btree_map_entry<K, V>(_: &BTreeMap<K, V>) -> usize {
    size_of::<(K, V)>()
}

fn size_of_btree_set_entry<T>(_: &BTreeSet<T>) -> usize {
    size_of::<T>()
}

fn hash_map_size<K, V>(map: &HashMap<K, V>) -> usize {
    // hashbrown stores each entry plus one control byte per bucket.
    map.capacity() * (size_of::<(K, V)>() + 1)
}

fn index_terms_size<K>(index: &InvertedCalendarIndex<K>) -> usize
where
    K: Hash + Clone + Eq,
{
    index.terms.size()
        * (size_of::<(K, InvertedCalendarIndexTerm)>() + PERSISTENT_MAP_ENTRY_OVERHEAD)
}

fn hash_set_size<T>(set: &HashSet<T>) -> usize {
    set.capacity() * (size_of::<T>() + 1)
}

fn rrule_set_size(event: &Event) -> usize {
    event
        .schedule_properties
        .parsed_rrule_set
        .as_ref()
        .map_or(0, |rrule_set| {
            let rrules = rrule_set.get_rrule().len() + rrule_set.get_exrule().len();
            let dates = rrule_set.get_rdate().len() + rrule_set.get_exdate().len();

            rrule_set.get_rrule().first().map_or(0, |rrule| {
                rrules * (size_of_val(rrule) + RRULE_HEAP_ALLOWANCE)
            }) + dates * size_of_val(rrule_set.get_dt_start())
        })
}

fn override_size(event_occurrence_override: &EventOccurrenceOverride) -> usize {
    properties_size(
        &event_occurrence_override.indexed_properties,
        &event_occurrence_override.passive_properties,
    )
}

fn properties_size(indexed: &IndexedProperties, passive: &PassiveProperties) -> usize {
    let related_to = indexed.related_to.as_ref().map_or(0, hash_set_size);
    let categories = indexed.categories.as_ref().map_or(0, hash_set_size);

    let passive =
        btree_entry_size(passive.properties.len() * size_of_btree_set_entry(&passive.properties));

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

/// Table bytes and entry counts of the Calendar index terms. The entries' own heap bytes come
/// from the Event index terms measured on the sampled Events.
#[derive(Default)]
struct CalendarIndexShape {
    table_bytes: usize,
    entries: usize,
}

impl CalendarIndexShape {
    fn add(&mut self, term_bytes: usize, term: &InvertedCalendarIndexTerm) {
        self.table_bytes += term_bytes + hash_map_size(&term.events);
        self.entries += term.events.len();
    }
}

fn calendar_index_size<K>(index: &InvertedCalendarIndex<K>, calendar_entry_size: &Average) -> usize
where
    K: Hash + Clone + Eq + IndexKeyHeapSize,
{
    let mut shape = CalendarIndexShape::default();

    for (key, term) in &index.terms {
        shape.add(key.heap_size(), term);
    }

    index_terms_size(index) + shape.table_bytes + calendar_entry_size.scaled_to(shape.entries)
}

fn geo_index_size(calendar: &Calendar, calendar_entry_size: &Average) -> usize {
    let mut shape = CalendarIndexShape::default();

    for coord in calendar.indexed_geo.coords.iter() {
        shape.add(size_of_val(coord), &coord.data);
    }

    // R-tree parent nodes add roughly a quarter on top of the leaf entries.
    shape.table_bytes + shape.table_bytes / 4 + calendar_entry_size.scaled_to(shape.entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::alloc_tracking::net_bytes_allocated_during;
    use crate::core::Event;

    // Redis passes this sample size to `mem_usage2` when `MEMORY USAGE` has no SAMPLES option.
    const REDIS_DEFAULT_SAMPLES: usize = 5;

    // Redis passes this sample size for `MEMORY USAGE key SAMPLES 0`.
    const REDIS_ALL_SAMPLES: usize = i64::MAX as usize;

    fn build_calendar(event_count: usize, overrides_per_event: usize) -> Calendar {
        build_calendar_with_override_counts(event_count, |_| overrides_per_event)
    }

    fn build_calendar_with_override_counts(
        event_count: usize,
        overrides_for_event: impl Fn(usize) -> usize,
    ) -> Calendar {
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

            for occurrence in 0..overrides_for_event(event_index) {
                let event_occurrence_override = EventOccurrenceOverride::parse_ical(
                    &format!(
                        "2026{:02}{:02}T{:02}0000Z",
                        1 + occurrence / (28 * 24),
                        1 + (occurrence / 24) % 28,
                        occurrence % 24
                    ),
                    &format!(
                        "RELATED-TO;RELTYPE=X-ACCOUNT:ACCOUNT_{event_index} \
                         RELATED-TO;RELTYPE=X-CALENDAR:CALENDAR_{event_index} \
                         RELATED-TO;RELTYPE=X-ENTRY:ENTRY_{event_index} \
                         RELATED-TO;RELTYPE=X-SCHEDULED-OCCURRENCE:OCCURRENCE_{event_index}_{occurrence} \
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

    // `Calendar::clone` shares the Events, so copy each Event and rebuild the indexes to measure
    // every byte the Calendar holds.
    fn measured_heap_size(calendar: &Calendar) -> usize {
        let mut cloned = None;

        net_bytes_allocated_during(|| {
            let mut copy = calendar.clone();

            for event in copy.events.values_mut() {
                *event = Arc::new(event.as_ref().clone());
            }

            copy.validate_and_rebuild_indexes().unwrap();

            cloned = Some(copy);
        })
    }

    fn assert_within_2x(estimate: usize, reference: usize) {
        assert!(
            estimate * 2 >= reference && estimate <= reference * 2,
            "estimate {estimate} is not within 2x of {reference}"
        );
    }

    fn assert_within_2x_of_measured(calendar: &Calendar) {
        assert_within_2x(
            estimate_calendar_heap_size(calendar, REDIS_ALL_SAMPLES),
            measured_heap_size(calendar),
        );
    }

    fn assert_sampled_estimate_within_2x_of_measured_and_exact(calendar: &Calendar) {
        let sampled = estimate_calendar_heap_size(calendar, REDIS_DEFAULT_SAMPLES);

        assert_within_2x(sampled, measured_heap_size(calendar));
        assert_within_2x(
            sampled,
            estimate_calendar_heap_size(calendar, REDIS_ALL_SAMPLES),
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
    fn sampled_estimate_is_within_2x_for_many_events_with_overrides() {
        assert_sampled_estimate_within_2x_of_measured_and_exact(&build_calendar(500, 4));
    }

    #[test]
    fn sampled_estimate_is_within_2x_when_few_events_hold_most_overrides() {
        let calendar = build_calendar_with_override_counts(500, |event_index| {
            if event_index % 200 == 7 {
                2_000
            } else {
                0
            }
        });

        assert_sampled_estimate_within_2x_of_measured_and_exact(&calendar);
    }

    #[test]
    fn sample_size_zero_gives_the_exact_estimate() {
        let calendar = build_calendar(500, 4);

        assert_eq!(
            estimate_calendar_heap_size(&calendar, 0),
            estimate_calendar_heap_size(&calendar, REDIS_ALL_SAMPLES)
        );
    }

    #[test]
    fn estimate_grows_with_overrides() {
        let without_overrides =
            estimate_calendar_heap_size(&build_calendar(10, 0), REDIS_DEFAULT_SAMPLES);
        let with_overrides =
            estimate_calendar_heap_size(&build_calendar(10, 20), REDIS_DEFAULT_SAMPLES);

        assert!(with_overrides > without_overrides);
    }

    #[test]
    fn stored_estimate_adds_the_box_and_arc_allocations() {
        let calendar = Calendar::new(String::from("STORED"));

        let mut stored = None;
        let mut cloned = None;

        let stored_bytes = net_bytes_allocated_during(|| {
            stored = Some(Box::new(Arc::new(calendar.clone())));
        });
        let cloned_bytes = net_bytes_allocated_during(|| {
            cloned = Some(calendar.clone());
        });

        let box_and_arc_bytes = stored_bytes - cloned_bytes - size_of::<Calendar>();

        assert_eq!(
            estimate_stored_calendar_heap_size(&Arc::new(calendar.clone()), REDIS_DEFAULT_SAMPLES)
                - estimate_calendar_heap_size(&calendar, REDIS_DEFAULT_SAMPLES),
            box_and_arc_bytes
        );
    }

    #[test]
    fn estimate_for_empty_calendar_is_small() {
        let estimate = estimate_calendar_heap_size(
            &Calendar::new(String::from("EMPTY")),
            REDIS_DEFAULT_SAMPLES,
        );

        assert!(estimate < 4096, "estimate {estimate}");
    }
}
