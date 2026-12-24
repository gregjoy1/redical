//! Run load scenarios against a redis-server with the RediCal module loaded.

mod recorder;
mod requests;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use crate::manifest::Manifest;
use crate::rng::Rng;

pub use recorder::{parse_commandstats, CommandSummary, Recorder, ServerCommandStat};
use requests::{size_bucket, Request, Requests};

/// Scenarios in the order `all` runs them. Writes that only add data come after reads.
/// Destructive scenarios come last, because they delete sampled Events and Overrides.
pub const SCENARIOS: [&str; 22] = [
    "q_week",
    "q_month_cats",
    "q_year_deep_offset",
    "q_geo",
    "q_distinct",
    "eq_week",
    "eq_month_cats",
    "evt_get",
    "evo_list",
    "cal_get",
    "evo_set",
    "evt_set",
    "memory",
    "idx_rebuild",
    "save",
    "reload",
    "mixed",
    "hot_key",
    "evo_del",
    "evo_prune",
    "evt_del",
    "evt_prune",
];

#[derive(Debug, Clone)]
pub enum Budget {
    Iterations(usize),
    Duration(Duration),
}

impl Budget {
    fn allows(&self, done: usize, started: Instant) -> bool {
        match self {
            Budget::Iterations(iterations) => done < *iterations,
            Budget::Duration(duration) => started.elapsed() < *duration,
        }
    }
}

pub struct Settings {
    pub port: u16,
    pub seed: u64,
    pub budget: Budget,
    pub mixed_clients: usize,
}

#[derive(Debug, Serialize)]
pub struct ScenarioResult {
    pub name: String,
    pub wall_seconds: f64,
    pub commands: BTreeMap<String, CommandSummary>,
    /// `INFO commandstats` for this scenario only (stats are reset before it runs).
    pub server: BTreeMap<String, ServerCommandStat>,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub extra: Value,
}

fn connect(port: u16) -> Result<redis::Connection, String> {
    redis::Client::open(format!("redis://127.0.0.1:{port}/"))
        .and_then(|client| client.get_connection())
        .map_err(|error| format!("connect to port {port}: {error}"))
}

fn execute(connection: &mut redis::Connection, args: &[String]) -> (Duration, Option<String>) {
    let mut command = redis::cmd(&args[0]);

    for arg in &args[1..] {
        command.arg(arg);
    }

    let started = Instant::now();
    let result = command.query::<redis::Value>(connection);
    let elapsed = started.elapsed();

    (elapsed, result.err().map(|error| error.to_string()))
}

fn send(connection: &mut redis::Connection, recorder: &mut Recorder, request: &Request) {
    let (elapsed, error) = execute(connection, &request.args);

    recorder.record(request.label, request.bucket, elapsed, error);
}

fn query_string(connection: &mut redis::Connection, args: &[&str]) -> Result<String, String> {
    let mut command = redis::cmd(args[0]);

    for arg in &args[1..] {
        command.arg(*arg);
    }

    command
        .query::<String>(connection)
        .map_err(|error| error.to_string())
}

fn info_field(info: &str, field: &str) -> Option<String> {
    info.lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .map(|value| value.trim().to_string())
}

pub struct Driver<'a> {
    manifest: &'a Manifest,
    settings: &'a Settings,
    connection: redis::Connection,
    rng: Rng,
}

impl<'a> Driver<'a> {
    pub fn new(manifest: &'a Manifest, settings: &'a Settings) -> Result<Self, String> {
        Ok(Driver {
            manifest,
            settings,
            connection: connect(settings.port)?,
            rng: Rng::new(settings.seed),
        })
    }

    pub fn run(&mut self, scenario: &str) -> Result<ScenarioResult, String> {
        query_string(&mut self.connection, &["CONFIG", "RESETSTAT"])?;

        let started = Instant::now();
        let mut recorder = Recorder::default();
        let mut requests = Requests::new(self.manifest, 0);

        let extra = match scenario {
            "memory" => self.memory(&mut recorder)?,
            "idx_rebuild" => self.idx_rebuild(&mut recorder)?,
            "save" => self.save(&mut recorder)?,
            "reload" => self.reload(&mut recorder)?,
            "mixed" => self.mixed(&mut recorder)?,
            "hot_key" => self.hot_key(&mut recorder)?,
            _ => {
                self.isolated(scenario, &mut requests, &mut recorder)?;

                Value::Null
            }
        };

        let wall = started.elapsed();

        let info = query_string(&mut self.connection, &["INFO", "commandstats"])?;
        let server = parse_commandstats(&info)
            .into_iter()
            .filter(|(name, _)| !matches!(name.as_str(), "info" | "config|resetstat" | "config"))
            .collect();

        Ok(ScenarioResult {
            name: scenario.to_string(),
            wall_seconds: (wall.as_secs_f64() * 1_000.0).round() / 1_000.0,
            commands: recorder.summaries(wall),
            server,
            extra,
        })
    }

    fn isolated(
        &mut self,
        scenario: &str,
        requests: &mut Requests,
        recorder: &mut Recorder,
    ) -> Result<(), String> {
        let started = Instant::now();
        let mut done = 0;

        while self.settings.budget.allows(done, started) {
            let rng = &mut self.rng;

            let request = match scenario {
                "q_week" => Some(requests.q_week(rng)),
                "q_month_cats" => Some(requests.q_month_cats(rng)),
                "q_year_deep_offset" => Some(requests.q_year_deep_offset(rng)),
                "q_geo" => Some(requests.q_geo(rng)),
                "q_distinct" => Some(requests.q_distinct(rng)),
                "eq_week" => Some(requests.eq_week(rng)),
                "eq_month_cats" => Some(requests.eq_month_cats(rng)),
                "evt_get" => Some(requests.evt_get(rng)),
                "evo_list" => Some(requests.evo_list(rng)),
                "cal_get" => Some(requests.cal_get(rng)),
                "evo_set" => Some(requests.evo_set(rng)),
                "evt_set" => Some(requests.evt_set(rng)),
                "evo_del" => requests.evo_del(rng),
                "evo_prune" => requests.evo_prune(rng),
                "evt_del" => requests.evt_del(rng),
                "evt_prune" => requests.evt_prune(),
                _ => return Err(format!("unknown scenario: {scenario}")),
            };

            // Destructive scenarios stop when they run out of sampled targets.
            let Some(request) = request else {
                break;
            };

            send(&mut self.connection, recorder, &request);

            done += 1;
        }

        Ok(())
    }

    fn memory(&mut self, recorder: &mut Recorder) -> Result<Value, String> {
        let mut calendars = vec![];

        for calendar in &self.manifest.calendars {
            let started = Instant::now();
            let bytes = redis::cmd("MEMORY")
                .arg("USAGE")
                .arg(&calendar.key)
                .query::<Option<u64>>(&mut self.connection);
            let elapsed = started.elapsed();

            recorder.record(
                "memory_usage",
                size_bucket(calendar),
                elapsed,
                bytes.as_ref().err().map(|error| error.to_string()),
            );

            calendars.push(json!({
                "key": calendar.key,
                "events": calendar.event_count,
                "overrides": calendar.override_count,
                "memory_usage_bytes": bytes.ok().flatten(),
            }));
        }

        let info = query_string(&mut self.connection, &["INFO", "memory"])?;

        Ok(json!({
            "calendars": calendars,
            "used_memory": info_field(&info, "used_memory"),
            "used_memory_human": info_field(&info, "used_memory_human"),
            "used_memory_rss_human": info_field(&info, "used_memory_rss_human"),
        }))
    }

    fn idx_rebuild(&mut self, recorder: &mut Recorder) -> Result<Value, String> {
        let mut calendars = vec![];

        for calendar in &self.manifest.calendars {
            let args = vec![String::from("RDCL.CAL_IDX_REBUILD"), calendar.key.clone()];
            let (elapsed, error) = execute(&mut self.connection, &args);

            recorder.record("cal_idx_rebuild", size_bucket(calendar), elapsed, error);

            calendars.push(json!({
                "key": calendar.key,
                "events": calendar.event_count,
                "overrides": calendar.override_count,
                "ms": (elapsed.as_secs_f64() * 1_000_000.0).round() / 1_000.0,
            }));
        }

        Ok(json!({ "calendars": calendars }))
    }

    fn timed_repeats(
        &mut self,
        recorder: &mut Recorder,
        label: &str,
        args: &[&str],
        repeats: usize,
    ) {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();

        for _ in 0..repeats {
            let (elapsed, error) = execute(&mut self.connection, &args);

            recorder.record(label, "all", elapsed, error);
        }
    }

    fn rdb_size(&mut self) -> Option<u64> {
        let dir: Vec<String> = redis::cmd("CONFIG")
            .arg("GET")
            .arg("dir")
            .query(&mut self.connection)
            .ok()?;
        let file: Vec<String> = redis::cmd("CONFIG")
            .arg("GET")
            .arg("dbfilename")
            .query(&mut self.connection)
            .ok()?;

        let path = std::path::Path::new(dir.get(1)?).join(file.get(1)?);

        std::fs::metadata(path).ok().map(|metadata| metadata.len())
    }

    fn save(&mut self, recorder: &mut Recorder) -> Result<Value, String> {
        self.timed_repeats(recorder, "save", &["SAVE"], 3);

        Ok(json!({ "rdb_bytes": self.rdb_size() }))
    }

    fn reload(&mut self, recorder: &mut Recorder) -> Result<Value, String> {
        let before = query_string(&mut self.connection, &["INFO", "memory"])?;

        self.timed_repeats(recorder, "debug_reload", &["DEBUG", "RELOAD"], 2);

        let after = query_string(&mut self.connection, &["INFO", "memory"])?;

        Ok(json!({
            "used_memory_before": info_field(&before, "used_memory_human"),
            "used_memory_after": info_field(&after, "used_memory_human"),
            "note": "DEBUG RELOAD saves then loads the RDB; the time covers both. Needs enable-debug-command.",
        }))
    }

    fn mixed(&mut self, recorder: &mut Recorder) -> Result<Value, String> {
        let clients = self.settings.mixed_clients.max(1);
        let manifest = self.manifest;
        let settings = self.settings;
        let seeds: Vec<u64> = (0..clients).map(|_| self.rng.next_u64()).collect();

        let results: Vec<Result<Recorder, String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = seeds
                .iter()
                .enumerate()
                .map(|(client, seed)| {
                    scope.spawn(move || mixed_client(manifest, settings, client as u64 + 1, *seed))
                })
                .collect();

            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|_| Err("client panicked".into()))
                })
                .collect()
        });

        for result in results {
            recorder.merge(&result?);
        }

        Ok(json!({
            "clients": clients,
            "total_commands": recorder.total_count(),
        }))
    }
    /// Write-heavy load on the largest Calendar, with a probe client that measures how long
    /// any other client waits while the main thread is busy.
    fn hot_key(&mut self, recorder: &mut Recorder) -> Result<Value, String> {
        let clients = self.settings.mixed_clients.max(1);
        let manifest = self.manifest;
        let settings = self.settings;
        let seeds: Vec<u64> = (0..clients).map(|_| self.rng.next_u64()).collect();

        // Start far above the LAST-MODIFIED values other scenarios write.
        let sequence = Arc::new(AtomicU64::new(HOT_KEY_FIRST_SEQUENCE));
        let stop_probe = AtomicBool::new(false);

        let hot_key = Requests::hot_key(manifest, 0, Arc::clone(&sequence))
            .hot_calendar_key()
            .map(String::from);

        query_string(
            &mut self.connection,
            &["CONFIG", "SET", "slowlog-log-slower-than", "10000"],
        )?;
        query_string(
            &mut self.connection,
            &["CONFIG", "SET", "slowlog-max-len", "100000"],
        )?;
        query_string(&mut self.connection, &["SLOWLOG", "RESET"])?;

        let (client_results, probe_result) = std::thread::scope(|scope| {
            let probe = scope.spawn(|| probe_client(settings.port, &stop_probe));

            let handles: Vec<_> = seeds
                .iter()
                .enumerate()
                .map(|(client, seed)| {
                    let sequence = Arc::clone(&sequence);

                    scope.spawn(move || {
                        hot_key_client(manifest, settings, client as u64 + 1, *seed, sequence)
                    })
                })
                .collect();

            let client_results: Vec<Result<Recorder, String>> = handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|_| Err("client panicked".into()))
                })
                .collect();

            stop_probe.store(true, Ordering::Relaxed);

            let probe_result = probe
                .join()
                .unwrap_or_else(|_| Err("probe panicked".into()));

            (client_results, probe_result)
        });

        for result in client_results {
            recorder.merge(&result?);
        }

        recorder.merge(&probe_result?);

        let slowlog = redis::cmd("SLOWLOG")
            .arg("GET")
            .arg("-1")
            .query::<Vec<redis::Value>>(&mut self.connection)
            .map_err(|error| format!("SLOWLOG GET: {error}"))?;

        Ok(json!({
            "clients": clients,
            "hot_key": hot_key,
            "total_commands": recorder.total_count(),
            "slowlog": summarise_slowlog(&slowlog),
        }))
    }
}

const HOT_KEY_FIRST_SEQUENCE: u64 = 100_000_000;

#[derive(Debug, Default, Serialize)]
struct SlowlogSummary {
    entries: usize,
    over_50ms: usize,
    over_100ms: usize,
    over_250ms: usize,
    max_us: u64,
    total_us: u64,
}

fn redis_int(value: &redis::Value) -> Option<u64> {
    match value {
        redis::Value::Int(number) => u64::try_from(*number).ok(),
        _ => None,
    }
}

fn redis_text(value: &redis::Value) -> Option<String> {
    match value {
        redis::Value::BulkString(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        redis::Value::SimpleString(text) => Some(text.clone()),
        _ => None,
    }
}

/// Group `SLOWLOG GET` entries by command. Each entry is `[id, time, duration_us, args, ...]`.
fn summarise_slowlog(entries: &[redis::Value]) -> BTreeMap<String, SlowlogSummary> {
    let mut summaries = BTreeMap::<String, SlowlogSummary>::new();

    for entry in entries {
        let redis::Value::Array(fields) = entry else {
            continue;
        };

        let Some(duration_us) = fields.get(2).and_then(redis_int) else {
            continue;
        };

        let command = match fields.get(3) {
            Some(redis::Value::Array(args)) => args.first().and_then(redis_text),
            _ => None,
        }
        .unwrap_or_default()
        .to_lowercase();

        let summary = summaries.entry(command).or_default();

        summary.entries += 1;
        summary.over_50ms += usize::from(duration_us > 50_000);
        summary.over_100ms += usize::from(duration_us > 100_000);
        summary.over_250ms += usize::from(duration_us > 250_000);
        summary.max_us = summary.max_us.max(duration_us);
        summary.total_us += duration_us;
    }

    summaries
}

/// Send `PING` every millisecond until `stop` is set. A slow `PING` means the main thread was
/// busy, so every other client waited that long too.
fn probe_client(port: u16, stop: &AtomicBool) -> Result<Recorder, String> {
    let mut connection = connect(port)?;
    let mut recorder = Recorder::default();
    let args = vec![String::from("PING")];

    while !stop.load(Ordering::Relaxed) {
        let (elapsed, error) = execute(&mut connection, &args);

        recorder.record("ping", "all", elapsed, error);

        std::thread::sleep(Duration::from_millis(1));
    }

    Ok(recorder)
}

/// One hot-key client: 65% writes, 35% queries, all on the largest Calendar.
fn hot_key_client(
    manifest: &Manifest,
    settings: &Settings,
    client_id: u64,
    seed: u64,
    sequence: Arc<AtomicU64>,
) -> Result<Recorder, String> {
    #[derive(Clone, Copy)]
    enum Kind {
        QWeek,
        QMonthCats,
        EqWeek,
        EvoSet,
        EvtSet,
    }

    let mut connection = connect(settings.port)?;
    let mut rng = Rng::new(seed);
    let mut requests = Requests::hot_key(manifest, client_id, sequence);
    let mut recorder = Recorder::default();

    let weights = [
        (Kind::QWeek, 20.0),
        (Kind::QMonthCats, 5.0),
        (Kind::EqWeek, 10.0),
        (Kind::EvoSet, 45.0),
        (Kind::EvtSet, 20.0),
    ];

    let budget = settings.budget.clone();
    let started = Instant::now();
    let mut done = 0;

    while budget.allows(done, started) {
        let request = match rng.weighted(&weights) {
            Kind::QWeek => requests.q_week(&mut rng),
            Kind::QMonthCats => requests.q_month_cats(&mut rng),
            Kind::EqWeek => requests.eq_week(&mut rng),
            Kind::EvoSet => requests.evo_set(&mut rng),
            Kind::EvtSet => requests.evt_set(&mut rng),
        };

        send(&mut connection, &mut recorder, &request);

        done += 1;
    }

    Ok(recorder)
}

/// One mixed-load client: 90% reads, 10% writes, weighted like production traffic.
fn mixed_client(
    manifest: &Manifest,
    settings: &Settings,
    client_id: u64,
    seed: u64,
) -> Result<Recorder, String> {
    #[derive(Clone, Copy)]
    enum Kind {
        QWeek,
        QMonthCats,
        QYearDeepOffset,
        QGeo,
        QDistinct,
        EvtQuery,
        PointRead,
        EvoSet,
        EvtSet,
        Delete,
    }

    let mut connection = connect(settings.port)?;
    let mut rng = Rng::new(seed);
    let mut requests = Requests::new(manifest, client_id);
    let mut recorder = Recorder::default();

    let weights = [
        (Kind::QWeek, 36.0),
        (Kind::QMonthCats, 13.5),
        (Kind::QYearDeepOffset, 9.0),
        (Kind::QGeo, 9.0),
        (Kind::QDistinct, 4.5),
        (Kind::EvtQuery, 9.0),
        (Kind::PointRead, 9.0),
        (Kind::EvoSet, 8.0),
        (Kind::EvtSet, 1.5),
        (Kind::Delete, 0.5),
    ];

    // Each client runs the full budget, so the mix sends `clients` times as many commands.
    let budget = settings.budget.clone();
    let started = Instant::now();
    let mut done = 0;

    while budget.allows(done, started) {
        let request = match rng.weighted(&weights) {
            Kind::QWeek => Some(requests.q_week(&mut rng)),
            Kind::QMonthCats => Some(requests.q_month_cats(&mut rng)),
            Kind::QYearDeepOffset => Some(requests.q_year_deep_offset(&mut rng)),
            Kind::QGeo => Some(requests.q_geo(&mut rng)),
            Kind::QDistinct => Some(requests.q_distinct(&mut rng)),
            Kind::EvtQuery if rng.chance(0.5) => Some(requests.eq_week(&mut rng)),
            Kind::EvtQuery => Some(requests.eq_month_cats(&mut rng)),
            Kind::PointRead => Some(requests.point_read(&mut rng)),
            Kind::EvoSet => Some(requests.evo_set(&mut rng)),
            Kind::EvtSet => Some(requests.evt_set(&mut rng)),
            Kind::Delete => requests.mixed_delete(&mut rng),
        };

        if let Some(request) = request {
            send(&mut connection, &mut recorder, &request);
        }

        done += 1;
    }

    Ok(recorder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fields_from_info_output() {
        let info = "# Memory\r\nused_memory:1024\r\nused_memory_human:1.00K\r\n";

        assert_eq!(info_field(info, "used_memory"), Some(String::from("1024")));
        assert_eq!(
            info_field(info, "used_memory_human"),
            Some(String::from("1.00K"))
        );
    }

    fn slowlog_entry(duration_us: i64, command: &str) -> redis::Value {
        redis::Value::Array(vec![
            redis::Value::Int(1),
            redis::Value::Int(1_700_000_000),
            redis::Value::Int(duration_us),
            redis::Value::Array(vec![redis::Value::BulkString(command.as_bytes().to_vec())]),
        ])
    }

    #[test]
    fn summarises_slowlog_entries_by_command() {
        let entries = [
            slowlog_entry(12_000, "RDCL.EVO_SET"),
            slowlog_entry(300_000, "RDCL.EVO_SET"),
            slowlog_entry(60_000, "RDCL.EVI_QUERY"),
        ];

        let summaries = summarise_slowlog(&entries);
        let evo_set = &summaries["rdcl.evo_set"];

        assert_eq!(evo_set.entries, 2);
        assert_eq!(evo_set.over_50ms, 1);
        assert_eq!(evo_set.over_250ms, 1);
        assert_eq!(evo_set.max_us, 300_000);
        assert_eq!(evo_set.total_us, 312_000);
        assert_eq!(summaries["rdcl.evi_query"].over_50ms, 1);
    }

    #[test]
    fn iteration_budget_stops_at_the_limit() {
        let budget = Budget::Iterations(3);
        let started = Instant::now();

        assert!(budget.allows(2, started));
        assert!(!budget.allows(3, started));
    }
}
