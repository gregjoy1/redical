use std::sync::Arc;

use redis_module::{
    Context, NextArg, NotifyEvent, RedisError, RedisResult, RedisString, RedisValue, Status,
};

use crate::core::Calendar;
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

    let calendar = Arc::make_mut(calendar);

    if !calendar.indexes_active {
        ctx.log_debug(
            format!("rdcl.cal_idx_disable: key: {calendar_uid} skipped - already disabled")
                .as_str(),
        );

        return Ok(RedisValue::Bool(false));
    }

    calendar.disable_indexes();

    notify_keyspace_event(ctx, &calendar_uid)?;

    ctx.log_debug(format!("rdcl.cal_idx_disable: key: {calendar_uid}").as_str());

    Ok(RedisValue::Bool(true))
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
