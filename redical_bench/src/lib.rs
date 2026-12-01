//! Benchmark tools for RediCal: a seeder that generates production-shaped data, and a driver
//! that runs load scenarios against a redis-server with the module loaded.

pub mod args;
pub mod driver;
pub mod generate;
pub mod manifest;
pub mod resp;
pub mod rng;
pub mod schedule;
pub mod stats;
pub mod tier;

pub const DEFAULT_SEED: u64 = 20_260_601;
