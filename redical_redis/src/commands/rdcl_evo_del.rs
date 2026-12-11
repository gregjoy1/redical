use std::sync::Arc;

use std::str::FromStr;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::datatype::CALENDAR_DATA_TYPE;
use redical_core::{Calendar, CalendarIndexUpdater, InvertedEventIndex};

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
    let Some(mut event) = calendar.events.get(event_uid).cloned() else {
        return Err(RedisError::String(format!(
            "No event with UID: '{event_uid}' found",
        )));
    };

    let was_override_removed = Arc::make_mut(&mut event)
        .remove_occurrence_override(override_timestamp, calendar.indexes_active.to_owned())
        .map_err(RedisError::String)?
        .is_some();

    if !was_override_removed {
        return Ok(false);
    }

    let calendar = Arc::make_mut(calendar);

    // HashMap.insert returns the old value (if present) which we can use in diffing old -> new.
    let existing_event = calendar
        .events
        .insert(event_uid.to_owned(), event.to_owned());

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

        let mut calendar_index_updater = CalendarIndexUpdater::new(&event_uid.to_owned(), calendar);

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

    use crate::datatype::test_helpers::build_test_calendar;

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
