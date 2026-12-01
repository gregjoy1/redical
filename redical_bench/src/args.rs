//! Minimal `--name value` argument parsing for the bench binaries.

use std::collections::HashMap;
use std::str::FromStr;

pub struct Args {
    values: HashMap<String, String>,
}

impl Args {
    /// Parse `--name value` pairs. Fails on anything else, or on a name not in `allowed`.
    pub fn parse(raw: impl Iterator<Item = String>, allowed: &[&str]) -> Result<Self, String> {
        let mut values = HashMap::new();
        let mut raw = raw.peekable();

        while let Some(arg) = raw.next() {
            let Some(name) = arg.strip_prefix("--") else {
                return Err(format!("unexpected argument: {arg}"));
            };

            if !allowed.contains(&name) {
                return Err(format!("unknown option: --{name} (allowed: {allowed:?})"));
            }

            let Some(value) = raw.next() else {
                return Err(format!("missing value for --{name}"));
            };

            values.insert(name.to_string(), value);
        }

        Ok(Args { values })
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn parsed<T: FromStr>(&self, name: &str) -> Result<Option<T>, String> {
        self.get(name)
            .map(|value| {
                value
                    .parse::<T>()
                    .map_err(|_| format!("invalid value for --{name}: {value}"))
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &[&str]) -> Result<Args, String> {
        Args::parse(raw.iter().map(|arg| arg.to_string()), &["tier", "seed"])
    }

    #[test]
    fn reads_name_value_pairs() {
        let args = parse(&["--tier", "1x", "--seed", "7"]).unwrap();

        assert_eq!(args.get("tier"), Some("1x"));
        assert_eq!(args.parsed::<u64>("seed"), Ok(Some(7)));
        assert_eq!(args.get("out"), None);
    }

    #[test]
    fn rejects_unknown_and_incomplete_options() {
        assert!(parse(&["--colour", "red"]).is_err());
        assert!(parse(&["--tier"]).is_err());
        assert!(parse(&["tier"]).is_err());
    }
}
