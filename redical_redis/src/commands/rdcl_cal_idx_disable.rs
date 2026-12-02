use std::sync::Arc;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use super::drop_in_background;
use crate::core::{Calendar, ReplacedIndexes};
use crate::datatype::CALENDAR_DATA_TYPE;

pub fn redical_calendar_idx_disable(ctx: &Context, args: Vec<RedisString>) -> RedisResult {
    if args.is_empty() {
        ctx.log_debug(format!("rdcl.cal_idx_disable: WrongArity: {}", args.len()).as_str());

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

    if !calendar.indexes_active {
        ctx.log_debug(
            format!("rdcl.cal_idx_disable: key: {calendar_uid} skipped - already disabled")
                .as_str(),
        );

        return Ok(RedisValue::Bool(false));
    }

    disable_and_drop_removed_in_background(calendar);

    notify_keyspace_event(ctx, &calendar_uid)?;

    ctx.log_debug(format!("rdcl.cal_idx_disable: key: {calendar_uid}").as_str());

    Ok(RedisValue::Bool(true))
}

/// Disables the Calendar's indexes, and drops the indexes it removes on another thread. Copies the
/// Calendar first if a query shares it.
fn disable_and_drop_removed_in_background(calendar: &mut Arc<Calendar>) {
    let mut removed = ReplacedIndexes::default();

    Arc::make_mut(calendar).disable_and_remove_indexes(&mut removed);

    drop_in_background(removed);
}

fn notify_keyspace_event(ctx: &Context, calendar_uid: &RedisString) -> Result<(), RedisError> {
    let event_message = "rdcl.cal_idx_disable";

    if ctx.notify_keyspace_event(NotifyEvent::MODULE, event_message, calendar_uid) == Status::Err {
        return Err(RedisError::String(format!(
            "Notify keyspace event \"rdcl.cal_idx_disable\" for calendar: \"{}\"",
            calendar_uid
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::datatype::test_helpers::{
        build_indexed_test_calendar_with_overrides, index_contents,
    };

    #[test]
    fn disabling_clears_the_calendar_and_event_indexes() {
        let mut calendar = Arc::new(build_indexed_test_calendar_with_overrides());

        disable_and_drop_removed_in_background(&mut calendar);

        assert!(!calendar.indexes_active);
        assert!(index_contents(&calendar).is_empty());

        for (event_uid, event) in &calendar.events {
            assert!(event.indexed_categories.is_none(), "Event {event_uid}");
            assert!(event.indexed_location_type.is_none(), "Event {event_uid}");
            assert!(event.indexed_related_to.is_none(), "Event {event_uid}");
            assert!(event.indexed_geo.is_none(), "Event {event_uid}");
            assert!(event.indexed_class.is_none(), "Event {event_uid}");
        }
    }

    #[test]
    fn disabling_leaves_a_query_view_and_its_indexes_unchanged() {
        let mut calendar = Arc::new(build_indexed_test_calendar_with_overrides());

        let held_by_query = Arc::clone(&calendar);

        disable_and_drop_removed_in_background(&mut calendar);

        assert!(!Arc::ptr_eq(&calendar, &held_by_query));
        assert!(held_by_query.indexes_active);
        assert_eq!(*held_by_query, build_indexed_test_calendar_with_overrides());
        assert_eq!(
            index_contents(&held_by_query),
            index_contents(&build_indexed_test_calendar_with_overrides())
        );
    }
}
