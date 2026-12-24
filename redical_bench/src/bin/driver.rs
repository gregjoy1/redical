//! Run benchmark scenarios against a redis-server that holds seeded data.
//!
//! Usage: `driver --manifest path.manifest.json [--port 6500] [--scenario name|all]
//! [--iterations N | --duration SECONDS] [--seed N] [--clients N] [--out path.json]`

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::json;

use redical_bench::args::Args;
use redical_bench::driver::{Budget, Driver, ScenarioResult, Settings, SCENARIOS};
use redical_bench::manifest::Manifest;
use redical_bench::DEFAULT_SEED;

const DEFAULT_ITERATIONS: usize = 300;

fn print_table(results: &[ScenarioResult]) {
    println!(
        "{:<20} {:<18} {:>7} {:>10} {:>10} {:>10} {:>10} {:>9} {:>14}",
        "scenario",
        "command",
        "n",
        "p50_us",
        "p90_us",
        "p99_us",
        "max_us",
        "ops/s",
        "server_us/call"
    );

    for result in results {
        for (label, summary) in &result.commands {
            let server_name = server_command_name(label);
            let server = result
                .server
                .get(server_name)
                .map_or(String::from("-"), |stat| {
                    format!("{:.1}", stat.usec_per_call)
                });

            println!(
                "{:<20} {:<18} {:>7} {:>10.1} {:>10.1} {:>10.1} {:>10.1} {:>9} {:>14}",
                result.name,
                label,
                summary.overall.count,
                summary.overall.p50_us,
                summary.overall.p90_us,
                summary.overall.p99_us,
                summary.overall.max_us,
                summary.throughput_per_sec,
                server
            );
        }
    }
}

/// The `INFO commandstats` name for a driver command label.
fn server_command_name(label: &str) -> &'static str {
    match label {
        "q_week" | "q_month_cats" | "q_year_deep_offset" | "q_geo" | "q_distinct" => {
            "rdcl.evi_query"
        }
        "eq_week" | "eq_month_cats" => "rdcl.evt_query",
        "evt_get" => "rdcl.evt_get",
        "evo_list" => "rdcl.evo_list",
        "cal_get" => "rdcl.cal_get",
        "evo_set" => "rdcl.evo_set",
        "evt_set" => "rdcl.evt_set",
        "evo_del" => "rdcl.evo_del",
        "evt_del" => "rdcl.evt_del",
        "evo_prune" => "rdcl.evo_prune",
        "evt_prune" => "rdcl.evt_prune",
        "cal_idx_rebuild" => "rdcl.cal_idx_rebuild",
        "memory_usage" => "memory|usage",
        "save" => "save",
        "debug_reload" => "debug",
        "ping" => "ping",
        _ => "",
    }
}

fn run() -> Result<(), String> {
    let args = Args::parse(
        std::env::args().skip(1),
        &[
            "manifest",
            "port",
            "scenario",
            "iterations",
            "duration",
            "seed",
            "clients",
            "out",
        ],
    )?;

    let manifest_path = PathBuf::from(args.get("manifest").ok_or("--manifest is required")?);
    let manifest: Manifest = serde_json::from_str(
        &std::fs::read_to_string(&manifest_path)
            .map_err(|error| format!("{}: {error}", manifest_path.display()))?,
    )
    .map_err(|error| error.to_string())?;

    let budget = match (
        args.parsed::<usize>("iterations")?,
        args.parsed::<f64>("duration")?,
    ) {
        (Some(_), Some(_)) => return Err("use --iterations or --duration, not both".into()),
        (_, Some(seconds)) => Budget::Duration(Duration::from_secs_f64(seconds)),
        (iterations, None) => Budget::Iterations(iterations.unwrap_or(DEFAULT_ITERATIONS)),
    };

    let settings = Settings {
        port: args.parsed("port")?.unwrap_or(6500),
        seed: args.parsed("seed")?.unwrap_or(DEFAULT_SEED),
        budget,
        mixed_clients: args.parsed("clients")?.unwrap_or(4),
    };

    let scenario = args.get("scenario").unwrap_or("all");
    let scenarios: Vec<&str> = if scenario == "all" {
        SCENARIOS.to_vec()
    } else {
        scenario.split(',').collect()
    };

    for name in &scenarios {
        if !SCENARIOS.contains(name) {
            return Err(format!("unknown scenario: {name} (known: {SCENARIOS:?})"));
        }
    }

    let mut driver = Driver::new(&manifest, &settings)?;
    let mut results = vec![];

    for name in scenarios {
        eprintln!("driver: running {name}");

        results.push(driver.run(name)?);
    }

    print_table(&results);

    let out = PathBuf::from(
        args.get("out")
            .map(String::from)
            .unwrap_or_else(|| format!("target/bench/{}-{scenario}.json", manifest.tier)),
    );

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }

    let report = json!({
        "tier": manifest.tier,
        "seed": settings.seed,
        "port": settings.port,
        "budget": format!("{:?}", settings.budget),
        "scenarios": results,
    });

    std::fs::write(
        &out,
        serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;

    eprintln!("driver: wrote {}", out.display());

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("driver: {error}");

            ExitCode::FAILURE
        }
    }
}
