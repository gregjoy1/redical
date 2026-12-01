//! Generate production-shaped Calendars as RESP commands for `redis-cli --pipe`.
//!
//! Usage: `seeder --tier 1x|10x|100x|torture|calendars-Nx [--seed N] --out path.resp`
//!
//! Also writes `path.manifest.json`, which the driver reads.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use redical_bench::args::Args;
use redical_bench::generate::generate_calendar;
use redical_bench::manifest::{CalendarManifest, Manifest};
use redical_bench::resp::write_command;
use redical_bench::schedule::format_utc;
use redical_bench::stats::GenerationStats;
use redical_bench::tier::{calendar_specs, Tier};
use redical_bench::{generate, DEFAULT_SEED};

fn manifest_path(out: &Path) -> PathBuf {
    out.with_extension("manifest.json")
}

fn run() -> Result<(), String> {
    let args = Args::parse(std::env::args().skip(1), &["tier", "seed", "out"])?;

    let tier: Tier = args.parsed("tier")?.ok_or("--tier is required")?;
    let seed: u64 = args.parsed("seed")?.unwrap_or(DEFAULT_SEED);
    let out = PathBuf::from(args.get("out").ok_or("--out is required")?);

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }

    let started = Instant::now();
    let file = File::create(&out).map_err(|error| format!("{}: {error}", out.display()))?;
    let mut writer = BufWriter::with_capacity(1 << 20, file);

    let mut stats = GenerationStats::default();
    let mut calendars = vec![];
    let mut command_count = 0usize;

    let mut write = |args: &[&str]| -> Result<(), String> {
        command_count += 1;

        write_command(&mut writer, args).map_err(|error| error.to_string())
    };

    for (index, spec) in calendar_specs(tier).iter().enumerate() {
        let calendar = generate_calendar(seed, index, spec);

        // Bulk import: build indexes once at the end instead of after every write.
        write(&["DEL", &calendar.key])?;
        write(&["RDCL.CAL_SET", &calendar.key])?;
        write(&["RDCL.CAL_IDX_DISABLE", &calendar.key])?;

        for event in &calendar.events {
            let mut args = vec!["RDCL.EVT_SET", &calendar.key, &event.uid];
            args.extend(event.properties.iter().map(String::as_str));

            write(&args)?;
        }

        for event in &calendar.events {
            for event_override in &event.overrides {
                let mut args = vec![
                    "RDCL.EVO_SET",
                    &calendar.key,
                    &event.uid,
                    &event_override.date,
                ];
                args.extend(event_override.properties.iter().map(String::as_str));

                write(&args)?;
            }
        }

        write(&["RDCL.CAL_IDX_REBUILD", &calendar.key])?;

        stats.add(&calendar);
        calendars.push(CalendarManifest::from_calendar(&calendar));

        eprintln!(
            "seeder: {} events={} overrides={}",
            calendar.key,
            calendar.events.len(),
            calendar.override_count()
        );
    }

    writer.flush().map_err(|error| error.to_string())?;

    let manifest = Manifest {
        tier: tier.to_string(),
        seed,
        now: format_utc(generate::NOW),
        calendars,
        stats: stats.to_json(),
    };

    let manifest_file = manifest_path(&out);
    let json = serde_json::to_string_pretty(&manifest).map_err(|error| error.to_string())?;

    std::fs::write(&manifest_file, json).map_err(|error| error.to_string())?;

    println!(
        "{}",
        serde_json::to_string_pretty(&manifest.stats).map_err(|error| error.to_string())?
    );

    eprintln!(
        "seeder: wrote {command_count} commands to {} and {} in {:.1}s",
        out.display(),
        manifest_file.display(),
        started.elapsed().as_secs_f64()
    );

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("seeder: {error}");

            ExitCode::FAILURE
        }
    }
}
