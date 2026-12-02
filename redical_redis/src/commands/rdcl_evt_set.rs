use std::sync::Arc;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::core::{Calendar, Event};

use crate::datatype::CALENDAR_DATA_TYPE;

use super::StoreOutcome;

use crate::utils::{run_with_timeout, TimeoutError};
use crate::CONFIGURATION_ICAL_PARSER_TIMEOUT_MS;

use redical_ical::ICalendarComponent;

pub fn redical_event_set(ctx: &Context, args: Vec<RedisString>) -> RedisResult {
    if args.len() < 3 {
        ctx.log_debug(format!("rdcl.evt_set: WrongArity: {}", args.len()).as_str());

        return Err(RedisError::WrongArity);
    }

    let mut args = args.into_iter().skip(1);

    let calendar_uid = args.next_arg()?;
    let event_uid = args.next_arg()?.to_string();

    let calendar_key = ctx.open_key_writable(&calendar_uid);

    let other = args
        .map(|arg| arg.try_as_str().unwrap_or(""))
        .collect::<Vec<&str>>()
        .join(" ")
        .as_str()
        .to_owned();

    ctx.log_debug(
        format!("rdcl.evt_set: key: {calendar_uid} event uid: {event_uid}, other: {other}")
            .as_str(),
    );

    let Some(calendar) = calendar_key.get_value::<Arc<Calendar>>(&CALENDAR_DATA_TYPE)? else {
        return Err(RedisError::String(format!(
            "No Calendar found on key: {calendar_uid}"
        )));
    };

    // Clone the event_uid for it to moved into the timeout enforced Event iCalendar parser thread
    // below.
    let parsed_event_uid = event_uid.clone();

    // Spawn the process of parsing the query into it's own timeout enforced thread to guard
    // against malicious payloads intended to cause hangs.
    let mut event = match run_with_timeout(
        move || {
            Event::parse_ical(parsed_event_uid.as_str(), other.as_str()).map_err(RedisError::String)
        },
        std::time::Duration::from_millis(*CONFIGURATION_ICAL_PARSER_TIMEOUT_MS.lock(ctx) as u64),
    ) {
        Ok(parser_result) => parser_result?,

        Err(TimeoutError) => {
            ctx.log_warning(
                    format!(
                        "rdcl.evt_set: event iCal parser exceeded timeout -- calendar uid: {calendar_uid} event uid: {event_uid}",
                    ).as_str()
                );

            return Err(RedisError::String(String::from(
                "rdcl.evt_set: event iCal parser exceeded timeout",
            )));
        }
    };

    event.validate().map_err(RedisError::String)?;

    let serialized_event_ical = event.to_rendered_content_lines();
    let last_modified_ical_property = event.last_modified.to_string();

    if let StoreOutcome::Superseded(existing_last_modified) =
        store_event(calendar, &event_uid, event)?
    {
        ctx.log_debug(
            format!(
                "rdcl.evt_set: key: {calendar_uid} event uid: {event_uid} - skipped due to existing superseding LAST-MODIFIED - existing: {existing_last_modified} new: {last_modified_ical_property}",
            ).as_str()
        );

        return Ok(RedisValue::Bool(false));
    }

    ctx.log_debug(
        format!(
            "rdcl.evt_set: key: {calendar_uid} event uid: {event_uid} - count: {}",
            calendar.events.len(),
        )
        .as_str(),
    );

    // Use this command when replicating across other Redis instances.
    ctx.replicate_verbatim();

    notify_keyspace_event(ctx, &calendar_uid, &event_uid, &last_modified_ical_property)?;

    Ok(RedisValue::Array(
        serialized_event_ical
            .into_iter()
            .map(RedisValue::SimpleString)
            .collect(),
    ))
}

/// Stores `event` in the Calendar and moves the Overrides of the Event it replaces onto it. The
/// caller validates `event`.
///
/// Returns `StoreOutcome::Superseded` with the stored Event's LAST-MODIFIED, and leaves the
/// Calendar unchanged, when it is later than the new Event's. A query may share the Calendar, so
/// this copies it only once the write is certain to go ahead.
fn store_event(
    calendar: &mut Arc<Calendar>,
    event_uid: &String,
    event: Event,
) -> Result<StoreOutcome, RedisError> {
    if let Some(existing_event) = calendar.events.get(event_uid) {
        if event.last_modified < existing_event.last_modified {
            return Ok(StoreOutcome::Superseded(
                existing_event.last_modified.to_string(),
            ));
        }
    }

    Arc::make_mut(calendar)
        .replace_event(event)
        .map_err(RedisError::String)?;

    Ok(StoreOutcome::Stored)
}

fn notify_keyspace_event(
    ctx: &Context,
    calendar_uid: &RedisString,
    event_uid: &String,
    last_modified_ical_property: &String,
) -> Result<(), RedisError> {
    let event_message = format!("rdcl.evt_set:{event_uid} {last_modified_ical_property}");

    if ctx.notify_keyspace_event(NotifyEvent::MODULE, event_message.as_str(), calendar_uid)
        == Status::Err
    {
        return Err(RedisError::String(format!(
            "Notify keyspace event \"rdcl.evt_set\" for calendar: \"{}\" event: \"{}\"",
            calendar_uid, event_uid
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::core::{EventOccurrenceOverride, IndexedConclusion};
    use crate::datatype::test_helpers::{
        add_test_override, assert_indexes_match_a_full_rebuild, build_indexed_test_calendar,
        build_test_calendar, index_contents,
    };

    fn event_last_modified_at(last_modified: &str) -> Event {
        Event::parse_ical(
            "EVENT_UID",
            format!("DTSTART:19700101T000500Z LAST-MODIFIED:{last_modified}").as_str(),
        )
        .unwrap()
    }

    #[test]
    fn superseded_event_leaves_a_shared_calendar_uncopied() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let outcome = store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            event_last_modified_at("19700101T000000Z"),
        )
        .unwrap();

        assert_eq!(
            outcome,
            StoreOutcome::Superseded(String::from("LAST-MODIFIED:19700101T010500Z"))
        );
        assert!(Arc::ptr_eq(&calendar, &held_by_query));
    }

    #[test]
    fn newer_event_copies_a_shared_calendar() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let outcome = store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            event_last_modified_at("19700101T020000Z"),
        )
        .unwrap();

        assert_eq!(outcome, StoreOutcome::Stored);
        assert!(!Arc::ptr_eq(&calendar, &held_by_query));
        assert_eq!(*held_by_query, build_test_calendar());
    }

    fn calendar_with_two_events() -> Calendar {
        let mut calendar = build_test_calendar();

        calendar.insert_event(
            Event::parse_ical(
                "OTHER_EVENT_UID",
                "DTSTART:19700101T000500Z CATEGORIES:CATEGORY_ONE LAST-MODIFIED:19700101T010500Z",
            )
            .unwrap(),
        );

        calendar.validate_and_rebuild_indexes().unwrap();

        calendar
    }

    fn category_one_conclusion(calendar: &Calendar) -> Option<IndexedConclusion> {
        calendar
            .indexed_categories
            .get_term(&String::from("CATEGORY_ONE"))
            .and_then(|term| term.events.get("EVENT_UID"))
            .cloned()
    }

    #[test]
    fn newer_event_leaves_the_query_view_and_its_indexes_unchanged() {
        let mut calendar = Arc::new(calendar_with_two_events());

        let held_by_query = Arc::clone(&calendar);

        let event = Event::parse_ical(
            "EVENT_UID",
            "DTSTART:19700101T000500Z RELATED-TO;RELTYPE=PARENT:PARENT_UID \
             LAST-MODIFIED:19700101T020000Z",
        )
        .unwrap();

        store_event(&mut calendar, &String::from("EVENT_UID"), event).unwrap();

        assert_eq!(*held_by_query, calendar_with_two_events());

        assert_ne!(
            category_one_conclusion(&calendar),
            category_one_conclusion(&held_by_query),
        );

        assert!(held_by_query.indexed_related_to.terms.is_empty());
        assert_eq!(calendar.indexed_related_to.terms.size(), 1);
    }

    #[test]
    fn newer_event_shares_the_unchanged_events_with_the_query_view() {
        let mut calendar = Arc::new(calendar_with_two_events());

        let held_by_query = Arc::clone(&calendar);

        store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            event_last_modified_at("19700101T020000Z"),
        )
        .unwrap();

        assert!(Arc::ptr_eq(
            &calendar.events["OTHER_EVENT_UID"],
            &held_by_query.events["OTHER_EVENT_UID"],
        ));
        assert!(!Arc::ptr_eq(
            &calendar.events["EVENT_UID"],
            &held_by_query.events["EVENT_UID"],
        ));
    }

    const INDEXED_PROPERTIES: &str = "CLASS:PUBLIC \
         CATEGORIES:CATEGORY_ONE,CATEGORY_TWO \
         RELATED-TO;RELTYPE=PARENT:PARENT_UID \
         LOCATION-TYPE:ONLINE \
         GEO:51.5;-0.1";

    fn calendar_with_overrides() -> Calendar {
        let mut calendar = build_indexed_test_calendar();

        add_test_override(
            &mut calendar,
            "EVENT_UID",
            "19700115T000500Z",
            "CATEGORIES:CATEGORY_ONE RELATED-TO;RELTYPE=X-BOOKED:BOOKED_UID GEO:;",
        );

        add_test_override(
            &mut calendar,
            "EVENT_UID",
            "19700122T000500Z",
            "CLASS:PRIVATE LOCATION-TYPE:ONLINE,IN-PERSON",
        );

        calendar
    }

    // The command validates the Event before it stores it.
    fn validated_event(uid: &str, ical: &str) -> Event {
        let mut event = Event::parse_ical(uid, ical).unwrap();

        event.validate().unwrap();

        event
    }

    fn updated_event(indexed_properties: &str) -> Event {
        validated_event(
            "EVENT_UID",
            format!(
                "RRULE:FREQ=WEEKLY;COUNT=10;INTERVAL=1 DTSTART:19700101T000500Z \
                 SUMMARY:Updated {indexed_properties} LAST-MODIFIED:19700101T030000Z"
            )
            .as_str(),
        )
    }

    fn first_override_address(calendar: &Calendar) -> *const EventOccurrenceOverride {
        calendar.events["EVENT_UID"]
            .overrides
            .values()
            .next()
            .unwrap()
    }

    #[test]
    fn unchanged_indexed_properties_keep_the_calendar_index_terms() {
        let mut calendar = Arc::new(calendar_with_overrides());

        let held_by_query = Arc::clone(&calendar);

        store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            updated_event(INDEXED_PROPERTIES),
        )
        .unwrap();

        assert_eq!(calendar.events["EVENT_UID"].overrides.len(), 3);
        assert_indexes_match_a_full_rebuild(&calendar);

        assert!(calendar
            .indexed_categories
            .terms
            .ptr_eq(&held_by_query.indexed_categories.terms));
        assert!(calendar
            .indexed_location_type
            .terms
            .ptr_eq(&held_by_query.indexed_location_type.terms));
        assert!(calendar
            .indexed_related_to
            .terms
            .ptr_eq(&held_by_query.indexed_related_to.terms));
        assert!(calendar
            .indexed_class
            .terms
            .ptr_eq(&held_by_query.indexed_class.terms));
        assert_eq!(calendar.indexed_geo, held_by_query.indexed_geo);
    }

    // Points into each Event index's storage, which moves with the index but not into a rebuild.
    fn event_index_addresses(calendar: &Calendar) -> [*const IndexedConclusion; 5] {
        let event = &calendar.events["EVENT_UID"];

        [
            event
                .indexed_categories
                .as_ref()
                .unwrap()
                .terms
                .values()
                .next()
                .unwrap(),
            event
                .indexed_location_type
                .as_ref()
                .unwrap()
                .terms
                .values()
                .next()
                .unwrap(),
            event
                .indexed_related_to
                .as_ref()
                .unwrap()
                .terms
                .values()
                .next()
                .unwrap(),
            event
                .indexed_geo
                .as_ref()
                .unwrap()
                .terms
                .values()
                .next()
                .unwrap(),
            event
                .indexed_class
                .as_ref()
                .unwrap()
                .terms
                .values()
                .next()
                .unwrap(),
        ]
    }

    #[test]
    fn unchanged_indexed_properties_keep_the_event_indexes() {
        let mut calendar = Arc::new(calendar_with_overrides());

        let addresses_before = event_index_addresses(&calendar);

        store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            updated_event(INDEXED_PROPERTIES),
        )
        .unwrap();

        assert_eq!(event_index_addresses(&calendar), addresses_before);
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn changed_indexed_properties_leave_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(calendar_with_overrides());

        store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            updated_event(
                "CLASS:PRIVATE CATEGORIES:CATEGORY_TWO,CATEGORY_FOUR \
                 RELATED-TO;RELTYPE=X-BOOKED:BOOKED_UID LOCATION-TYPE:IN-PERSON GEO:48.8;2.3",
            ),
        )
        .unwrap();

        assert_eq!(calendar.events["EVENT_UID"].overrides.len(), 3);
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn removed_indexed_properties_leave_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(calendar_with_overrides());

        store_event(&mut calendar, &String::from("EVENT_UID"), updated_event("")).unwrap();

        assert_eq!(calendar.events["EVENT_UID"].overrides.len(), 3);
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn new_event_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(calendar_with_overrides());

        let event = validated_event(
            "NEW_EVENT_UID",
            "DTSTART:19700101T000500Z CATEGORIES:CATEGORY_ONE,CATEGORY_FIVE GEO:51.5;-0.1 \
             LAST-MODIFIED:19700101T010500Z",
        );

        store_event(&mut calendar, &String::from("NEW_EVENT_UID"), event).unwrap();

        assert_eq!(calendar.events.len(), 3);
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn newer_event_moves_the_overrides_of_an_unshared_event() {
        let mut calendar = Arc::new(calendar_with_overrides());

        let overrides_before = first_override_address(&calendar);

        store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            updated_event("CATEGORIES:CATEGORY_FOUR"),
        )
        .unwrap();

        assert_eq!(first_override_address(&calendar), overrides_before);
    }

    #[test]
    fn newer_event_copies_the_overrides_of_an_event_a_query_shares() {
        let mut calendar = Arc::new(calendar_with_overrides());

        let held_by_query = Arc::clone(&calendar);

        store_event(
            &mut calendar,
            &String::from("EVENT_UID"),
            updated_event("CATEGORIES:CATEGORY_FOUR"),
        )
        .unwrap();

        assert_eq!(held_by_query.events, calendar_with_overrides().events);
        assert_eq!(
            index_contents(&held_by_query),
            index_contents(&calendar_with_overrides())
        );
        assert_ne!(
            first_override_address(&calendar),
            first_override_address(&held_by_query)
        );
        assert_eq!(
            calendar.events["EVENT_UID"].overrides,
            held_by_query.events["EVENT_UID"].overrides
        );
        assert_indexes_match_a_full_rebuild(&calendar);
    }
}
