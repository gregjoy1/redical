use std::sync::Arc;

use std::str::FromStr;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::datatype::CALENDAR_DATA_TYPE;
use redical_core::Calendar;

use redical_ical::values::date_time::DateTime;

pub fn redical_event_override_del(ctx: &Context, args: Vec<RedisString>) -> RedisResult {
    if args.len() < 3 {
        ctx.log_debug(format!("rdcl.evo_del: WrongArity: {}", args.len()).as_str());

        return Err(RedisError::WrongArity);
    }

    let mut args = args.into_iter().skip(1);

    let calendar_uid = args.next_arg()?;
    let event_uid = args.next_arg()?.to_string();
    let override_date_string = args.next_arg()?.try_as_str()?;

    let override_timestamp = DateTime::from_str(override_date_string)
        .map(|datetime| datetime.get_utc_timestamp(None))
        .map_err(RedisError::String)?;

    ctx.log_debug(
        format!("rdcl.evo_del: calendar_uid: {calendar_uid} event_uid: {event_uid} occurrence date string: {override_date_string}").as_str()
    );

    let calendar_key = ctx.open_key_writable(&calendar_uid);

    let Some(calendar) = calendar_key.get_value::<Arc<Calendar>>(&CALENDAR_DATA_TYPE)? else {
        return Err(RedisError::String(format!(
            "No Calendar found on key: {calendar_uid}"
        )));
    };

    let was_override_removed = remove_override(calendar, &event_uid, override_timestamp)?;

    // Use this command when replicating across other Redis instances.
    ctx.replicate_verbatim();

    if was_override_removed {
        notify_keyspace_event(ctx, &calendar_uid, &event_uid, override_date_string)?;
    }

    Ok(RedisValue::Bool(was_override_removed))
}

/// Removes one Override and reports whether it existed. A query may share the Calendar, so this
/// copies it only when the Override exists.
fn remove_override(
    calendar: &mut Arc<Calendar>,
    event_uid: &str,
    override_timestamp: i64,
) -> Result<bool, RedisError> {
    let Some(event) = calendar.events.get(event_uid) else {
        return Err(RedisError::String(format!(
            "No event with UID: '{event_uid}' found",
        )));
    };

    if !event.overrides.contains_key(&override_timestamp) {
        return Ok(false);
    }

    let update_indexes = calendar.indexes_active;

    Arc::make_mut(calendar)
        .change_event_overrides(event_uid, &[override_timestamp], |event| {
            event.remove_occurrence_override(override_timestamp, update_indexes)
        })
        .map_err(RedisError::String)?;

    Ok(true)
}

fn notify_keyspace_event(
    ctx: &Context,
    calendar_uid: &RedisString,
    event_uid: &String,
    override_date_string: &str,
) -> Result<(), RedisError> {
    let event_message = format!("rdcl.evo_del:{event_uid}:{override_date_string}");

    if ctx.notify_keyspace_event(NotifyEvent::MODULE, event_message.as_str(), calendar_uid)
        == Status::Err
    {
        return Err(
            RedisError::String(
                format!("Notify keyspace event \"rdcl.evo_del\" for calendar: \"{}\" event: \"{}\" date string: \"{}\"", calendar_uid, event_uid, override_date_string)
            )
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::datatype::test_helpers::{
        add_test_override, assert_indexes_match_a_full_rebuild, build_indexed_test_calendar,
        build_test_calendar, index_contents,
    };

    // 19700108T000500Z, the Override in `build_indexed_test_calendar`.
    const INDEXED_OVERRIDE_TIMESTAMP: i64 = 605100;

    #[test]
    fn deleting_an_override_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let was_override_removed =
            remove_override(&mut calendar, "EVENT_UID", INDEXED_OVERRIDE_TIMESTAMP).unwrap();

        assert!(was_override_removed);
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(!index_contents(&calendar)
            .iter()
            .any(|entry| entry.contains("CATEGORY_THREE")));
    }

    #[test]
    fn deleting_an_override_with_a_blank_geo_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = build_indexed_test_calendar();

        add_test_override(&mut calendar, "EVENT_UID", "19700115T000500Z", "GEO:;");

        let mut calendar = Arc::new(calendar);

        assert!(remove_override(&mut calendar, "EVENT_UID", 1209900).unwrap());
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn deleting_an_override_with_properties_its_event_lacks_leaves_the_indexes_equal_to_a_full_rebuild(
    ) {
        let mut calendar = build_indexed_test_calendar();

        add_test_override(
            &mut calendar,
            "OTHER_EVENT_UID",
            "19700101T000500Z",
            "CLASS:PRIVATE LOCATION-TYPE:ONLINE RELATED-TO;RELTYPE=PARENT:PARENT_UID",
        );

        let mut calendar = Arc::new(calendar);

        assert!(remove_override(&mut calendar, "OTHER_EVENT_UID", 300).unwrap());
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(!index_contents(&calendar)
            .iter()
            .any(|entry| entry.contains("OTHER_EVENT_UID") && entry.contains("[300]")));
    }

    #[test]
    fn deleting_an_override_that_omits_its_events_properties_leaves_the_indexes_equal_to_a_full_rebuild(
    ) {
        let mut calendar = build_indexed_test_calendar();

        add_test_override(
            &mut calendar,
            "EVENT_UID",
            "19700115T000500Z",
            "SUMMARY:Omits the rest",
        );

        let mut calendar = Arc::new(calendar);

        assert!(remove_override(&mut calendar, "EVENT_UID", 1209900).unwrap());
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn deleting_an_override_leaves_a_query_view_and_its_indexes_unchanged() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let held_by_query = Arc::clone(&calendar);
        let held_index_contents = index_contents(&held_by_query);

        remove_override(&mut calendar, "EVENT_UID", INDEXED_OVERRIDE_TIMESTAMP).unwrap();

        assert_eq!(held_by_query.events, build_indexed_test_calendar().events);
        assert_eq!(index_contents(&held_by_query), held_index_contents);
        assert_ne!(index_contents(&calendar), held_index_contents);
    }

    #[test]
    fn deleting_an_override_changes_an_unshared_event_in_place() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let event_before = Arc::as_ptr(&calendar.events["EVENT_UID"]);

        remove_override(&mut calendar, "EVENT_UID", INDEXED_OVERRIDE_TIMESTAMP).unwrap();

        assert_eq!(Arc::as_ptr(&calendar.events["EVENT_UID"]), event_before);
        assert!(calendar.events["EVENT_UID"].overrides.is_empty());
    }

    #[test]
    fn deleting_a_missing_override_leaves_a_shared_calendar_uncopied() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let was_override_removed = remove_override(&mut calendar, "EVENT_UID", 0).unwrap();

        assert!(!was_override_removed);
        assert!(Arc::ptr_eq(&calendar, &held_by_query));
    }

    #[test]
    fn deleting_an_override_copies_a_shared_calendar() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let was_override_removed = remove_override(&mut calendar, "EVENT_UID", 300).unwrap();

        assert!(was_override_removed);
        assert!(!Arc::ptr_eq(&calendar, &held_by_query));
        assert_eq!(*held_by_query, build_test_calendar());
    }
}
