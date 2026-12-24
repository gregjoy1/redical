# Benchmarks

The `redical_bench` crate measures how fast RediCal serves commands on production-shaped data. It has two programs:

- The **seeder** generates Calendars, Events, and Overrides as Redis commands.
- The **driver** sends load to a running `redis-server` and records latency.

## What you need

- `redis-server` and `redis-cli` on your `PATH`.
- About 2 GB of free memory for the `10x` tier.
- `samply` for profiling (optional). Install it with `cargo install samply`.

## Run a benchmark

1. Seed the data:

   ```bash
   make bench-seed TIER=1x
   ```

   This builds the module and the bench crate, writes the data to `target/bench/`, starts `redis-server` on port 6500, loads the data, and saves it. It prints how long each step took.

2. Run the scenarios:

   ```bash
   make bench TIER=1x SCENARIO=all
   ```

   The driver prints a table and writes `target/bench/1x-all.json`. If `redis-server` is not running, the target starts it and loads the saved data.

3. Stop the server when you finish:

   ```bash
   make bench-stop
   ```

## Settings

| Variable | Default | Meaning |
| --- | --- | --- |
| `TIER` | `1x` | Data size. See [Tiers](#tiers). |
| `SCENARIO` | `all` | One scenario, a comma-separated list, or `all`. |
| `BENCH_PORT` | `6500` | Port for the bench `redis-server`. Use a different port to run two tiers at once. |
| `BENCH_SEED` | `20260601` | Seed for the data and the driver. The same seed gives the same data. |
| `BENCH_ARGS` | empty | Extra driver options, such as `--iterations 1000`, `--duration 30`, or `--clients 8`. |

Each scenario runs 300 commands by default. `--duration` sets seconds per scenario instead.

## Tiers

All tiers use a fixed "now" of 2026-06-01.

| Tier | Data |
| --- | --- |
| `1x` | 19 Calendars, about 6k Events and 19k Overrides. One Calendar holds 17k of the Overrides. |
| `10x`, `100x` | The same 19 Calendars, with 10 or 100 times the Events and Overrides in each. |
| `calendars-Nx` | The 1x Calendars, repeated N times. Use it to test memory and RDB size. |
| `torture` | One Calendar with 25k long-running weekly Events. Three Events have 24k Overrides each. |

The seeder writes a stats file, such as `target/bench/1x.stats.json`. Check it to see how close the data is to the target distributions.

## Scenarios

`all` runs the scenarios in this order. Later scenarios see the changes earlier ones made.

| Group | Scenarios |
| --- | --- |
| Event Instance Queries | `q_week`, `q_month_cats`, `q_year_deep_offset`, `q_geo`, `q_distinct` |
| Event Queries | `eq_week`, `eq_month_cats` |
| Point reads | `evt_get`, `evo_list`, `cal_get` |
| Writes that add data | `evo_set`, `evt_set` |
| Memory and persistence | `memory`, `idx_rebuild`, `save`, `reload` |
| Mixed load | `mixed`, `hot_key` |
| Deletes | `evo_del`, `evo_prune`, `evt_del`, `evt_prune` |

The delete scenarios remove sampled Events and Overrides, so `all` runs them last. Run `make bench-seed` again to get clean data.

The `mixed` scenario runs 4 clients by default. Each client sends 90% reads and 10% writes.

### Judge changes by `hot_key`

`hot_key` matches production traffic. In production, large Calendars are hot: writes arrive faster than reads, and queries run on the same key at the same time. A long command on the main thread makes every Redis client wait.

The scenario sends all its load to the Calendar with the most Events. Its clients send 65% writes (`EVO_SET`, `EVT_SET`) and 35% queries. A probe client sends `PING` every millisecond. The `ping` latency is how long any other client waits. The JSON also counts slowlog entries over 50, 100, and 250ms.

Run it on the `10x` tier, before and after your change:

```bash
make bench TIER=10x SCENARIO=hot_key BENCH_ARGS="--duration 30"
```

A change can look fine on `mixed`, which is read-heavy, and still stall writes on `hot_key`. For example, sharing the Calendar with queries (#80) still stalled each write for about 70ms until Events and index terms were shared too (#81).

## Read the results

For each command, the JSON file has:

- `p50_us`, `p90_us`, `p99_us`, `max_us`, and `mean_us`: client-side latency in microseconds. It includes the network round trip.
- `by_calendar_size`: the same figures for small, medium, and large Calendars.
- `server`: `INFO commandstats` for the scenario. `usec_per_call` excludes the network.

`RDCL.EVI_QUERY` and `RDCL.EVT_QUERY` run on a background thread. So their `usec_per_call` does not count all of the query time. Use the client-side figures for them.

## Profile a scenario

1. Seed the data with `make bench-seed TIER=1x`.
2. Run `make bench-profile TIER=1x SCENARIO=q_week`.
3. Open the profile with `samply load target/bench/profile-1x-q_week.json.gz`.

The bench builds use the `bench-release` profile. It is the release profile with debug symbols, so the profile shows function names.

If `samply` is not installed, `make bench-profile` prints the commands to run by hand.
