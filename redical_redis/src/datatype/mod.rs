use redical_core::Calendar;

use redis_module::{
    logging,
    native_types::RedisType,
    raw::{self, RedisModuleIO, RedisModuleString},
    RedisModuleTypeMethods,
};

use std::{
    ffi::{c_int, c_void},
    panic::{catch_unwind, AssertUnwindSafe},
    ptr::null_mut,
    sync::Arc,
};

mod mem_usage;
mod rdb_codec;
mod rdb_data;

#[cfg(test)]
pub(crate) mod test_helpers;

use rdb_data::{RDBCalendar, RDBCalendarEnvelope};

/// Tags the layout of the raw bincode dump in the envelope's `version` field. The fast load path
/// runs only when a saved dump carries this exact tag, so any build with the same layout can load
/// it. Bump the number whenever the serialized layout of `Calendar` changes; the
/// `raw_dump_matches_pinned_fixture_bytes` test fails until you do. Older builds wrote their git
/// SHA here, which never equals this tag, so their dumps load through the logical dump.
const RAW_FORMAT_VERSION: &str = "redical-raw-1";

/// Thin wrappers around redis_module::logging that are no-ops in test mode.
/// The upstream `cfg!(test)` check only applies when redis-module itself is
/// under test, not when our crate is tested as a dependent.
mod log {
    /// Log at DEBUG level; silently ignored during tests to avoid FFI calls.
    #[allow(unused_variables)]
    pub fn debug(message: &str) {
        if !cfg!(test) {
            super::logging::log_debug(message);
        }
    }

    /// Log at NOTICE level; silently ignored during tests to avoid FFI calls.
    #[allow(unused_variables)]
    pub fn notice(message: &str) {
        if !cfg!(test) {
            super::logging::log_notice(message);
        }
    }

    /// Log at WARNING level; silently ignored during tests to avoid FFI calls.
    #[allow(unused_variables)]
    pub fn warning(message: &str) {
        if !cfg!(test) {
            super::logging::log_warning(message);
        }
    }
}

pub const CALENDAR_DATA_TYPE_NAME: &str = "RICAL_CAL";
pub const CALENDAR_DATA_TYPE_VERSION: i32 = 1;

/// Each key holds a raw pointer to a `Box<Arc<Calendar>>`. Queries take an `Arc` clone so they can
/// run on a worker thread without copying the Calendar. Writes go through `Arc::make_mut`, which
/// copies the Calendar only while a query still holds an `Arc` to it.
pub static CALENDAR_DATA_TYPE: RedisType = RedisType::new(
    CALENDAR_DATA_TYPE_NAME,
    CALENDAR_DATA_TYPE_VERSION,
    RedisModuleTypeMethods {
        version: redis_module::TYPE_METHOD_VERSION,
        rdb_load: Some(rdb_load),
        rdb_save: Some(rdb_save),
        aof_rewrite: Some(aof_rewrite),
        mem_usage: None,
        digest: None,
        free: Some(free),
        aux_load: None,
        aux_save: None,
        aux_save2: None,
        aux_save_triggers: 0,
        free_effort: Some(free_effort),
        unlink: None,
        copy: Some(copy),
        defrag: None,

        copy2: None,
        free_effort2: None,
        mem_usage2: Some(mem_usage2),
        unlink2: None,
    },
);

/// Borrows the `Arc<Calendar>` behind the value pointer Redis passes to a type callback.
///
/// # Safety
///
/// The caller must make sure that:
///
/// 1. `value` is a live, non-null value pointer of `CALENDAR_DATA_TYPE`.
/// 2. Redis does not free the value while the returned reference lives.
/// 3. No `&mut` to the same `Arc` is live while the returned reference is.
/// 4. The returned reference does not outlive the type callback that received `value`.
unsafe fn stored_calendar<'a>(value: *const c_void) -> &'a Arc<Calendar> {
    // SAFETY: every value of `CALENDAR_DATA_TYPE` is a `Box<Arc<Calendar>>` turned into a raw
    // pointer, so the cast type is right. The caller guarantees the pointer is non-null and live,
    // and that no `&mut` to it is live.
    unsafe { &*(value as *const Arc<Calendar>) }
}

/// Redis RDB load callback. Deserializes a Calendar from the RDB snapshot,
/// first attempting the envelope format, then falling back to a bare logical
/// dump for backward compatibility.
pub extern "C" fn rdb_load(rdb: *mut raw::RedisModuleIO, _encver: c_int) -> *mut c_void {
    let Ok(buffer) = raw::load_string_buffer(rdb) else {
        log::warning("RDB load: failed to read string buffer from RDB");

        return null_mut();
    };

    let bytes: &[u8] = buffer.as_ref();

    let calendar = match rdb_codec::decode::<RDBCalendarEnvelope>(bytes) {
        Ok(envelope) => load_from_envelope(envelope),

        Err(_) => {
            log::notice("RDB calendar load: not envelope format, trying logical dump");

            load_from_legacy_logical_dump(bytes)
        }
    };

    Box::into_raw(Box::new(Arc::new(calendar))).cast::<c_void>()
}

/// Restore a Calendar from a versioned envelope. When the saved version
/// equals `RAW_FORMAT_VERSION`, takes a fast path by deserializing the raw
/// bincode dump directly. On version mismatch, corrupted data, or panic,
/// falls back to rebuilding the Calendar from the logical dump.
pub(crate) fn load_from_envelope(envelope: RDBCalendarEnvelope) -> Calendar {
    if envelope.version.as_deref() != Some(RAW_FORMAT_VERSION) {
        let saved = envelope.version.as_deref().unwrap_or("None");

        log::warning(&format!(
            "RDB load: fast path skipped (raw format version mismatch: {saved} vs {RAW_FORMAT_VERSION})"
        ));
    } else {
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<Calendar, String> {
            let mut calendar = rdb_codec::decode::<Calendar>(&envelope.raw_dump)
                .map_err(|error| format!("{error}"))?;

            calendar
                .validate_and_rebuild_indexes()
                .map_err(|error| error.to_string())?;

            Ok(calendar)
        }));

        match result {
            Ok(Ok(calendar)) => {
                log::debug("RDB load: fast path OK");

                return calendar;
            }

            Ok(Err(error)) => {
                log::warning(&format!(
                    "RDB load: fast path failed ({error}), using logical dump fallback"
                ));
            }

            Err(panic_payload) => {
                let message = if let Some(panic_error_message) =
                    panic_payload.downcast_ref::<&str>()
                {
                    (*panic_error_message).to_string()
                } else if let Some(panic_error_message) = panic_payload.downcast_ref::<String>() {
                    panic_error_message.clone()
                } else {
                    String::from("unknown panic")
                };

                log::warning(
                    &format!("RDB load: fast path panicked (payload: '{message}'), using logical dump fallback")
                );
            }
        }
    }

    Calendar::try_from(&envelope.logical_dump)
        .unwrap_or_else(|error| panic!("RDB load: logical dump fallback failed: {error}"))
}

/// Restore a Calendar from a bare logical dump (portable iCal representation)
/// without envelope wrapping, versioning, or a raw bincode dump.
///
/// This caters to legacy versions of RediCal which simply dumped a logical
/// representation of a Calendar to RDB.
pub(crate) fn load_from_legacy_logical_dump(bytes: &[u8]) -> Calendar {
    let rdb_calendar: RDBCalendar = rdb_codec::decode(bytes).unwrap();

    Calendar::try_from(&rdb_calendar).unwrap_or_else(|error| {
        panic!("RDB load: logical dump failed for Calendar with error: {error:#?}")
    })
}

/// Redis RDB save callback. Serializes a Calendar into a versioned envelope
/// containing both the raw bincode dump (for fast reload on builds with the same raw format version)
/// and the logical dump (portable iCal representation for cross-version compatibility).
pub unsafe extern "C" fn rdb_save(rdb: *mut raw::RedisModuleIO, value: *mut c_void) {
    // SAFETY: Redis passes the live value pointer of the key it saves.
    let calendar: &Calendar = unsafe { stored_calendar(value) };

    let raw_dump = rdb_codec::encode(calendar).unwrap();

    let rdb_calendar = RDBCalendar::try_from(calendar).unwrap_or_else(|error| {
        panic!("rdb_save failed for Calendar with error: {error:#?}");
    });

    let envelope = RDBCalendarEnvelope {
        version: Some(String::from(RAW_FORMAT_VERSION)),
        raw_dump,
        logical_dump: rdb_calendar,
    };

    let bytes = rdb_codec::encode(&envelope).unwrap();

    raw::save_slice(rdb, &bytes);
}

/// Redis AOF rewrite callback. Currently a no-op because a Calendar is built
/// from multiple commands and there is no single command that can reconstruct it.
unsafe extern "C" fn aof_rewrite(
    _aof: *mut RedisModuleIO,
    _key: *mut RedisModuleString,
    _value: *mut c_void,
) {
    // A Calendar is built from multiple commands (RICAL_SET, property decorators, etc.)
    // so there is no single Redis command that can reconstruct it. AOF rewrite is a no-op
    // until a multi-command emit strategy is designed in a future version.
}

/// Redis memory usage callback for `MEMORY USAGE`. Returns an estimate of the
/// heap bytes the Calendar holds, measured on `sample_size` samples.
unsafe extern "C" fn mem_usage2(
    _ctx: *mut raw::RedisModuleKeyOptCtx,
    value: *const c_void,
    sample_size: usize,
) -> usize {
    // SAFETY: Redis passes the live value pointer of the key it measures.
    let calendar = unsafe { stored_calendar(value) };

    mem_usage::estimate_stored_calendar_heap_size(calendar, sample_size)
}

/// Redis free callback. Drops the key's `Arc` when Redis evicts or deletes a
/// key. The Calendar itself is freed once no running query holds an `Arc` to
/// it. Handles the NULL pointer case for Redis 6.0.
unsafe extern "C" fn free(value: *mut c_void) {
    if value.is_null() {
        // on Redis 6.0 we might get a NULL value here, so we need to handle it.
        return;
    }

    drop(Box::from_raw(value as *mut Arc<Calendar>));
}

/// Redis free effort callback. Returns the number of Events and Overrides the Calendar holds.
/// When this is over Redis's lazyfree threshold (64), `UNLINK` and the other lazy frees run
/// `free` on Redis's lazyfree thread instead of the main thread. `free` is safe there: it only
/// drops Rust values, makes no Redis API calls, and the module's allocator is thread-safe.
unsafe extern "C" fn free_effort(_key: *mut RedisModuleString, value: *const c_void) -> usize {
    // SAFETY: Redis passes the live value pointer of the key it is about to free.
    let calendar = unsafe { stored_calendar(value) };

    calendar
        .events
        .values()
        .map(|event| 1 + event.overrides.len())
        .sum()
}

/// Redis COPY command callback. Clones the Calendar for the new key. The two
/// Calendars share each Event until a write replaces it, so a write to one key
/// never shows in the other.
unsafe extern "C" fn copy(
    _fromkey: *mut RedisModuleString,
    _tokey: *mut RedisModuleString,
    value: *const c_void,
) -> *mut c_void {
    // SAFETY: Redis passes the live value pointer of the source key.
    let calendar: &Calendar = unsafe { stored_calendar(value) };

    let calendar_cloned = calendar.clone();

    Box::into_raw(Box::new(Arc::new(calendar_cloned))).cast::<c_void>()
}

#[cfg(test)]
mod load_tests {
    use super::*;

    use super::test_helpers::{
        assert_indexes_match_a_full_rebuild, build_indexed_test_calendar_with_overrides,
        build_test_calendar, fixture_path, index_contents,
    };

    use pretty_assertions_sorted::assert_eq;

    #[test]
    fn load_from_envelope_with_none_version_uses_logical_dump_fallback() {
        let calendar = build_test_calendar();
        let rdb_calendar = RDBCalendar::try_from(&calendar).unwrap();
        let raw_dump = rdb_codec::encode(&calendar).unwrap();

        let envelope = RDBCalendarEnvelope {
            version: None,
            raw_dump,
            logical_dump: rdb_calendar,
        };

        let result = load_from_envelope(envelope);

        assert_eq!(result, calendar);
    }

    #[test]
    fn load_from_legacy_logical_dump_produces_correct_calendar() {
        let calendar = build_test_calendar();
        let rdb_calendar = RDBCalendar::try_from(&calendar).unwrap();
        let bytes = rdb_codec::encode(&rdb_calendar).unwrap();

        let result = load_from_legacy_logical_dump(&bytes);

        assert_eq!(result, calendar);
    }

    #[test]
    fn load_from_envelope_with_corrupted_raw_dump_falls_back_to_logical_dump() {
        let calendar = build_test_calendar();
        let rdb_calendar = RDBCalendar::try_from(&calendar).unwrap();

        let envelope = RDBCalendarEnvelope {
            version: Some(String::from(RAW_FORMAT_VERSION)),
            raw_dump: vec![0xFF, 0xFF, 0xFF],
            logical_dump: rdb_calendar,
        };

        let result = load_from_envelope(envelope);

        assert_eq!(result, calendar);
    }

    #[test]
    fn load_from_legacy_logical_dump_fixture_produces_correct_calendar() {
        let bytes = std::fs::read(fixture_path("rdb_calendar_logical_dump.bin")).unwrap();

        let result = load_from_legacy_logical_dump(&bytes);

        assert_eq!(result, build_test_calendar());
    }

    #[test]
    fn load_mismatch_fixture_falls_back_to_logical_dump() {
        let bytes = std::fs::read(fixture_path("rdb_calendar_envelope_mismatch.bin")).unwrap();

        let envelope: RDBCalendarEnvelope = rdb_codec::decode(&bytes).unwrap();

        let result = load_from_envelope(envelope);

        assert_eq!(result, build_test_calendar());
    }

    fn build_envelope_with_distinct_dumps(version: Option<String>) -> RDBCalendarEnvelope {
        let raw_calendar = build_test_calendar();
        let logical_calendar = Calendar::new(String::from("LOGICAL_DUMP_UID"));

        RDBCalendarEnvelope {
            version,
            raw_dump: rdb_codec::encode(&raw_calendar).unwrap(),
            logical_dump: RDBCalendar::try_from(&logical_calendar).unwrap(),
        }
    }

    // If this fails, the raw bincode layout of Calendar changed. Bump RAW_FORMAT_VERSION and add a
    // fixture for the new version, so dumps saved with the old layout skip the fast path.
    #[test]
    fn raw_dump_matches_pinned_fixture_bytes() {
        let fixture = fixture_path(&format!("rdb_calendar_raw_dump_{RAW_FORMAT_VERSION}.bin"));

        let bytes = std::fs::read(&fixture).unwrap_or_else(|error| {
            panic!("no raw dump fixture for {RAW_FORMAT_VERSION} at {fixture:?}: {error}")
        });

        assert_eq!(rdb_codec::encode(&build_test_calendar()).unwrap(), bytes);
    }

    // The raw and logical dumps hold different Calendars, so the result shows which path ran.
    #[test]
    fn load_from_envelope_with_current_raw_format_version_uses_raw_dump() {
        let envelope = build_envelope_with_distinct_dumps(Some(String::from(RAW_FORMAT_VERSION)));

        let result = load_from_envelope(envelope);

        assert_eq!(result, build_test_calendar());
    }

    #[test]
    fn load_from_envelope_with_git_sha_version_uses_logical_dump() {
        let envelope = build_envelope_with_distinct_dumps(Some(String::from("92fd12b")));

        let result = load_from_envelope(envelope);

        assert_eq!(result.uid.uid.to_string(), "LOGICAL_DUMP_UID");
    }

    #[test]
    fn load_from_envelope_with_empty_version_uses_logical_dump() {
        let envelope = build_envelope_with_distinct_dumps(Some(String::new()));

        let result = load_from_envelope(envelope);

        assert_eq!(result.uid.uid.to_string(), "LOGICAL_DUMP_UID");
    }

    // A loaded Calendar always has its indexes on, so the rule that a disabled Calendar's Events
    // have no indexes holds for it.
    #[test]
    fn loading_a_calendar_saved_with_indexes_disabled_turns_them_on() {
        let mut calendar = build_indexed_test_calendar_with_overrides();

        calendar.disable_indexes();

        for version in [Some(String::from(RAW_FORMAT_VERSION)), None] {
            let envelope = RDBCalendarEnvelope {
                version: version.clone(),
                raw_dump: rdb_codec::encode(&calendar).unwrap(),
                logical_dump: RDBCalendar::try_from(&calendar).unwrap(),
            };

            let result = load_from_envelope(envelope);

            assert!(result.indexes_active, "version {version:?}");
            assert!(!index_contents(&result).is_empty(), "version {version:?}");
            assert_indexes_match_a_full_rebuild(&result);
        }
    }

    #[test]
    fn envelope_round_trip_produces_correct_calendar() {
        let calendar = build_test_calendar();
        let rdb_calendar = RDBCalendar::try_from(&calendar).unwrap();
        let raw_dump = rdb_codec::encode(&calendar).unwrap();

        let envelope = RDBCalendarEnvelope {
            version: Some(String::from(RAW_FORMAT_VERSION)),
            raw_dump,
            logical_dump: rdb_calendar,
        };

        let bytes = rdb_codec::encode(&envelope).unwrap();
        let deserialized = rdb_codec::decode::<RDBCalendarEnvelope>(&bytes).unwrap();

        let result = load_from_envelope(deserialized);

        assert_eq!(result, calendar);
    }
}

#[cfg(test)]
mod callback_tests {
    use super::*;

    use super::test_helpers::{
        assert_indexes_match_a_full_rebuild, assert_no_event_indexes,
        build_indexed_test_calendar_with_overrides, build_test_calendar,
    };

    use pretty_assertions_sorted::assert_eq;

    fn store(calendar: Calendar) -> *mut c_void {
        Box::into_raw(Box::new(Arc::new(calendar))).cast::<c_void>()
    }

    /// # Safety
    ///
    /// `value` must come from `store` or `copy` and not yet be freed.
    unsafe fn stored_arc<'a>(value: *mut c_void) -> &'a mut Arc<Calendar> {
        unsafe { &mut *(value as *mut Arc<Calendar>) }
    }

    fn remove_test_event(calendar: &mut Arc<Calendar>) {
        Arc::make_mut(calendar).remove_event(&String::from("EVENT_UID"));
    }

    #[test]
    fn copy_gives_the_new_key_its_own_calendar() {
        let source = store(build_test_calendar());

        let copied = unsafe { copy(null_mut(), null_mut(), source) };

        assert!(!Arc::ptr_eq(unsafe { stored_arc(source) }, unsafe {
            stored_arc(copied)
        }));
        assert_eq!(**unsafe { stored_arc(copied) }, build_test_calendar());

        remove_test_event(unsafe { stored_arc(copied) });

        assert_eq!(**unsafe { stored_arc(source) }, build_test_calendar());

        unsafe {
            free(source);
            free(copied);
        }
    }

    #[test]
    fn copying_a_calendar_with_indexes_disabled_copies_no_event_indexes() {
        let mut calendar = build_indexed_test_calendar_with_overrides();

        calendar.disable_indexes();

        let source = store(calendar);

        let copied = unsafe { copy(null_mut(), null_mut(), source) };

        let copied_calendar = unsafe { stored_arc(copied) };

        assert!(!copied_calendar.indexes_active);
        assert_no_event_indexes(copied_calendar, "COPY");

        Arc::make_mut(copied_calendar)
            .validate_and_rebuild_indexes()
            .unwrap();

        assert_indexes_match_a_full_rebuild(copied_calendar);

        unsafe {
            free(source);
            free(copied);
        }
    }

    #[test]
    fn free_effort_counts_the_events_and_overrides() {
        let calendar = build_indexed_test_calendar_with_overrides();

        let event_count = calendar.events.len();
        let override_count: usize = calendar
            .events
            .values()
            .map(|event| event.overrides.len())
            .sum();

        let stored = store(calendar);

        assert!(override_count > 0);
        assert_eq!(
            unsafe { free_effort(null_mut(), stored) },
            event_count + override_count
        );

        unsafe { free(stored) };
    }

    #[test]
    fn free_keeps_the_calendar_alive_while_a_query_holds_it() {
        let stored = store(build_test_calendar());

        let held_by_query = Arc::clone(unsafe { stored_arc(stored) });

        unsafe { free(stored) };

        assert_eq!(Arc::strong_count(&held_by_query), 1);
        assert_eq!(*held_by_query, build_test_calendar());
    }

    #[test]
    fn write_while_a_query_holds_the_calendar_leaves_the_query_view_unchanged() {
        let stored = store(build_test_calendar());

        let held_by_query = Arc::clone(unsafe { stored_arc(stored) });

        remove_test_event(unsafe { stored_arc(stored) });

        assert!(!Arc::ptr_eq(unsafe { stored_arc(stored) }, &held_by_query));
        assert!(unsafe { stored_arc(stored) }.events.is_empty());
        assert_eq!(*held_by_query, build_test_calendar());

        unsafe { free(stored) };
    }
}
