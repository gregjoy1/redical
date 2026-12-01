# Redical performance report, December 2026

This report ranks the main performance bottlenecks in Redical. It covers queries, writes, persistence and memory. Each finding has a local issue under `.scratch/perf/issues/`. None of the fixes is applied yet.

## Targets and where Redical stands at 10x

Redis runs commands on one thread. A slow command blocks every client. So time held on the main thread matters most.

| Target at 10x | Today | Fixes that close the gap |
|---|---|---|
| Query p99 under 5ms | q_week 298ms, q_distinct 278ms on large Calendars | 1, 3, 7, 8 |
| Write p99 under 2ms | Met at 10x, except `EVT_PRUNE` (p99 172–205ms). The torture Calendar: `EVO_SET` 99ms, `EVT_SET` 533ms | 3, 4, 5, 12 |
| No command over 50ms on the main thread | Query clone 230ms, `CAL_IDX_REBUILD` 611–725ms, `DEL` 235ms, `MEMORY USAGE` 65ms | 1, 9, 16 |
| RDB load under 5s | 2.3s on the same build, 20.9s after any deploy | 2, 6, 11 |
| Memory at most 10x RDB size | 18x (1.46GB for an 81MB RDB) | 10 |

## Ranked findings

The rank weighs main-thread time saved at 10x against effort. Effort is S, M or L.

| Rank | Finding | Area | Gain | Effort | Risk | Issue |
|---|---|---|---|---|---|---|
| 1 | Queries clone the whole Calendar on the main thread | Queries | q_week p99 298ms → 10ms; ends 230ms stalls | M | Medium | 01 |
| 2 | Fast RDB load only works on the build that saved | Persistence | Load after deploy 20.9s → 2.3s | S | Medium | 02 |
| 3 | The occurrence iterator clones the Overrides map | Queries, writes | 15–20% of queries; `EVT_PRUNE` p99 200ms → 17ms | S | Low | 03 |
| 4 | Override writes clone the whole Event | Writes | Torture `EVO_SET` 99ms → 0.8ms | M | Low–medium | 04 |
| 5 | Index rebuild is quadratic in Overrides | Writes, persistence | Torture `EVT_SET` 533ms → 5ms | S + M | Low | 05 |
| 6 | The parser formats an error string on every backtrack | Parsing | Logical load 820ms → 360ms; faster `EVT_SET` | S | Low | 06 |
| 7 | Queries visit every Event in the Calendar | Queries | 2–4x on unfiltered queries | M | Medium | 07 |
| 8 | Deep offsets build every skipped Event Instance | Queries | About 30% on deep offsets | S–M | Low | 08 |
| 9 | Index rebuild and key deletion block for over 50ms | Persistence | Rebuild 725ms → 216ms | S (L for under 50ms) | Low | 09 |
| 10 | Memory is 18x the RDB size | Memory | 35–45% less memory | M | Medium | 10 |
| 11 | The RDB load path does unneeded work | Persistence | Load 20% faster | S | Low | 11 |
| 12 | `EVT_DEL` on large Events takes 32–59ms | Writes | 2–3x (estimate) | S | Low | 12 |
| 13 | Every command spawns a thread | All commands | 20–35µs per write | M | Low | 13 |

The fixes interact. For example, fix 1 removes the clone that hides the costs behind fixes 7 and 8. Re-measure with `make bench` after each fix.

## Findings

### 1. Queries clone the whole Calendar on the main thread

- **Location:** `redical_redis/src/commands/rdcl_evi_query.rs:43` and `rdcl_evt_query.rs:43`.
- **Evidence:** at 10x the main thread is 90% busy in `Calendar::clone` during q_week. Worker threads spend 85% of their time dropping the clone. A test patch that queried without the clone cut q_week p99 from 298ms to 9.9ms, and eq_week p99 from 232ms to 4.6ms.
- **Cause:** each query copies the Calendar so it can run on another thread.
- **Fix:** store the Calendar as `Arc<Calendar>` in the key. A query takes a cheap `Arc` clone. Writes use `Arc::make_mut`, which copies only while a query is running. The RDB format stays the same.

### 2. Fast RDB load only works on the build that saved

- **Location:** `redical_redis/src/datatype/mod.rs:25`, `:113`; `redical_redis/build.rs:22`.
- **Evidence:** a forced version mismatch made 10x load take 20.9s instead of 2.3s. The production data took 1.29s instead of 0.25s.
- **Cause:** the fast path checks that the saved `GIT_SHA` equals the running one. Every deploy changes it, so every restart after a deploy re-parses iCal text. A build without `.git` gets an empty SHA, so all such builds wrongly match.
- **Fix:** check an explicit `RAW_FORMAT_VERSION` constant. Add a test that pins the bincode bytes of a fixture, so a layout change forces a version bump. The wire format stays the same (ADR 0001).

### 3. The occurrence iterator clones the Overrides map

- **Location:** `redical_core/src/event_occurrence_iterator.rs:103`, and a per-item clone near `:348`; `redical_core/src/event.rs:780`.
- **Evidence:** the clone is 21% of q_distinct and 54% of `EVT_PRUNE`. Borrowing the map cut `EVT_PRUNE` server time from 12.6–16.4ms to 8.1ms. A further early return for unbounded RRULEs cut it to 1.9ms, with p99 at 17ms.
- **Fix:** give the iterator a lifetime and borrow the map. In `is_last_occurrence_between`, return false at once when an RRULE has neither COUNT nor UNTIL.

### 4. Override writes clone the whole Event

- **Location:** `rdcl_evo_set.rs:64,124,145`; `rdcl_evo_del.rs:41,54`; `rdcl_evo_prune.rs:39,55,213`; `redical_core/src/inverted_index.rs:361`; `redical_core/src/utils.rs:287-297`.
- **Evidence:** on an Event with 24k Overrides, 60% of `EVO_SET` is cloning and dropping the Event, and 36% is the related-to diff. A prototype brought `EVO_SET` from 99ms to 0.8ms, `EVO_DEL` from 85ms to 2ms, and whole-Calendar `EVO_PRUNE` from 650ms to 7ms. Torture seeding fell from 12 minutes to 20 seconds.
- **Fix:** change the Event in place. Diff only the index terms that the changed timestamps touch. In prune, skip Events with no Overrides in range, and remove exceptions in one pass.

### 5. Index rebuild is quadratic in Overrides

- **Location:** `redical_core/src/inverted_index.rs:232-358`, `:371`, `:405`; `rdcl_evt_set.rs:75,94`.
- **Evidence:** 72% of torture `EVT_SET` is spent in `insert_override`, which scans every term once per Override. Computing the base terms once cut `EVT_SET` from 533ms to 117ms. Moving the Overrides instead of cloning them, and reusing indexes when indexed properties don't change, cut it to about 5ms.
- **Fix:** compute base terms once per rebuild (S). Move Overrides and reuse unchanged indexes in `EVT_SET` (M). The same rebuild code also runs in `CAL_IDX_REBUILD` and RDB load.

### 6. The parser formats an error string on every backtrack

- **Location:** `redical_ical/src/lib.rs:14-15,63,77`; `redical_ical/src/grammar.rs:55`.
- **Evidence:** about 40% of logical-load time is `format!` and `String::from` for parse errors. Removing them cut one Calendar's load from 820ms to 360ms. Parsing is 83% of `EVT_SET` at 10x.
- **Fix:** store the error kind and format it only when shown. Use `&'static str` for context. Keep the error text the same.

### 7. Queries visit every Event in the Calendar

- **Location:** `redical_core/src/queries/event_instance_query.rs` (`add_event_to_merged_iterator`); `redical_core/src/utils.rs:384`.
- **Evidence:** this is 88% of q_distinct and 78% of q_geo. RRULE iteration from DTSTART is 23–45% of the time. On large Calendars q_distinct p99 is 278ms; on medium ones it is 9ms.
- **Fix:** keep each Event's first and last Occurrence in memory, outside the RDB. Skip Events whose span misses the query window. For unbounded rules without COUNT, start iterating near `X-FROM`.

### 8. Deep offsets build every skipped Event Instance

- **Location:** `redical_core/src/queries/event_instance_query.rs:332`; `redical_core/src/queries/results.rs:61`.
- **Evidence:** about 30% of q_year_deep_offset builds Event Instances that the offset then throws away. Large-Calendar p99 is 441ms.
- **Fix:** merge on timestamp and UID. Build Event Instances only for rows inside the offset and limit.

### 9. Index rebuild and key deletion block for over 50ms

- **Location:** `rdcl_cal_idx_rebuild.rs`; `redical_redis/src/datatype/mod.rs:74` (`free_effort`).
- **Evidence:** at 10x, `CAL_IDX_REBUILD` takes 611–725ms, `CAL_IDX_DISABLE` 104ms, `DEL` 235ms, `UNLINK` 170ms and `COPY` 296ms. Dropping the old index on another thread and skipping Event indexes that are already built brought the rebuild to 216ms. Rayon brought no real gain.
- **Fix:** apply those two changes. Set `free_effort` so `UNLINK` frees in the background. A rebuild under 50ms needs an incremental or background rebuild. That is size L and out of scope here.

### 10. Memory is 18x the RDB size

- **Evidence:** measured on the largest Calendar at 10x.

| Part | Bytes each | Total |
|---|---|---|
| Override | 2,650 | 450MB |
| Event, without Overrides or indexes | 5,545 | 140MB |
| Calendar index entry | 420 | 192MB |
| Event index entry | 253 | 116MB |

- **Cause:** `EventOccurrenceOverride` is 712 bytes inline. Its related-to set is a `HashSet` with spare capacity. Each index term allocates a `HashMap` and a `HashSet`. The Calendar index fully duplicates the Event index.
- **Fix:** store related-to as a `Vec`, box rarely used fields, use a one-entry form for terms with one Event, share UIDs as `Arc<str>`, and use small vectors for exceptions. Estimated saving is 35–45%.

### 11. The RDB load path does unneeded work

- **Location:** `redical_redis/src/datatype/mod.rs:98`; `redical_redis/src/datatype/rdb_data.rs:209`; `redical_core/src/calendar.rs:147`.
- **Evidence:** the fast path decodes the whole envelope, including the logical dump it never uses. Decoding only the version and raw bytes cut 10x load from 2.32s to 1.86s. The logical path builds Event indexes twice and validates each Event twice.
- **Fix:** decode only what each path needs. Build indexes and validate once.

### 12. `EVT_DEL` on large Events takes 32–59ms

- **Location:** `redical_redis/src/commands/rdcl_evt_del.rs:37-81`.
- **Evidence:** 37% is dropping 24k Overrides, 35% is cloning keys in `InvertedCalendarIndex::remove`, and 25% is the diff clone.
- **Fix:** iterate keys by reference, remove empty terms, and drop the Event on a background thread.

### 13. Every command spawns a thread

- **Location:** `redical_redis/src/utils.rs:13`.
- **Evidence:** the spawn costs 20–35µs per write. `EVO_SET` fell from 72–91µs to 52–55µs without it. Queries spawn two threads, but the cost there is under 1%.
- **Fix:** use one long-lived parser worker thread.

## Bugs found

| Issue | Bug |
|---|---|
| 14 | `clear_indexes` in `redical_core/src/calendar.rs:110` doesn't clear `indexed_location_type`. Disabling indexes doesn't free it, and it keeps stale entries for Events deleted while indexes are off. |
| 15 | `rdb_save` uses rayon. A BGSAVE fork child has no pool threads, so this may stall or run serially. |
| 16 | The new `mem_usage` callback walks the whole Calendar. `MEMORY USAGE` takes 65ms at 10x. It should sample or cache. |

## Needs an RDB format change

These need a migration, so they're outside this work (ADR 0001):

- Stop writing `logical_dump`, or write it only on request. Rendering it is 58% of SAVE time, and it doubles the RDB size.

## Leads that turned out false

- Spawning a thread per query is not a real cost. It is under 1% of query time.
- `event_diff.rs` is not on the write path. Commands diff with `InvertedEventIndex::diff_indexed_terms` instead.
- Point reads (`EVT_GET`, `EVO_LIST`, `CAL_GET`) are fast: p99 under 250µs.
- Before any fix, the only write command over 50ms at 10x was `EVT_PRUNE`.

## Data profile

The seeder copies the shape of the 2026-05-08 production dump. It uses aggregates only, never production values.

- **Size:** 18 Calendars, 6,072 Events and 19,335 Overrides. One Calendar holds 90% of the Overrides.
- **Recurrence:** 48.5% of Events recur. 92% of rules are weekly, and 73% have no end.
- **Indexes:** all are on. RELATED-TO is on every Event, and Overrides add 1–2 unique RELATED-TO values each.
- **Overrides:** 90% only add RELATED-TO.
- **Times:** every time is local with a TZID; 94% use Europe/London.

## Method

1. `make bench-seed` loads a tier: 1x, 10x, 100x, torture or `calendars-Nx`. See [README.md](README.md).
2. `make bench` runs each scenario on its own, then a mixed 90% read and 10% write load.
3. The macOS `sample` tool profiled `redis-server` during single scenarios.
4. Throwaway patches tested each fix hypothesis, and were then reverted.

Four agents ran at the same time on one Mac. Read absolute times as rough and compare relative numbers. The production dump was loaded locally only, and only aggregates were kept.

Baseline driver output lives in [baseline/](baseline/).
