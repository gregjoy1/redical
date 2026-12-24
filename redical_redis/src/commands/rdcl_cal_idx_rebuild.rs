use std::sync::Arc;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use super::drop_in_background;
use crate::datatype::CALENDAR_DATA_TYPE;
use redical_core::{Calendar, DroppedIndexes};

pub fn redical_calendar_idx_rebuild(ctx: &Context, args: Vec<RedisString>) -> RedisResult {
    if args.is_empty() {
        ctx.log_debug(format!("rdcl.cal_idx_rebuild: WrongArity: {}", args.len()).as_str());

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

    rebuild_and_drop_replaced_in_background(calendar).map_err(RedisError::String)?;

    notify_keyspace_event(ctx, &calendar_uid)?;

    ctx.log_debug(format!("rdcl.cal_idx_rebuild: key: {calendar_uid}").as_str());

    Ok(RedisValue::Bool(true))
}

/// Rebuilds the Calendar's indexes, and drops the indexes it replaces on another thread. Copies the
/// Calendar first if a query shares it.
fn rebuild_and_drop_replaced_in_background(calendar: &mut Arc<Calendar>) -> Result<bool, String> {
    let mut replaced = DroppedIndexes::default();

    let result = Arc::make_mut(calendar).validate_and_replace_indexes(&mut replaced);

    drop_in_background(replaced);

    result
}

fn notify_keyspace_event(ctx: &Context, calendar_uid: &RedisString) -> Result<(), RedisError> {
    let event_message = "rdcl.cal_idx_rebuild";

    if ctx.notify_keyspace_event(NotifyEvent::MODULE, event_message, calendar_uid) == Status::Err {
        return Err(RedisError::String(format!(
            "Notify keyspace event \"rdcl.cal_idx_rebuild\" for calendar: \"{}\"",
            calendar_uid
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::str::FromStr;

    use redical_core::{Event, EventOccurrenceOverride};
    use redical_ical::values::date_time::DateTime;

    use crate::commands::rdcl_evo_del::remove_override;
    use crate::commands::rdcl_evo_prune::prune_calendar_events_overrides;
    use crate::commands::rdcl_evo_set::store_override;
    use crate::commands::rdcl_evt_prune::prune_and_reindex;
    use crate::commands::rdcl_evt_set::store_event;
    use crate::datatype::test_helpers::{
        assert_indexes_match_a_full_rebuild, assert_no_event_indexes,
        build_indexed_test_calendar_with_overrides, event_index_addresses, index_contents,
    };

    fn build_disabled_test_calendar() -> Calendar {
        let mut calendar = build_indexed_test_calendar_with_overrides();

        calendar.disable_indexes();

        calendar
    }

    fn timestamp(date_string: &str) -> i64 {
        DateTime::from_str(date_string)
            .unwrap()
            .get_utc_timestamp(None)
    }

    fn set_event(calendar: &mut Arc<Calendar>, event_uid: &str, ical: &str) {
        let mut event = Event::parse_ical(
            event_uid,
            format!("{ical} LAST-MODIFIED:19700101T030000Z").as_str(),
        )
        .unwrap();

        event.validate().unwrap();

        store_event(calendar, &String::from(event_uid), event).unwrap();
    }

    fn set_override(calendar: &mut Arc<Calendar>, event_uid: &str, date_string: &str, ical: &str) {
        let event_occurrence_override = EventOccurrenceOverride::parse_ical(
            date_string,
            format!("{ical} LAST-MODIFIED:19700101T030000Z").as_str(),
        )
        .unwrap();

        store_override(
            calendar,
            event_uid,
            timestamp(date_string),
            &event_occurrence_override,
        )
        .unwrap();
    }

    fn set_new_event(calendar: &mut Arc<Calendar>) {
        set_event(
            calendar,
            "NEW_EVENT_UID",
            "RRULE:FREQ=WEEKLY;COUNT=3;INTERVAL=1 DTSTART:19710101T000500Z \
             CATEGORIES:CATEGORY_ONE,CATEGORY_FIVE RELATED-TO;RELTYPE=CHILD:CHILD_UID \
             GEO:51.5;-0.1",
        );
    }

    fn replace_event(calendar: &mut Arc<Calendar>) {
        set_event(
            calendar,
            "EVENT_UID",
            "RRULE:FREQ=WEEKLY;COUNT=10;INTERVAL=1 DTSTART:19700101T000500Z \
             CLASS:PRIVATE CATEGORIES:CATEGORY_TWO,CATEGORY_FOUR LOCATION-TYPE:IN-PERSON",
        );
    }

    fn set_overrides(calendar: &mut Arc<Calendar>) {
        set_override(
            calendar,
            "EVENT_UID",
            "19700108T000500Z",
            "CATEGORIES:CATEGORY_SEVEN GEO:48.8;2.3",
        );

        set_override(
            calendar,
            "EVENT_UID",
            "19700129T000500Z",
            "CLASS:PUBLIC RELATED-TO;RELTYPE=X-BOOKED:BOOKED_UID",
        );
    }

    fn delete_override(calendar: &mut Arc<Calendar>) {
        assert!(remove_override(calendar, "EVENT_UID", timestamp("19700115T000500Z")).unwrap());
    }

    fn prune_overrides(calendar: &mut Arc<Calendar>) {
        let pruned_overrides = prune_calendar_events_overrides(
            calendar,
            String::from("EVENT_UID"),
            timestamp("19700122T000500Z"),
            timestamp("19700122T000500Z"),
        )
        .unwrap();

        assert_eq!(pruned_overrides.len(), 1);
    }

    fn delete_event(calendar: &mut Arc<Calendar>) {
        set_event(
            calendar,
            "DELETED_EVENT_UID",
            "DTSTART:19710101T000500Z CATEGORIES:CATEGORY_SIX",
        );

        // RDCL.EVT_DEL has no helper that runs without a Redis Context, unlike the other writes.
        // While the indexes are disabled, its only change to the Calendar is `remove_event`, so
        // the test calls `remove_event` directly.
        Arc::make_mut(calendar).remove_event(&String::from("DELETED_EVENT_UID"));
    }

    fn prune_events(calendar: &mut Arc<Calendar>) {
        let pruned_events = prune_and_reindex(
            calendar,
            timestamp("19700101T000000Z"),
            timestamp("19700102T000000Z"),
        )
        .unwrap();

        assert_eq!(
            pruned_events.keys().collect::<Vec<_>>(),
            [&String::from("OTHER_EVENT_UID")]
        );
    }

    type Write = fn(&mut Arc<Calendar>);

    // Each write command that changes Events or Overrides.
    const WRITES: [(&str, Write); 7] = [
        ("RDCL.EVT_SET of a new Event", set_new_event),
        ("RDCL.EVT_SET of a stored Event", replace_event),
        ("RDCL.EVO_SET", set_overrides),
        ("RDCL.EVO_DEL", delete_override),
        ("RDCL.EVO_PRUNE", prune_overrides),
        ("RDCL.EVT_DEL", delete_event),
        ("RDCL.EVT_PRUNE", prune_events),
    ];

    fn assert_same_indexes(calendar: &Calendar, expected: &Calendar) {
        for (event_uid, event) in &expected.events {
            assert_eq!(calendar.events[event_uid], *event, "Event {event_uid}");
        }

        assert_eq!(index_contents(calendar), index_contents(expected));
    }

    #[test]
    fn rebuilt_indexes_equal_indexes_built_one_write_at_a_time() {
        let built_one_write_at_a_time = build_indexed_test_calendar_with_overrides();

        let mut calendar = Arc::new(built_one_write_at_a_time.clone());

        assert_eq!(
            rebuild_and_drop_replaced_in_background(&mut calendar),
            Ok(true)
        );

        assert!(!index_contents(&calendar).is_empty());
        assert_same_indexes(&calendar, &built_one_write_at_a_time);
    }

    #[test]
    fn a_rebuild_with_indexes_on_keeps_the_event_indexes() {
        let mut calendar = Arc::new(build_indexed_test_calendar_with_overrides());

        let addresses_before = event_index_addresses(&calendar);

        assert_eq!(
            rebuild_and_drop_replaced_in_background(&mut calendar),
            Ok(true)
        );

        assert_eq!(event_index_addresses(&calendar), addresses_before);
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn a_rebuild_after_disabling_restores_the_indexes() {
        let mut calendar = Arc::new(build_disabled_test_calendar());

        assert_eq!(
            rebuild_and_drop_replaced_in_background(&mut calendar),
            Ok(true)
        );

        assert!(calendar.indexes_active);
        assert_same_indexes(&calendar, &build_indexed_test_calendar_with_overrides());
    }

    #[test]
    fn a_rebuild_after_writes_while_disabled_equals_a_full_rebuild() {
        let mut calendar = Arc::new(build_disabled_test_calendar());

        for (_, write) in WRITES {
            write(&mut calendar);
        }

        assert_eq!(
            rebuild_and_drop_replaced_in_background(&mut calendar),
            Ok(true)
        );

        assert_eq!(
            calendar.events.keys().collect::<Vec<_>>(),
            ["EVENT_UID", "NEW_EVENT_UID"]
        );
        assert!(!index_contents(&calendar).is_empty());
        assert_indexes_match_a_full_rebuild(&calendar);
    }

    #[test]
    fn each_write_while_disabled_leaves_no_event_indexes() {
        for (name, write) in WRITES {
            let mut calendar = Arc::new(build_disabled_test_calendar());

            write(&mut calendar);

            assert_no_event_indexes(&calendar, name);
        }
    }

    #[test]
    fn a_rebuild_after_each_write_while_disabled_equals_a_full_rebuild() {
        for (name, write) in WRITES {
            let mut calendar = Arc::new(build_disabled_test_calendar());

            write(&mut calendar);

            assert_eq!(
                rebuild_and_drop_replaced_in_background(&mut calendar),
                Ok(true),
                "{name}"
            );

            assert_indexes_match_a_full_rebuild(&calendar);
        }
    }

    #[test]
    fn a_rebuild_leaves_a_query_view_and_its_indexes_unchanged() {
        let mut calendar = Arc::new(build_disabled_test_calendar());

        let held_by_query = Arc::clone(&calendar);

        assert_eq!(
            rebuild_and_drop_replaced_in_background(&mut calendar),
            Ok(true)
        );

        assert!(!Arc::ptr_eq(&calendar, &held_by_query));
        assert_eq!(*held_by_query, build_disabled_test_calendar());
        assert!(!held_by_query.indexes_active);
        assert!(index_contents(&held_by_query).is_empty());
        assert_same_indexes(&calendar, &build_indexed_test_calendar_with_overrides());
    }
}
