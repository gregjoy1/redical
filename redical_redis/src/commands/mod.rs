use std::thread;

use redical_core::ReplacedIndexes;

mod rdcl_cal_get;
mod rdcl_cal_idx_disable;
mod rdcl_cal_idx_rebuild;
mod rdcl_cal_set;
mod rdcl_evi_query;

mod rdcl_evi_list;

mod rdcl_evo_del;
mod rdcl_evo_get;
mod rdcl_evo_list;
mod rdcl_evo_prune;
mod rdcl_evo_set;

mod rdcl_evt_del;
mod rdcl_evt_get;
mod rdcl_evt_list;
mod rdcl_evt_prune;
mod rdcl_evt_query;
mod rdcl_evt_set;

pub use rdcl_cal_get::redical_calendar_get;
pub use rdcl_cal_idx_disable::redical_calendar_idx_disable;
pub use rdcl_cal_idx_rebuild::redical_calendar_idx_rebuild;
pub use rdcl_cal_set::redical_calendar_set;
pub use rdcl_evi_query::redical_event_instance_query;

pub use rdcl_evi_list::redical_event_instance_list;

pub use rdcl_evo_del::redical_event_override_del;
pub use rdcl_evo_get::redical_event_override_get;
pub use rdcl_evo_list::redical_event_override_list;
pub use rdcl_evo_prune::redical_event_override_prune;
pub use rdcl_evo_set::redical_event_override_set;

pub use rdcl_evt_del::redical_event_del;
pub use rdcl_evt_get::redical_event_get;
pub use rdcl_evt_list::redical_event_list;
pub use rdcl_evt_prune::redical_event_prune;
pub use rdcl_evt_query::redical_event_query;
pub use rdcl_evt_set::redical_event_set;

// Dropping a large Calendar's indexes blocks Redis for about 100ms. Rebuilds and disables are
// rare, so one short-lived thread per command costs little and needs no pool. The thread only
// frees memory: it makes no Redis API calls, and the module's allocator (RedisModule_Alloc) is
// thread-safe. If the thread cannot start, `spawn` drops the closure here, which frees the indexes
// on this thread.
fn drop_in_background(replaced: ReplacedIndexes) {
    let _ = thread::Builder::new()
        .name(String::from("rdcl-idx-drop"))
        .spawn(move || drop(replaced));
}

/// Reports what happened when a write command tried to store an Event or Override.
#[derive(Debug, PartialEq)]
enum StoreOutcome {
    /// The write went ahead.
    Stored,
    /// The stored copy has a later LAST-MODIFIED, shown here, so the Calendar is unchanged.
    Superseded(String),
}
