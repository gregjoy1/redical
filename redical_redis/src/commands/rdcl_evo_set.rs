use std::sync::Arc;

use std::str::FromStr;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::core::{
    Calendar, CalendarIndexUpdater, Event, EventOccurrenceOverride, InvertedEventIndex,
};
use crate::datatype::CALENDAR_DATA_TYPE;

use super::StoreOutcome;

use crate::utils::{run_with_timeout, TimeoutError};
use crate::CONFIGURATION_ICAL_PARSER_TIMEOUT_MS;

use redical_ical::values::date_time::DateTime;
use redical_ical::ICalendarComponent;

fn serialize_event_occurrence_override(
    event_occurrence_override: &EventOccurrenceOverride,
) -> RedisValue {
    RedisValue::Array(
        event_occurrence_override
            .to_rendered_content_lines()
            .into_iter()
            .map(RedisValue::SimpleString)
            .collect(),
    )
}

pub fn redical_event_override_set(ctx: &Context, args: Vec<RedisString>) -> RedisResult {
    if args.len() < 4 {
        ctx.log_debug(format!("rdcl.evo_set: WrongArity: {}", args.len()).as_str());

        return Err(RedisError::WrongArity);
    }

    let mut args = args.into_iter().skip(1);

    let calendar_uid = args.next_arg()?;
    let event_uid = args.next_arg()?.to_string();
    let override_date_string = args.next_arg()?.try_as_str()?;

    let override_timestamp = DateTime::from_str(override_date_string)
        .map(|datetime| datetime.get_utc_timestamp(None))
        .map_err(RedisError::String)?;

    let other: String = args
        .map(|arg| arg.try_as_str().unwrap_or(""))
        .collect::<Vec<&str>>()
        .join(" ")
        .as_str()
        .to_owned();

    ctx.log_debug(
        format!("rdcl.evo_set: calendar_uid: {calendar_uid} event_uid: {event_uid} occurrence date string: {override_date_string} ical: {other}").as_str()
    );

    let calendar_key = ctx.open_key_writable(&calendar_uid);

    let Some(calendar) = calendar_key.get_value::<Arc<Calendar>>(&CALENDAR_DATA_TYPE)? else {
        return Err(RedisError::String(format!(
            "No Calendar found on key: {calendar_uid}"
        )));
    };

    let Some(event) = calendar.get_event(&event_uid).cloned() else {
        return Err(RedisError::String(format!(
            "No event with UID: '{event_uid}' found",
        )));
    };

    // Spawn the process of parsing the query into it's own timeout enforced thread to guard
    // against malicious payloads intended to cause hangs.
    let event_occurrence_override = match run_with_timeout(
        move || {
            EventOccurrenceOverride::parse_ical(override_date_string, other.as_str())
                .map_err(RedisError::String)
        },
        std::time::Duration::from_millis(*CONFIGURATION_ICAL_PARSER_TIMEOUT_MS.lock(ctx) as u64),
    ) {
        Ok(parser_result) => parser_result?,

        Err(TimeoutError) => {
            ctx.log_warning(
                    format!(
                        "rdcl.evo_set: event occurrence override iCal parser exceeded timeout -- calendar_uid: {calendar_uid} event_uid: {event_uid} occurrence date string: {override_date_string}",
                    ).as_str()
                );

            return Err(RedisError::String(String::from(
                "rdcl.evo_set: event occurrence override iCal parser exceeded timeout",
            )));
        }
    };

    let new_last_modified = event_occurrence_override.last_modified.to_string();

    if let StoreOutcome::Superseded(existing_last_modified) = store_override(
        calendar,
        &event_uid,
        event,
        override_timestamp,
        &event_occurrence_override,
    )? {
        ctx.log_debug(
            format!(
                "rdcl.evo_set: key: {calendar_uid} event uid: {event_uid} - DTSTART: {override_date_string} - skipped due to existing superseding LAST-MODIFIED - existing: {existing_last_modified} new: {new_last_modified}",
            ).as_str()
        );

        return Ok(RedisValue::Bool(false));
    }

    ctx.log_debug(
        format!(
            "rdcl.evo_set: key: {calendar_uid} event uid: {event_uid} - count: {} - DTSTART: {override_date_string} - count: {}",
            calendar.events.len(),
            calendar.get_event(&event_uid).map_or(0, |event| event.overrides.len()),
        ).as_str()
    );

    // Use this command when replicating across other Redis instances.
    ctx.replicate_verbatim();

    notify_keyspace_event(
        ctx,
        &calendar_uid,
        &event_uid,
        override_date_string,
        &new_last_modified,
    )?;

    Ok(serialize_event_occurrence_override(
        &event_occurrence_override,
    ))
}

/// Stores the Override on `event` and stores `event` in the Calendar.
///
/// Returns `StoreOutcome::Superseded` with the stored Override's LAST-MODIFIED, and leaves the
/// Calendar unchanged, when it is later than the new Override's. A query may share the Calendar, so this copies it only once the
/// write is certain to go ahead.
fn store_override(
    calendar: &mut Arc<Calendar>,
    event_uid: &String,
    mut event: Event,
    override_timestamp: i64,
    event_occurrence_override: &EventOccurrenceOverride,
) -> Result<StoreOutcome, RedisError> {
    if let Some(existing_event_occurrence_override) = event.overrides.get(&override_timestamp) {
        if event_occurrence_override.last_modified
            < existing_event_occurrence_override.last_modified
        {
            return Ok(StoreOutcome::Superseded(
                existing_event_occurrence_override.last_modified.to_string(),
            ));
        }
    }

    event
        .override_occurrence(event_occurrence_override, calendar.indexes_active)
        .map_err(RedisError::String)?;

    let calendar = Arc::make_mut(calendar);

    // HashMap.insert returns the old value (if present) which we can use in diffing old -> new.
    let existing_event = calendar.insert_event(event.clone());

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
                .clone()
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
            .map_err(|error| RedisError::String(error.to_string()))?;

        calendar_index_updater
            .update_indexed_location_type(&updated_event_location_type_diff)
            .map_err(|error| RedisError::String(error.to_string()))?;

        calendar_index_updater
            .update_indexed_related_to(&updated_event_related_to_diff)
            .map_err(|error| RedisError::String(error.to_string()))?;

        calendar_index_updater
            .update_indexed_geo(&updated_event_geo_diff)
            .map_err(|error| RedisError::String(error.to_string()))?;

        calendar_index_updater
            .update_indexed_class(&updated_event_class_diff)
            .map_err(|error| RedisError::String(error.to_string()))?;
    }

    Ok(StoreOutcome::Stored)
}

fn notify_keyspace_event(
    ctx: &Context,
    calendar_uid: &RedisString,
    event_uid: &String,
    override_date_string: &str,
    last_modified_ical_property: &String,
) -> Result<(), RedisError> {
    let event_message =
        format!("rdcl.evo_set:{event_uid}:{override_date_string} {last_modified_ical_property}");

    if ctx.notify_keyspace_event(NotifyEvent::MODULE, event_message.as_str(), calendar_uid)
        == Status::Err
    {
        return Err(
            RedisError::String(
                format!("Notify keyspace event \"rdcl.evo_set\" for calendar: \"{}\" event: \"{}\" date string: \"{}\"", calendar_uid, event_uid, override_date_string)
            )
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::datatype::test_helpers::{
        assert_indexes_match_a_full_rebuild, build_indexed_test_calendar, build_test_calendar,
        index_contents,
    };

    fn set_override(calendar: &mut Arc<Calendar>, date_string: &str, ical: &str) -> StoreOutcome {
        let event_uid = String::from("EVENT_UID");
        let event = calendar.get_event(&event_uid).unwrap().clone();

        let event_occurrence_override = EventOccurrenceOverride::parse_ical(
            date_string,
            format!("{ical} LAST-MODIFIED:19700101T030000Z").as_str(),
        )
        .unwrap();

        let override_timestamp = DateTime::from_str(date_string)
            .unwrap()
            .get_utc_timestamp(None);

        store_override(
            calendar,
            &event_uid,
            event,
            override_timestamp,
            &event_occurrence_override,
        )
        .unwrap()
    }

    #[test]
    fn adding_an_override_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let outcome = set_override(
            &mut calendar,
            "19700115T000500Z",
            "CLASS:CONFIDENTIAL CATEGORIES:CATEGORY_TWO,CATEGORY_FOUR \
             RELATED-TO;RELTYPE=SIBLING:SIBLING_UID LOCATION-TYPE:HYBRID GEO:40.7;-74.0",
        );

        assert_eq!(outcome, StoreOutcome::Stored);
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(index_contents(&calendar).contains(&String::from(
            "categories CATEGORY_FOUR EVENT_UID Exclude[1209900]"
        )));
    }

    #[test]
    fn replacing_an_override_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let outcome = set_override(
            &mut calendar,
            "19700108T000500Z",
            "CLASS:PUBLIC CATEGORIES:CATEGORY_ONE RELATED-TO;RELTYPE=PARENT:PARENT_UID",
        );

        assert_eq!(outcome, StoreOutcome::Stored);
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(!index_contents(&calendar)
            .iter()
            .any(|entry| entry.contains("CATEGORY_THREE")));
    }

    #[test]
    fn setting_an_override_leaves_a_query_view_and_its_indexes_unchanged() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let held_by_query = Arc::clone(&calendar);
        let held_index_contents = index_contents(&held_by_query);

        set_override(
            &mut calendar,
            "19700108T000500Z",
            "CATEGORIES:CATEGORY_ONE LOCATION-TYPE:ONLINE",
        );

        assert_eq!(held_by_query.events, build_indexed_test_calendar().events);
        assert_eq!(index_contents(&held_by_query), held_index_contents);
        assert_ne!(index_contents(&calendar), held_index_contents);
        assert!(Arc::ptr_eq(
            &calendar.events["OTHER_EVENT_UID"],
            &held_by_query.events["OTHER_EVENT_UID"],
        ));
    }

    fn store_override_last_modified_at(
        calendar: &mut Arc<Calendar>,
        last_modified: &str,
    ) -> StoreOutcome {
        let event_uid = String::from("EVENT_UID");
        let event = calendar.get_event(&event_uid).unwrap().clone();

        let event_occurrence_override = EventOccurrenceOverride::parse_ical(
            "19700101T000500Z",
            format!("CLASS:PUBLIC LAST-MODIFIED:{last_modified}").as_str(),
        )
        .unwrap();

        let override_timestamp = DateTime::from_str("19700101T000500Z")
            .unwrap()
            .get_utc_timestamp(None);

        store_override(
            calendar,
            &event_uid,
            event,
            override_timestamp,
            &event_occurrence_override,
        )
        .unwrap()
    }

    #[test]
    fn superseded_override_leaves_a_shared_calendar_uncopied() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let outcome = store_override_last_modified_at(&mut calendar, "19700101T010000Z");

        assert_eq!(
            outcome,
            StoreOutcome::Superseded(String::from("LAST-MODIFIED:19700101T020500Z"))
        );
        assert!(Arc::ptr_eq(&calendar, &held_by_query));
    }

    #[test]
    fn newer_override_copies_a_shared_calendar() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let outcome = store_override_last_modified_at(&mut calendar, "19700101T030000Z");

        assert_eq!(outcome, StoreOutcome::Stored);
        assert!(!Arc::ptr_eq(&calendar, &held_by_query));
        assert_eq!(*held_by_query, build_test_calendar());
    }
}
