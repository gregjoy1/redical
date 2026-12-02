use std::sync::Arc;

use std::str::FromStr;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::datatype::CALENDAR_DATA_TYPE;
use redical_core::{Calendar, EventOccurrenceOverride};

use redical_ical::values::date_time::DateTime;

fn notify_keyspace_event(
    ctx: &Context,
    calendar_uid: &RedisString,
    event_uid: &String,
    override_date_string: &str,
) -> Result<(), RedisError> {
    let event_message = format!("rdcl.evo_prune:{event_uid}:{override_date_string}");

    if ctx.notify_keyspace_event(NotifyEvent::MODULE, event_message.as_str(), calendar_uid)
        == Status::Err
    {
        return Err(
            RedisError::String(
                format!("Notify keyspace event \"rdcl.evo_prune\" for calendar: \"{}\" event: \"{}\" date string: \"{}\"", calendar_uid, event_uid, override_date_string)
            )
        );
    }

    Ok(())
}

/// Prunes the Overrides of one Event. A query may share the Calendar, so this copies it only when
/// an Override is in the range.
fn prune_calendar_events_overrides(
    calendar: &mut Arc<Calendar>,
    event_uid: String,
    from_timestamp: i64,
    until_timestamp: i64,
) -> Result<Vec<(i64, EventOccurrenceOverride)>, RedisError> {
    let Some(event) = calendar.events.get(&event_uid) else {
        return Err(RedisError::String(format!(
            "No event with UID: '{event_uid}' found",
        )));
    };

    let pruned_timestamps: Vec<i64> = event
        .overrides
        .range(from_timestamp..=until_timestamp)
        .map(|(timestamp, _)| *timestamp)
        .collect();

    if pruned_timestamps.is_empty() {
        return Ok(Vec::new());
    }

    Arc::make_mut(calendar)
        .change_event_overrides(&event_uid, &pruned_timestamps, |event, _update_indexes| {
            event.prune_event_overrides(from_timestamp, until_timestamp)
        })
        .map_err(RedisError::String)
}

fn timestamp_from_date_string(date_string: &str) -> Result<i64, RedisError> {
    DateTime::from_str(date_string)
        .map(|datetime| datetime.get_utc_timestamp(None))
        .map_err(RedisError::String)
}

fn timestamps_from_date_strings(
    from_date_string: String,
    until_date_string: String,
) -> Result<(i64, i64), RedisError> {
    let from_timestamp = timestamp_from_date_string(&from_date_string)?;
    let until_timestamp = timestamp_from_date_string(&until_date_string)?;

    if from_timestamp > until_timestamp {
        return Err(RedisError::String(format!(
            "FROM date: {} cannot be greater than the UNTIL date: {}",
            from_date_string, until_date_string
        )));
    }

    Ok((from_timestamp, until_timestamp))
}

pub fn redical_event_override_prune(ctx: &Context, args: Vec<RedisString>) -> RedisResult {
    if args.len() < 3 || args.len() > 5 {
        ctx.log_debug(format!("rdcl.evo_prune: WrongArity: {}", args.len()).as_str());

        return Err(RedisError::WrongArity);
    }

    let mut args = args.into_iter().skip(1);

    let calendar_uid = args.next_arg()?;

    let calendar_key = ctx.open_key_writable(&calendar_uid);

    let Some(calendar) = calendar_key.get_value::<Arc<Calendar>>(&CALENDAR_DATA_TYPE)? else {
        return Err(RedisError::String(format!(
            "No Calendar found on key: {calendar_uid}"
        )));
    };

    let prune_count = if args.len() == 3 {
        let event_uid = args.next_arg()?.to_string();

        let (from_timestamp, until_timestamp) = timestamps_from_date_strings(
            args.next_arg()?.to_string(),
            args.next_arg()?.to_string(),
        )?;

        ctx.log_debug(
            format!("rdcl.evo_prune: calendar_uid: {calendar_uid} event_uid: {event_uid} from_timestamp: {from_timestamp} until_timestamp: {until_timestamp}").as_str()
        );

        // Use this command when replicating across other Redis instances.
        // We call this here to ensure all replicas begin at and reach the same point if any errors
        // are raised in the following prune process.
        ctx.replicate_verbatim();

        let pruned_overrides = prune_calendar_events_overrides(
            calendar,
            event_uid.to_owned(),
            from_timestamp,
            until_timestamp,
        )?;

        let prune_count = pruned_overrides.len();

        for (override_timestamp, _event_occurrence_override) in pruned_overrides.into_iter() {
            notify_keyspace_event(
                ctx,
                &calendar_uid,
                &event_uid,
                &DateTime::from(override_timestamp).render_formatted_date_time(None),
            )?;
        }

        prune_count
    } else {
        let (from_timestamp, until_timestamp) = timestamps_from_date_strings(
            args.next_arg()?.to_string(),
            args.next_arg()?.to_string(),
        )?;

        ctx.log_debug(
            format!("rdcl.evo_prune: calendar_uid: {calendar_uid} from_timestamp: {from_timestamp} until_timestamp: {until_timestamp}").as_str()
        );

        let event_uids: Vec<String> = calendar
            .events
            .iter()
            .filter(|(_, event)| event.has_overrides_between(from_timestamp, until_timestamp))
            .map(|(event_uid, _)| event_uid.to_owned())
            .collect();

        // Use this command when replicating across other Redis instances.
        // We call this here to ensure all replicas begin at and reach the same point if any errors
        // are raised in the following prune process.
        ctx.replicate_verbatim();

        let mut prune_count = 0;

        for event_uid in event_uids {
            let pruned_overrides = prune_calendar_events_overrides(
                calendar,
                event_uid.to_owned(),
                from_timestamp,
                until_timestamp,
            )?;

            prune_count += pruned_overrides.len();

            for (override_timestamp, _event_occurrence_override) in pruned_overrides.into_iter() {
                notify_keyspace_event(
                    ctx,
                    &calendar_uid,
                    &event_uid,
                    &DateTime::from(override_timestamp).render_formatted_date_time(None),
                )?;
            }
        }

        prune_count
    };

    Ok(RedisValue::Integer(prune_count as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::datatype::test_helpers::{
        add_test_override, assert_indexes_match_a_full_rebuild, build_indexed_test_calendar,
        build_test_calendar, index_contents,
    };

    fn prune_indexed_override(calendar: &mut Arc<Calendar>) -> usize {
        prune_calendar_events_overrides(calendar, String::from("EVENT_UID"), 600000, 700000)
            .unwrap()
            .len()
    }

    #[test]
    fn pruning_an_override_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        assert_eq!(prune_indexed_override(&mut calendar), 1);
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(!index_contents(&calendar)
            .iter()
            .any(|entry| entry.contains("CATEGORY_THREE")));
    }

    #[test]
    fn pruning_several_overrides_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = build_indexed_test_calendar();

        let event_occurrence_override = EventOccurrenceOverride::parse_ical(
            "19700115T000500Z",
            "CATEGORIES:CATEGORY_FOUR GEO:40.7;-74.0 LAST-MODIFIED:19700101T020500Z",
        )
        .unwrap();

        calendar
            .change_event_overrides("EVENT_UID", &[1209900], |event, update_indexes| {
                event.override_occurrence(&event_occurrence_override, update_indexes)
            })
            .unwrap();

        let mut calendar = Arc::new(calendar);

        let pruned_overrides =
            prune_calendar_events_overrides(&mut calendar, String::from("EVENT_UID"), 0, 2000000)
                .unwrap();

        assert_eq!(pruned_overrides.len(), 2);
        assert_indexes_match_a_full_rebuild(&calendar);
        assert!(!index_contents(&calendar)
            .iter()
            .any(|entry| entry.contains("CATEGORY_FOUR")));
    }

    #[test]
    fn pruning_an_override_with_a_blank_geo_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = build_indexed_test_calendar();

        add_test_override(&mut calendar, "EVENT_UID", "19700115T000500Z", "GEO:;");

        let mut calendar = Arc::new(calendar);

        let pruned_overrides =
            prune_calendar_events_overrides(&mut calendar, String::from("EVENT_UID"), 0, 2000000)
                .unwrap();

        assert_eq!(pruned_overrides.len(), 2);
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn pruning_overrides_that_add_and_omit_properties_leaves_the_indexes_equal_to_a_full_rebuild() {
        let mut calendar = build_indexed_test_calendar();

        add_test_override(
            &mut calendar,
            "OTHER_EVENT_UID",
            "19700101T000500Z",
            "CLASS:PRIVATE LOCATION-TYPE:ONLINE RELATED-TO;RELTYPE=PARENT:PARENT_UID",
        );

        add_test_override(
            &mut calendar,
            "EVENT_UID",
            "19700115T000500Z",
            "SUMMARY:Omits the rest",
        );

        let mut calendar = Arc::new(calendar);

        for event_uid in ["OTHER_EVENT_UID", "EVENT_UID"] {
            prune_calendar_events_overrides(&mut calendar, String::from(event_uid), 0, 2000000)
                .unwrap();

            assert_indexes_match_a_full_rebuild(&calendar);
        }

        assert!(calendar
            .events
            .values()
            .all(|event| event.overrides.is_empty()));
    }

    #[test]
    fn pruning_an_override_leaves_a_query_view_and_its_indexes_unchanged() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let held_by_query = Arc::clone(&calendar);
        let held_index_contents = index_contents(&held_by_query);

        prune_indexed_override(&mut calendar);

        assert_eq!(held_by_query.events, build_indexed_test_calendar().events);
        assert_eq!(index_contents(&held_by_query), held_index_contents);
        assert_ne!(index_contents(&calendar), held_index_contents);
    }

    #[test]
    fn pruning_an_override_changes_an_unshared_event_in_place() {
        let mut calendar = Arc::new(build_indexed_test_calendar());

        let event_before = Arc::as_ptr(&calendar.events["EVENT_UID"]);

        prune_indexed_override(&mut calendar);

        assert_eq!(Arc::as_ptr(&calendar.events["EVENT_UID"]), event_before);
        assert!(calendar.events["EVENT_UID"].overrides.is_empty());
    }

    #[test]
    fn pruning_a_missing_event_leaves_a_shared_calendar_uncopied() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let result =
            prune_calendar_events_overrides(&mut calendar, String::from("MISSING_UID"), 0, 1000);

        assert!(result.is_err());
        assert!(Arc::ptr_eq(&calendar, &held_by_query));
    }

    #[test]
    fn pruning_a_range_without_overrides_leaves_a_shared_calendar_uncopied() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let pruned_overrides =
            prune_calendar_events_overrides(&mut calendar, String::from("EVENT_UID"), 0, 100)
                .unwrap();

        assert!(pruned_overrides.is_empty());
        assert!(Arc::ptr_eq(&calendar, &held_by_query));
    }

    #[test]
    fn pruning_an_override_copies_a_shared_calendar() {
        let mut calendar = Arc::new(build_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        let pruned_overrides =
            prune_calendar_events_overrides(&mut calendar, String::from("EVENT_UID"), 0, 1000)
                .unwrap();

        assert_eq!(pruned_overrides.len(), 1);
        assert!(!Arc::ptr_eq(&calendar, &held_by_query));
        assert_eq!(*held_by_query, build_test_calendar());
    }
}
