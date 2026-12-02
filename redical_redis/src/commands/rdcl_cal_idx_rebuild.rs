use std::sync::Arc;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::datatype::CALENDAR_DATA_TYPE;
use redical_core::Calendar;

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

    let calendar = Arc::make_mut(calendar);

    calendar
        .validate_and_rebuild_indexes()
        .map_err(RedisError::String)?;

    notify_keyspace_event(ctx, &calendar_uid)?;

    ctx.log_debug(format!("rdcl.cal_idx_rebuild: key: {calendar_uid}").as_str());

    Ok(RedisValue::Bool(true))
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
    use crate::datatype::test_helpers::{
        add_test_override, build_indexed_test_calendar, index_contents,
    };

    use redical_core::Calendar;

    // Builds the indexes one write at a time, as the commands do.
    fn calendar_indexed_one_write_at_a_time() -> Calendar {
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

        add_test_override(
            &mut calendar,
            "OTHER_EVENT_UID",
            "19700101T000500Z",
            "CATEGORIES:CATEGORY_TWO RELATED-TO;RELTYPE=X-BOOKED:BOOKED_UID",
        );

        calendar
    }

    #[test]
    fn rebuilt_indexes_equal_indexes_built_one_write_at_a_time() {
        let indexed_one_write_at_a_time = calendar_indexed_one_write_at_a_time();

        let mut calendar = indexed_one_write_at_a_time.clone();

        calendar.disable_indexes();
        calendar.validate_and_rebuild_indexes().unwrap();

        assert!(!index_contents(&calendar).is_empty());
        assert_eq!(calendar.events, indexed_one_write_at_a_time.events);
        assert_eq!(
            index_contents(&calendar),
            index_contents(&indexed_one_write_at_a_time)
        );
    }
}
