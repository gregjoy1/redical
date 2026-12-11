//! Data set sizes for each tier.
//!
//! The 1x tier mirrors the aggregate shape of the production data: about 19 Calendars, 6k
//! Events, and 19k Overrides, with one Calendar holding about 90% of the Overrides.

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Multiply Events and Overrides per Calendar by N. Keep the Calendar count.
    Scaled(usize),
    /// Keep the 1x Calendar sizes. Multiply the Calendar count by N.
    Calendars(usize),
    /// One Calendar with many long-running Events and a few huge Override sets.
    Torture,
}

impl FromStr for Tier {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value == "torture" {
            return Ok(Tier::Torture);
        }

        let parse_multiplier = |multiplier: &str| {
            multiplier
                .strip_suffix('x')
                .and_then(|number| number.parse::<usize>().ok())
                .filter(|number| *number > 0)
                .ok_or_else(|| format!("invalid tier: {value}"))
        };

        match value.strip_prefix("calendars-") {
            Some(multiplier) => parse_multiplier(multiplier).map(Tier::Calendars),
            None => parse_multiplier(value).map(Tier::Scaled),
        }
    }
}

impl fmt::Display for Tier {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Tier::Scaled(multiplier) => write!(formatter, "{multiplier}x"),
            Tier::Calendars(multiplier) => write!(formatter, "calendars-{multiplier}x"),
            Tier::Torture => write!(formatter, "torture"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CalendarSpec {
    pub key: String,
    pub event_count: usize,
    pub override_target: usize,
    /// Multiplies the size of the value pools (categories, geo points, related-to values).
    pub pool_scale: usize,
    pub torture: bool,
}

/// `(events, overrides)` for each 1x Calendar. Events per Calendar: p50 60, p90 about 1k,
/// max 2.5k, one empty. Overrides per Calendar: p50 77, p90 300, one with 17k.
const BASE_CALENDARS: [(usize, usize); 19] = [
    (0, 0),
    (5, 0),
    (12, 10),
    (20, 20),
    (30, 30),
    (40, 45),
    (50, 60),
    (55, 70),
    (60, 77),
    (60, 77),
    (70, 80),
    (90, 100),
    (120, 120),
    (180, 150),
    (300, 200),
    (450, 250),
    (900, 300),
    (1_100, 350),
    (2_500, 17_000),
];

pub const TORTURE_EVENT_COUNT: usize = 25_000;
pub const TORTURE_HEAVY_EVENT_COUNT: usize = 3;
pub const TORTURE_HEAVY_OVERRIDE_COUNT: usize = 24_000;

pub fn calendar_specs(tier: Tier) -> Vec<CalendarSpec> {
    match tier {
        Tier::Scaled(multiplier) => BASE_CALENDARS
            .iter()
            .enumerate()
            .map(|(index, (events, overrides))| CalendarSpec {
                key: format!("cal-{index:02}"),
                event_count: events * multiplier,
                override_target: overrides * multiplier,
                pool_scale: multiplier,
                torture: false,
            })
            .collect(),

        Tier::Calendars(multiplier) => (0..multiplier)
            .flat_map(|replica| {
                BASE_CALENDARS
                    .iter()
                    .enumerate()
                    .map(move |(index, (events, overrides))| CalendarSpec {
                        key: format!("cal-{index:02}-r{replica:03}"),
                        event_count: *events,
                        override_target: *overrides,
                        pool_scale: 1,
                        torture: false,
                    })
            })
            .collect(),

        Tier::Torture => vec![CalendarSpec {
            key: String::from("cal-torture"),
            event_count: TORTURE_EVENT_COUNT,
            override_target: 0,
            pool_scale: 10,
            torture: true,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tier_names() {
        assert_eq!("1x".parse::<Tier>(), Ok(Tier::Scaled(1)));
        assert_eq!("100x".parse::<Tier>(), Ok(Tier::Scaled(100)));
        assert_eq!("calendars-5x".parse::<Tier>(), Ok(Tier::Calendars(5)));
        assert_eq!("torture".parse::<Tier>(), Ok(Tier::Torture));
        assert!("0x".parse::<Tier>().is_err());
        assert!("big".parse::<Tier>().is_err());
    }

    #[test]
    fn one_x_matches_production_totals() {
        let specs = calendar_specs(Tier::Scaled(1));

        let events: usize = specs.iter().map(|spec| spec.event_count).sum();
        let overrides: usize = specs.iter().map(|spec| spec.override_target).sum();

        assert_eq!(specs.len(), 19);
        assert!((5_500..=6_500).contains(&events), "{events}");
        assert!((18_000..=20_000).contains(&overrides), "{overrides}");
    }

    #[test]
    fn calendars_tier_multiplies_calendar_count() {
        assert_eq!(calendar_specs(Tier::Calendars(3)).len(), 57);
    }
}
