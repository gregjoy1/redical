//! Collect client-side latency samples and server-side command stats.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;

use crate::stats::quantile;

#[derive(Debug, Default, Clone)]
pub struct Samples {
    nanos: Vec<u64>,
    errors: usize,
    first_error: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Recorder {
    /// Samples per command label, then per Calendar size bucket.
    samples: BTreeMap<String, BTreeMap<String, Samples>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LatencySummary {
    pub count: usize,
    pub errors: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_error: Option<String>,
    pub p50_us: f64,
    pub p90_us: f64,
    pub p99_us: f64,
    pub max_us: f64,
    pub mean_us: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandSummary {
    #[serde(flatten)]
    pub overall: LatencySummary,
    pub throughput_per_sec: f64,
    pub by_calendar_size: BTreeMap<String, LatencySummary>,
}

fn micros(nanos: u64) -> f64 {
    (nanos as f64 / 10.0).round() / 100.0
}

impl Samples {
    fn merge(&mut self, other: &Samples) {
        self.nanos.extend_from_slice(&other.nanos);
        self.errors += other.errors;

        if self.first_error.is_none() {
            self.first_error.clone_from(&other.first_error);
        }
    }

    fn summary(&self) -> LatencySummary {
        let mut sorted = self.nanos.clone();
        sorted.sort_unstable();

        let total: u64 = sorted.iter().sum();
        let mean = if sorted.is_empty() {
            0
        } else {
            total / sorted.len() as u64
        };

        LatencySummary {
            count: sorted.len(),
            errors: self.errors,
            first_error: self.first_error.clone(),
            p50_us: micros(quantile(&sorted, 0.5)),
            p90_us: micros(quantile(&sorted, 0.9)),
            p99_us: micros(quantile(&sorted, 0.99)),
            max_us: micros(sorted.last().copied().unwrap_or(0)),
            mean_us: micros(mean),
        }
    }
}

impl Recorder {
    pub fn record(&mut self, label: &str, bucket: &str, elapsed: Duration, error: Option<String>) {
        let samples = self
            .samples
            .entry(label.to_string())
            .or_default()
            .entry(bucket.to_string())
            .or_default();

        samples.nanos.push(elapsed.as_nanos() as u64);

        if let Some(error) = error {
            samples.errors += 1;

            if samples.first_error.is_none() {
                samples.first_error = Some(error);
            }
        }
    }

    pub fn merge(&mut self, other: &Recorder) {
        for (label, buckets) in &other.samples {
            let target = self.samples.entry(label.clone()).or_default();

            for (bucket, samples) in buckets {
                target.entry(bucket.clone()).or_default().merge(samples);
            }
        }
    }

    pub fn total_count(&self) -> usize {
        self.samples
            .values()
            .flat_map(|buckets| buckets.values())
            .map(|samples| samples.nanos.len())
            .sum()
    }

    pub fn summaries(&self, wall: Duration) -> BTreeMap<String, CommandSummary> {
        self.samples
            .iter()
            .map(|(label, buckets)| {
                let mut overall = Samples::default();

                for samples in buckets.values() {
                    overall.merge(samples);
                }

                let throughput = if wall.as_secs_f64() > 0.0 {
                    overall.nanos.len() as f64 / wall.as_secs_f64()
                } else {
                    0.0
                };

                let summary = CommandSummary {
                    overall: overall.summary(),
                    throughput_per_sec: throughput.round(),
                    by_calendar_size: buckets
                        .iter()
                        .map(|(bucket, samples)| (bucket.clone(), samples.summary()))
                        .collect(),
                };

                (label.clone(), summary)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerCommandStat {
    pub calls: u64,
    pub usec: u64,
    pub usec_per_call: f64,
    pub failed_calls: u64,
}

/// Parse `INFO commandstats` output into stats per command name.
pub fn parse_commandstats(info: &str) -> BTreeMap<String, ServerCommandStat> {
    info.lines()
        .filter_map(|line| {
            let (name, fields) = line.strip_prefix("cmdstat_")?.split_once(':')?;

            let field = |key: &str| {
                fields
                    .split(',')
                    .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
                    .and_then(|value| value.parse::<f64>().ok())
                    .unwrap_or(0.0)
            };

            Some((
                name.to_string(),
                ServerCommandStat {
                    calls: field("calls") as u64,
                    usec: field("usec") as u64,
                    usec_per_call: field("usec_per_call"),
                    failed_calls: field("failed_calls") as u64,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commandstats_lines() {
        let info = "# Commandstats\r\n\
            cmdstat_rdcl.evi_query:calls=10,usec=1234,usec_per_call=123.40,rejected_calls=0,failed_calls=1\r\n\
            cmdstat_info:calls=2,usec=50,usec_per_call=25.00,rejected_calls=0,failed_calls=0\r\n";

        let stats = parse_commandstats(info);

        let query = &stats["rdcl.evi_query"];

        assert_eq!(query.calls, 10);
        assert_eq!(query.usec, 1234);
        assert_eq!(query.usec_per_call, 123.4);
        assert_eq!(query.failed_calls, 1);
        assert_eq!(stats.len(), 2);
    }

    #[test]
    fn summarises_samples_per_label() {
        let mut recorder = Recorder::default();

        for micros in 1..=100 {
            recorder.record("q", "small", Duration::from_micros(micros), None);
        }

        recorder.record(
            "q",
            "large",
            Duration::from_micros(1_000),
            Some("boom".into()),
        );

        let summaries = recorder.summaries(Duration::from_secs(1));
        let summary = &summaries["q"];

        assert_eq!(summary.overall.count, 101);
        assert_eq!(summary.overall.errors, 1);
        assert_eq!(summary.overall.max_us, 1_000.0);
        assert_eq!(summary.by_calendar_size["small"].p50_us, 51.0);
    }
}
