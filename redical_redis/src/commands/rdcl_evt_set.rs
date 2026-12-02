use std::sync::Arc;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::core::{Calendar, CalendarIndexUpdater, Event, InvertedEventIndex};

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

/// Stores `event` in the Calendar and keeps the Overrides of the Event it replaces.
///
/// Returns `StoreOutcome::Superseded` with the stored Event's LAST-MODIFIED, and leaves the
/// Calendar unchanged, when it is later than the new Event's. A query may share the Calendar, so this copies it only once the write is
/// certain to go ahead.
fn store_event(
    calendar: &mut Arc<Calendar>,
    event_uid: &String,
    mut event: Event,
) -> Result<StoreOutcome, RedisError> {
    let existing_event = calendar.events.get(event_uid).cloned();

    if let Some(existing_event) = existing_event.as_ref() {
        if event.last_modified < existing_event.last_modified {
            return Ok(StoreOutcome::Superseded(
                existing_event.last_modified.to_string(),
            ));
        }

        event.overrides = existing_event.overrides.clone();
    }

    if calendar.indexes_active {
        event
            .validate_and_rebuild_indexes()
            .map_err(RedisError::String)?;
    }

    let calendar = Arc::make_mut(calendar);

    if calendar.indexes_active {
        let updated_event_categories_diff = InvertedEventIndex::diff_indexed_terms(
            existing_event
                .as_ref()
                .and_then(|existing_event| existing_event.indexed_categories.clone())
                .as_ref(),
            event.indexed_categories.as_ref(),
        );

        let updated_event_location_type_diff = InvertedEventIndex::diff_indexed_terms(
            existing_event
                .as_ref()
                .and_then(|existing_event| existing_event.indexed_location_type.clone())
                .as_ref(),
            event.indexed_location_type.as_ref(),
        );

        let updated_event_related_to_diff = InvertedEventIndex::diff_indexed_terms(
            existing_event
                .as_ref()
                .and_then(|existing_event| existing_event.indexed_related_to.clone())
                .as_ref(),
            event.indexed_related_to.as_ref(),
        );

        let updated_event_geo_diff = InvertedEventIndex::diff_indexed_terms(
            existing_event
                .as_ref()
                .and_then(|existing_event| existing_event.indexed_geo.clone())
                .as_ref(),
            event.indexed_geo.as_ref(),
        );

        let updated_event_class_diff = InvertedEventIndex::diff_indexed_terms(
            existing_event
                .as_ref()
                .and_then(|existing_event| existing_event.indexed_class.clone())
                .as_ref(),
            event.indexed_class.as_ref(),
        );

        let mut calendar_index_updater = CalendarIndexUpdater::new(event_uid, calendar);

        calendar_index_updater
            .update_indexed_categories(&updated_event_categories_diff)
            .map_err(RedisError::String)?;

        calendar_index_updater
            .update_indexed_location_type(&updated_event_location_type_diff)
            .map_err(RedisError::String)?;

        calendar_index_updater
            .update_indexed_related_to(&updated_event_related_to_diff)
            .map_err(RedisError::String)?;

        calendar_index_updater
            .update_indexed_geo(&updated_event_geo_diff)
            .map_err(RedisError::String)?;

        calendar_index_updater
            .update_indexed_class(&updated_event_class_diff)
            .map_err(RedisError::String)?;
    }

    calendar.insert_event(event);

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

    use crate::core::IndexedConclusion;
    use crate::datatype::test_helpers::build_test_calendar;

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
}
