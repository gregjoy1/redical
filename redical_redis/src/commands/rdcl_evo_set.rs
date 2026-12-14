use std::sync::Arc;

use std::str::FromStr;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::core::{Calendar, EventOccurrenceOverride};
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

    calendar
        .try_get_event(&event_uid)
        .map_err(RedisError::String)?;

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

/// Stores the Override on the Event.
///
/// Returns `StoreOutcome::Superseded` with the stored Override's LAST-MODIFIED, and leaves the
/// Calendar unchanged, when it is later than the new Override's. A query may share the Calendar,
/// so this copies it only once the write is certain to go ahead.
pub(super) fn store_override(
    calendar: &mut Arc<Calendar>,
    event_uid: &str,
    override_timestamp: i64,
    event_occurrence_override: &EventOccurrenceOverride,
) -> Result<StoreOutcome, RedisError> {
    let event = calendar
        .try_get_event(event_uid)
        .map_err(RedisError::String)?;

    if let Some(existing_event_occurrence_override) = event.overrides.get(&override_timestamp) {
        if event_occurrence_override.last_modified
            < existing_event_occurrence_override.last_modified
        {
            return Ok(StoreOutcome::Superseded(
                existing_event_occurrence_override.last_modified.to_string(),
            ));
        }
    }

    let update_indexes = calendar.indexes_active;

    Arc::make_mut(calendar)
        .change_event_overrides(event_uid, &[override_timestamp], |event| {
            event.override_occurrence(event_occurrence_override, update_indexes)
        })
        .map_err(RedisError::String)?;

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
        assert_indexes_match_a_full_rebuild, assert_indexes_match_a_full_rebuild_of,
        build_indexed_test_calendar, build_indexed_test_calendar_with_overrides,
        build_test_calendar, index_contents,
    };

    fn set_override(calendar: &mut Arc<Calendar>, date_string: &str, ical: &str) -> StoreOutcome {
        set_event_override(calendar, "EVENT_UID", date_string, ical)
    }

    fn set_event_override(
        calendar: &mut Arc<Calendar>,
        event_uid: &str,
        date_string: &str,
        ical: &str,
    ) -> StoreOutcome {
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
            event_uid,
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
    fn adding_an_override_with_a_blank_geo_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let outcome = set_override(&mut calendar, "19700115T000500Z", "GEO:;");

        assert_eq!(outcome, StoreOutcome::Stored);
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn replacing_an_override_with_a_blank_geo_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let outcome = set_override(&mut calendar, "19700108T000500Z", "GEO:;");

        assert_eq!(outcome, StoreOutcome::Stored);
        assert_indexes_match_a_full_rebuild(&calendar);

        let geo_entries: Vec<String> = index_contents(&calendar)
            .into_iter()
            .filter(|entry| entry.starts_with("geo") && entry.contains(" EVENT_UID "))
            .collect();

        assert_eq!(
            geo_entries,
            vec![String::from("geo 51.5;-0.1 EVENT_UID Include[605100]")]
        );
    }

    #[test]
    fn adding_an_override_with_properties_its_event_lacks_leaves_the_indexes_equal_to_a_full_rebuild(
    ) {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let outcome = set_event_override(
            &mut calendar,
            "OTHER_EVENT_UID",
            "19700101T000500Z",
            "CLASS:PRIVATE LOCATION-TYPE:ONLINE RELATED-TO;RELTYPE=PARENT:PARENT_UID",
        );

        assert_eq!(outcome, StoreOutcome::Stored);
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(index_contents(&calendar)
            .contains(&String::from("class PRIVATE OTHER_EVENT_UID Exclude[300]")));
    }

    #[test]
    fn replacing_an_override_with_one_that_omits_its_properties_leaves_the_indexes_equal_to_a_full_rebuild(
    ) {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let outcome = set_override(&mut calendar, "19700108T000500Z", "SUMMARY:Omits the rest");

        assert_eq!(outcome, StoreOutcome::Stored);
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(!index_contents(&calendar)
            .iter()
            .any(|entry| entry.contains("605100")));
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

    #[test]
    fn setting_an_override_changes_an_unshared_event_in_place() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let event_before = Arc::as_ptr(&calendar.events["EVENT_UID"]);

        set_override(
            &mut calendar,
            "19700115T000500Z",
            "CATEGORIES:CATEGORY_FOUR",
        );

        assert_eq!(Arc::as_ptr(&calendar.events["EVENT_UID"]), event_before);
        assert_eq!(calendar.events["EVENT_UID"].overrides.len(), 2);
    }

    fn store_override_last_modified_at(
        calendar: &mut Arc<Calendar>,
        last_modified: &str,
    ) -> StoreOutcome {
        let event_uid = String::from("EVENT_UID");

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

    // RDCL.CAL_IDX_DISABLE then RDCL.CAL_IDX_REBUILD build the indexes from scratch. They must
    // match the indexes that each stored Override updated in turn.
    #[test]
    fn overrides_stored_one_at_a_time_leave_the_indexes_equal_to_a_rebuild_after_disabling() {
        let mut calendar = Arc::new(build_indexed_test_calendar_with_overrides());

        set_event_override(
            &mut calendar,
            "OTHER_EVENT_UID",
            "19700101T000500Z",
            "CATEGORIES:CATEGORY_TWO RELATED-TO;RELTYPE=X-BOOKED:BOOKED_UID",
        );

        let mut disabled = (*calendar).clone();

        disabled.disable_indexes();

        assert!(!index_contents(&calendar).is_empty());
        assert_indexes_match_a_full_rebuild_of(&calendar, disabled);
    }
}
