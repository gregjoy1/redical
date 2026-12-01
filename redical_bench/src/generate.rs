//! Generate Calendars, Events, and Overrides that follow the production distributions.
//!
//! Generation is deterministic for a given seed. Each Calendar gets its own forked generator,
//! so the data for one Calendar does not depend on how many Calendars came before it.

use chrono::{NaiveDate, NaiveDateTime, TimeDelta, Weekday};
use chrono_tz::Tz;

use crate::rng::Rng;
use crate::schedule::{format_utc, Bound, Frequency, Rule, Schedule};
use crate::tier::{CalendarSpec, TORTURE_HEAVY_EVENT_COUNT, TORTURE_HEAVY_OVERRIDE_COUNT};

/// The fixed virtual "now" for all generated data and queries: 2026-06-01T00:00:00Z.
pub const NOW: i64 = 1_780_272_000;

/// Occurrences past this point (2031-01-01T00:00:00Z) are not used for Overrides, unless an
/// Event needs more Occurrences than fit before it.
const HORIZON: i64 = 1_924_992_000;

const MAX_OCCURRENCE_SEARCH: usize = 1_000_000;

// Distributions from the production profile, as (quantile, value) points.
const OVERRIDES_PER_EVENT: [(f64, f64); 5] = [
    (0.0, 1.0),
    (0.5, 2.0),
    (0.9, 10.0),
    (0.99, 34.0),
    (1.0, 240.0),
];
const EXDATES_PER_EVENT: [(f64, f64); 5] = [
    (0.0, 1.0),
    (0.5, 2.0),
    (0.9, 7.0),
    (0.99, 40.0),
    (1.0, 341.0),
];
const TORTURE_EXDATES_PER_EVENT: [(f64, f64); 4] =
    [(0.0, 1.0), (0.5, 10.0), (0.9, 100.0), (1.0, 341.0)];
const CATEGORIES_PER_EVENT: [(f64, f64); 5] = [
    (0.0, 1.0),
    (0.5, 1.0),
    (0.9, 4.0),
    (0.99, 10.0),
    (1.0, 22.0),
];
const RRULE_COUNT: [(f64, f64); 4] = [(0.0, 1.0), (0.5, 5.0), (0.9, 12.0), (1.0, 26.0)];
const TICKETS_PER_EVENT: [(f64, f64); 4] = [(0.0, 1.0), (0.5, 3.0), (0.9, 8.0), (1.0, 12.0)];

const SUMMARY_WORDS: [&str; 16] = [
    "Morning", "Evening", "Beginner", "Advanced", "Yoga", "Pilates", "Pottery", "Painting",
    "Climbing", "Swimming", "Workshop", "Class", "Course", "Session", "Social", "Retreat",
];
const STREETS: [&str; 8] = [
    "High", "Station", "Church", "Mill", "Park", "Victoria", "Green", "Kings",
];
const CITIES: [&str; 6] = [
    "London", "Bristol", "Leeds", "Brighton", "Auckland", "Sydney",
];
const EVENT_TYPES: [&str; 4] = ["CLASS", "COURSE", "WORKSHOP", "EVENT"];
const TICKET_TYPES: [&str; 3] = ["PAID", "FREE", "DONATION"];

pub const LOCATION_TYPES: [&str; 3] = ["IN-PERSON", "ONLINE-GEO", "ONLINE"];
pub const PUBLIC_CLASS: &str = "X-PUB-AVL";
pub const PRIVATE_CLASS: &str = "X-PRV-AVL";

#[derive(Debug, Clone)]
pub struct Pools {
    pub accounts: Vec<String>,
    pub x_calendars: Vec<String>,
    pub entries: Vec<String>,
    pub categories: Vec<String>,
    pub geo: Vec<(f64, f64)>,
}

impl Pools {
    fn new(rng: &mut Rng, spec: &CalendarSpec, calendar_index: usize) -> Self {
        let events = spec.event_count.max(1);
        let scale = spec.pool_scale;

        let sized = |numerator: usize, minimum: usize, maximum: usize| {
            (events / numerator).clamp(minimum, maximum * scale)
        };

        let (center_lat, center_long) =
            [(51.5074, -0.1278), (51.4545, -2.5879), (53.8008, -1.5491)][calendar_index % 3];

        Pools {
            accounts: (0..sized(1_000, 1, 3))
                .map(|index| format!("acct-{calendar_index}-{index}"))
                .collect(),
            x_calendars: (0..sized(50, 1, 50))
                .map(|index| format!("xcal-{calendar_index}-{index}"))
                .collect(),
            entries: (0..sized(2, 1, 1_300))
                .map(|index| format!("entry-{calendar_index}-{index}"))
                .collect(),
            categories: (0..sized(15, 3, 158))
                .map(|index| format!("CAT-{index}"))
                .collect(),
            geo: (0..sized(8, 1, 300))
                .map(|_| {
                    (
                        center_lat + rng.unit() * 0.4 - 0.2,
                        center_long + rng.unit() * 0.6 - 0.3,
                    )
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GeneratedOverride {
    /// The UTC start of the overridden Occurrence.
    pub date: String,
    pub properties: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GeneratedEvent {
    pub uid: String,
    pub properties: Vec<String>,
    pub overrides: Vec<GeneratedOverride>,
    /// UTC starts of Occurrences near "now" that have no Override, for new bookings.
    pub free_dates: Vec<String>,
    pub recurring: bool,
    pub x_calendar: String,
    pub class: &'static str,
    pub exdate_count: usize,
    pub frequency: Option<Frequency>,
    pub bound: Option<Bound>,
    pub tz: Tz,
    pub dtstart_year: i32,
    pub duration_minutes: u32,
    pub categories: Vec<String>,
    pub location_type: Option<&'static str>,
    pub geo: Option<(f64, f64)>,
}

#[derive(Debug, Clone)]
pub struct GeneratedCalendar {
    pub key: String,
    pub pools: Pools,
    pub events: Vec<GeneratedEvent>,
}

impl GeneratedCalendar {
    pub fn override_count(&self) -> usize {
        self.events.iter().map(|event| event.overrides.len()).sum()
    }
}

struct EventPlan {
    schedule: Schedule,
    heavy: bool,
    exdate_count: usize,
    override_weight: f64,
    capacity: usize,
}

pub fn generate_calendar(
    seed: u64,
    calendar_index: usize,
    spec: &CalendarSpec,
) -> GeneratedCalendar {
    let mut rng = Rng::new(seed).fork(calendar_index as u64 + 1);
    let pools = Pools::new(&mut rng, spec, calendar_index);

    let plans: Vec<EventPlan> = (0..spec.event_count)
        .map(|event_index| plan_event(&mut rng, spec, event_index))
        .collect();

    let override_counts = assign_override_counts(&mut rng, spec, &plans);

    let events = plans
        .iter()
        .zip(override_counts)
        .enumerate()
        .map(|(event_index, (plan, override_count))| {
            build_event(
                &mut rng,
                &pools,
                calendar_index,
                event_index,
                plan,
                override_count,
            )
        })
        .collect();

    GeneratedCalendar {
        key: spec.key.clone(),
        pools,
        events,
    }
}

fn random_dtstart(rng: &mut Rng, torture: bool) -> NaiveDateTime {
    let year = if torture {
        rng.range(2016, 2021) as i32
    } else if rng.chance(0.73) {
        2026
    } else {
        rng.weighted(&[
            (2016, 1.0),
            (2017, 1.0),
            (2018, 1.0),
            (2019, 1.5),
            (2020, 1.5),
            (2021, 2.0),
            (2022, 2.5),
            (2023, 3.0),
            (2024, 4.0),
            (2025, 6.0),
            (2027, 2.0),
            (2028, 0.5),
            (2029, 0.25),
            (2030, 0.25),
        ])
    };

    let day_of_year = rng.range(0, 365);
    let hour = rng.range(6, 22) as u32;
    let minute = (rng.range(0, 4) * 15) as u32;

    let date = NaiveDate::from_ymd_opt(year, 1, 1).unwrap() + TimeDelta::days(day_of_year);

    date.and_hms_opt(hour, minute, 0).unwrap()
}

fn random_tz(rng: &mut Rng) -> Tz {
    rng.weighted(&[
        (chrono_tz::Europe::London, 94.0),
        (chrono_tz::Pacific::Auckland, 5.0),
        (chrono_tz::Australia::Sydney, 0.4),
        (chrono_tz::Australia::Melbourne, 0.2),
        (chrono_tz::America::New_York, 0.2),
        (chrono_tz::America::Los_Angeles, 0.2),
    ])
}

fn random_rule(rng: &mut Rng, dtstart: NaiveDateTime, tz: Tz, torture: bool) -> Rule {
    use chrono::Datelike;

    let frequency = if torture {
        Frequency::Weekly
    } else {
        rng.weighted(&[
            (Frequency::Weekly, 92.0),
            (Frequency::Daily, 4.4),
            (Frequency::Monthly, 1.6),
            (Frequency::Hourly, 1.2),
            (Frequency::Yearly, 0.8),
        ])
    };

    let interval = rng.weighted(&[(1, 94.0), (2, 5.0), (3, 0.5), (4, 0.5)]);

    let mut by_day = vec![];

    if frequency == Frequency::Weekly || (frequency == Frequency::Daily && rng.chance(0.25)) {
        by_day.push(dtstart.weekday());

        if rng.chance(0.03) {
            by_day.push(dtstart.weekday().succ().succ());
        }
    }

    // A daily rule limited by BYDAY only repeats on that weekday, which `Schedule` can't list.
    let frequency = if frequency == Frequency::Daily && !by_day.is_empty() {
        Frequency::Weekly
    } else {
        frequency
    };

    let by_month_day = (frequency == Frequency::Monthly).then(|| dtstart.day());
    let week_start = rng
        .chance(0.2)
        .then(|| *rng.pick(&[Weekday::Mon, Weekday::Sun]));

    let bound = if torture || frequency != Frequency::Hourly && rng.chance(0.73) {
        Bound::Unbounded
    } else {
        random_bound(rng, frequency, dtstart, tz)
    };

    Rule {
        frequency,
        interval,
        bound,
        by_day,
        by_month_day,
        week_start,
    }
}

fn random_bound(rng: &mut Rng, frequency: Frequency, dtstart: NaiveDateTime, tz: Tz) -> Bound {
    use chrono::TimeZone;

    let count = || Bound::Count(0);

    // UNTIL falls in 2026 and must come after DTSTART.
    let year_end = NaiveDate::from_ymd_opt(2026, 12, 31)
        .unwrap()
        .and_hms_opt(23, 59, 59)
        .unwrap();

    let wants_until = frequency != Frequency::Hourly && rng.chance(17.0 / 27.0);
    let earliest_until = dtstart.max(year_end - TimeDelta::days(365)) + TimeDelta::days(14);

    let bound = if wants_until && earliest_until < year_end {
        let span = (year_end - earliest_until).num_days();
        let until = earliest_until + TimeDelta::days(rng.range(0, span + 1));

        tz.from_local_datetime(&until)
            .earliest()
            .map_or_else(count, |date_time| Bound::Until(date_time.timestamp()))
    } else {
        count()
    };

    match bound {
        Bound::Count(_) => Bound::Count(rng.quantile(&RRULE_COUNT) as usize),
        other => other,
    }
}

fn plan_event(rng: &mut Rng, spec: &CalendarSpec, event_index: usize) -> EventPlan {
    let heavy = spec.torture && event_index < TORTURE_HEAVY_EVENT_COUNT;
    let tz = random_tz(rng);
    let dtstart = random_dtstart(rng, spec.torture);

    let recurring = heavy
        || if spec.torture {
            rng.chance(0.9)
        } else {
            rng.chance(0.485)
        };

    let mut rule = recurring.then(|| random_rule(rng, dtstart, tz, spec.torture));

    if heavy {
        if let Some(rule) = rule.as_mut() {
            rule.interval = 1;
            rule.by_day = vec![
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
                Weekday::Sat,
                Weekday::Sun,
            ];
        }
    }

    // Monthly and yearly rules skip months without the DTSTART day. Keep the day at 28 or
    // below so every step is an Occurrence.
    let mut dtstart = dtstart;

    if let Some(rule) = rule.as_mut() {
        use chrono::Datelike;

        if matches!(rule.frequency, Frequency::Monthly | Frequency::Yearly) && dtstart.day() > 28 {
            dtstart = dtstart.with_day(28).unwrap_or(dtstart);
            rule.by_month_day = rule.by_month_day.map(|_| 28);
        }
    }

    let schedule = Schedule { tz, dtstart, rule };

    let exdate_count = if recurring && schedule.supports_picking_occurrences() && rng.chance(0.62) {
        if spec.torture {
            rng.quantile(&TORTURE_EXDATES_PER_EVENT) as usize
        } else {
            rng.quantile(&EXDATES_PER_EVENT) as usize
        }
    } else {
        0
    };

    // 45% of Events have no Overrides. Single Events have at most one.
    let override_weight = if !schedule.supports_picking_occurrences() {
        0.0
    } else if !recurring {
        if rng.chance(0.25) {
            1.0
        } else {
            0.0
        }
    } else if rng.chance(0.13) {
        0.0
    } else {
        rng.quantile(&OVERRIDES_PER_EVENT) as f64
    };

    let needed = if heavy {
        TORTURE_HEAVY_OVERRIDE_COUNT + exdate_count
    } else {
        0
    };

    let search_limit = if schedule.rule.is_some() {
        MAX_OCCURRENCE_SEARCH
    } else {
        1
    };

    let before_horizon = schedule.occurrence_count_before(HORIZON, search_limit);
    let available = schedule
        .occurrence_count_before(i64::MAX, needed.max(before_horizon))
        .max(before_horizon);

    let capacity = available.saturating_sub(exdate_count);

    EventPlan {
        schedule,
        heavy,
        exdate_count,
        override_weight,
        capacity,
    }
}

/// Spread the Calendar's Override target over its Events without exceeding the Occurrences
/// each Event has.
///
/// Every eligible Event (non-zero weight) gets one Override first, so about 45% of Events have
/// none. The rest of the target goes out in proportion to each Event's weight above one, which
/// gives the long per-Event tail.
fn assign_override_counts(rng: &mut Rng, spec: &CalendarSpec, plans: &[EventPlan]) -> Vec<usize> {
    if spec.torture {
        return plans
            .iter()
            .map(|plan| {
                let count = if plan.heavy {
                    TORTURE_HEAVY_OVERRIDE_COUNT
                } else {
                    plan.override_weight as usize
                };

                count.min(plan.capacity)
            })
            .collect();
    }

    let mut counts = vec![0usize; plans.len()];

    let mut eligible: Vec<usize> = (0..plans.len())
        .filter(|index| plans[*index].override_weight > 0.0 && plans[*index].capacity > 0)
        .collect();

    // With a small target, only a random subset of Events gets an Override.
    for position in (1..eligible.len()).rev() {
        let other = rng.index(position + 1);

        eligible.swap(position, other);
    }

    eligible.truncate(spec.override_target);

    for index in &eligible {
        counts[*index] = 1;
    }

    let extra_target = spec.override_target - eligible.len();
    let extra_weight: f64 = eligible
        .iter()
        .map(|index| plans[*index].override_weight - 1.0)
        .sum();

    if extra_weight > 0.0 {
        let factor = extra_target as f64 / extra_weight;

        for index in &eligible {
            let plan = &plans[*index];
            let scaled = (plan.override_weight - 1.0) * factor;
            let extra = scaled.floor() as usize + usize::from(rng.chance(scaled.fract()));

            counts[*index] = (1 + extra).min(plan.capacity);
        }
    }

    let assigned: usize = counts.iter().sum();
    let mut deficit = spec.override_target.saturating_sub(assigned);

    eligible.sort_by(|a, b| {
        plans[*b]
            .override_weight
            .total_cmp(&plans[*a].override_weight)
    });

    while deficit > 0 {
        let mut progressed = false;

        for index in &eligible {
            if deficit == 0 {
                break;
            }

            let spare = plans[*index].capacity.saturating_sub(counts[*index]);
            let step = spare.min(deficit).min(8);

            if step > 0 {
                counts[*index] += step;
                deficit -= step;
                progressed = true;
            }
        }

        if !progressed {
            break;
        }
    }

    counts
}

fn duration_minutes(rng: &mut Rng) -> u32 {
    rng.weighted(&[
        (45, 35.0),
        (60, 20.0),
        (120, 12.0),
        (240, 6.0),
        (420, 4.0),
        (1_440, 2.0),
        (525_600, 2.0),
        (30, 5.0),
        (90, 5.0),
        (150, 2.0),
        (180, 3.0),
        (300, 1.0),
        (360, 1.0),
        (480, 1.0),
        (600, 1.0),
    ])
}

fn render_duration(minutes: u32) -> String {
    match (minutes / 1_440, minutes % 1_440) {
        (days, 0) => format!("DURATION:P{days}D"),
        (0, rest) => match (rest / 60, rest % 60) {
            (0, minutes) => format!("DURATION:PT{minutes}M"),
            (hours, 0) => format!("DURATION:PT{hours}H"),
            (hours, minutes) => format!("DURATION:PT{hours}H{minutes}M"),
        },
        (days, rest) => format!("DURATION:P{days}DT{rest}M"),
    }
}

fn hex(rng: &mut Rng) -> String {
    format!("{:012x}", rng.next_u64() >> 16)
}

fn last_modified(rng: &mut Rng) -> String {
    // Between 2026-01-01 and "now".
    let timestamp = rng.range(NOW - 151 * 86_400, NOW - 3_600);

    format!("LAST-MODIFIED:{}", format_utc(timestamp))
}

fn related_to(reltype: &str, value: &str) -> String {
    format!("RELATED-TO;RELTYPE={reltype}:{value}")
}

fn build_event(
    rng: &mut Rng,
    pools: &Pools,
    calendar_index: usize,
    event_index: usize,
    plan: &EventPlan,
    override_count: usize,
) -> GeneratedEvent {
    use chrono::Datelike;

    let schedule = &plan.schedule;
    let uid = format!("evt-{calendar_index}-{event_index}");

    let mut properties = vec![schedule.render_dtstart()];

    let minutes = duration_minutes(rng);
    properties.push(render_duration(minutes));

    if let Some(rrule) = schedule.render_rrule() {
        properties.push(rrule);
    }

    let (exdate_indexes, override_indexes, free_indexes) =
        pick_occurrence_indexes(rng, schedule, plan.exdate_count, override_count);

    if !exdate_indexes.is_empty() {
        let dates: Vec<String> = exdate_indexes
            .iter()
            .filter_map(|index| schedule.occurrence(*index))
            .map(|timestamp| schedule.format_local(timestamp))
            .collect();

        properties.push(format!(
            "EXDATE;TZID={}:{}",
            schedule.tz.name(),
            dates.join(",")
        ));
    }

    let categories: Vec<String> = if rng.chance(0.84) {
        let count = (rng.quantile(&CATEGORIES_PER_EVENT) as usize).min(pools.categories.len());
        let mut chosen: Vec<String> = vec![];

        while chosen.len() < count {
            let category = &pools.categories[rng.skewed_index(pools.categories.len())];

            if !chosen.contains(category) {
                chosen.push(category.clone());
            }
        }

        properties.push(format!("CATEGORIES:{}", chosen.join(",")));

        chosen
    } else {
        vec![]
    };

    let location_type = rng.chance(0.94).then(|| {
        let location_type = rng.weighted(&[
            (LOCATION_TYPES[0], 75.0),
            (LOCATION_TYPES[1], 22.0),
            (LOCATION_TYPES[2], 3.0),
        ]);

        properties.push(format!("LOCATION-TYPE:{location_type}"));

        location_type
    });

    let geo = rng.chance(0.87).then(|| {
        let (lat, long) = pools.geo[rng.skewed_index(pools.geo.len())];

        properties.push(format!("GEO:{lat:.6};{long:.6}"));

        (lat, long)
    });

    let account = pools.accounts[rng.skewed_index(pools.accounts.len())].clone();
    let x_calendar = pools.x_calendars[rng.skewed_index(pools.x_calendars.len())].clone();
    let entry = pools.entries[rng.index(pools.entries.len())].clone();

    let related = [
        related_to("X-ACCOUNT", &account),
        related_to("X-CALENDAR", &x_calendar),
        related_to("X-ENTRY", &entry),
    ];

    properties.extend(related.iter().cloned());

    let class = if rng.chance(0.94) {
        PUBLIC_CLASS
    } else {
        PRIVATE_CLASS
    };

    properties.push(format!("CLASS:{class}"));

    properties.push(format!(
        "ORGANIZER;CN=Host{}:mailto:host-{}@example.com",
        event_index % 97,
        hex(rng)
    ));
    properties.push(format!(
        "SUMMARY:{} {} {}",
        rng.pick(&SUMMARY_WORDS),
        rng.pick(&SUMMARY_WORDS),
        rng.pick(&SUMMARY_WORDS)
    ));
    properties.push(last_modified(rng));
    properties.push(format!("X-EVENT-TYPE:{}", rng.pick(&EVENT_TYPES)));

    if rng.chance(0.94) {
        properties.push(format!(
            "LOCATION:{} {} Road {} {}{} {}AB",
            rng.range(1, 300),
            rng.pick(&STREETS),
            rng.pick(&CITIES),
            rng.pick(&["N", "SE", "BS", "LS"]),
            rng.range(1, 30),
            rng.range(1, 10)
        ));
    }

    if rng.chance(0.48) {
        properties.push(format!(
            "IMAGE;VALUE=URI;DISPLAY=BADGE;FMTTYPE=image/jpeg:https://images.example.com/events/{}.jpg",
            hex(rng)
        ));
    }

    for _ in 0..rng.quantile(&TICKETS_PER_EVENT) {
        properties.push(format!(
            "X-TICKET;X-SLUG=ticket-{};X-TYPE={};X-COST={}:Ticket {}",
            hex(rng),
            rng.pick(&TICKET_TYPES),
            rng.range(0, 50) * 100,
            rng.pick(&SUMMARY_WORDS)
        ));
    }

    let overrides = override_indexes
        .iter()
        .enumerate()
        .filter_map(|(override_number, index)| {
            let timestamp = schedule.occurrence(*index)?;

            Some(build_override(
                rng,
                pools,
                &uid,
                override_number,
                timestamp,
                &related,
                class,
            ))
        })
        .collect();

    let free_dates = free_indexes
        .iter()
        .filter_map(|index| schedule.occurrence(*index))
        .map(format_utc)
        .collect();

    GeneratedEvent {
        uid,
        properties,
        overrides,
        free_dates,
        recurring: schedule.rule.is_some(),
        x_calendar,
        class,
        exdate_count: exdate_indexes.len(),
        frequency: schedule.rule.as_ref().map(|rule| rule.frequency),
        bound: schedule.rule.as_ref().map(|rule| rule.bound),
        tz: schedule.tz,
        dtstart_year: schedule.dtstart.year(),
        duration_minutes: minutes,
        categories,
        location_type,
        geo,
    }
}

/// Choose Occurrence indexes for EXDATE values, Overrides, and free bookings. They form one
/// window of consecutive Occurrences around "now", so bookings cluster near the present.
fn pick_occurrence_indexes(
    rng: &mut Rng,
    schedule: &Schedule,
    exdate_count: usize,
    override_count: usize,
) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    const FREE_COUNT: usize = 8;

    if !schedule.supports_picking_occurrences() {
        return (vec![], vec![], vec![]);
    }

    let wanted = exdate_count + override_count + FREE_COUNT;
    let search_limit = if schedule.rule.is_some() {
        MAX_OCCURRENCE_SEARCH
    } else {
        1
    };

    let before_horizon = schedule.occurrence_count_before(HORIZON, search_limit);
    let available = schedule
        .occurrence_count_before(i64::MAX, wanted.max(before_horizon))
        .max(before_horizon);

    if available == 0 {
        return (vec![], vec![], vec![]);
    }

    let window = wanted.min(available);
    let now_index = schedule.first_index_at_or_after(NOW, available);
    let start = now_index.saturating_sub(window / 3).min(available - window);

    let mut indexes: Vec<usize> = (start..start + window).collect();

    // Shuffle so EXDATE values and Overrides interleave.
    for position in (1..indexes.len()).rev() {
        let other = rng.index(position + 1);

        indexes.swap(position, other);
    }

    let exdate_count = exdate_count.min(indexes.len());
    let exdates: Vec<usize> = indexes.drain(..exdate_count).collect();

    let override_count = override_count.min(indexes.len());
    let overrides: Vec<usize> = indexes.drain(..override_count).collect();

    let mut exdates = exdates;
    exdates.sort();

    (exdates, overrides, indexes)
}

fn build_override(
    rng: &mut Rng,
    pools: &Pools,
    event_uid: &str,
    override_number: usize,
    timestamp: i64,
    related: &[String; 3],
    event_class: &str,
) -> GeneratedOverride {
    let mut properties = vec![last_modified(rng)];

    properties.extend(related.iter().cloned());
    properties.push(related_to(
        "X-SCHEDULED-OCCURRENCE",
        &format!("so-{event_uid}-{override_number}-{}", hex(rng)),
    ));

    if rng.chance(0.54) {
        properties.push(related_to(
            "X-BOOKED-OCCURRENCE",
            &format!("bo-{event_uid}-{override_number}-{}", hex(rng)),
        ));
    }

    if rng.chance(0.10) {
        let class = if event_class == PUBLIC_CLASS {
            PRIVATE_CLASS
        } else {
            PUBLIC_CLASS
        };

        properties.push(format!("CLASS:{class}"));
    }

    if rng.chance(0.001) {
        let (lat, long) = *rng.pick(&pools.geo);

        properties.push(format!("GEO:{lat:.6};{long:.6}"));
        properties.push(format!("LOCATION:{} Moved Venue Road", rng.range(1, 300)));
    }

    GeneratedOverride {
        date: format_utc(timestamp),
        properties,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tier::{calendar_specs, Tier};

    #[test]
    fn render_duration_uses_days_hours_and_minutes() {
        assert_eq!(render_duration(45), "DURATION:PT45M");
        assert_eq!(render_duration(120), "DURATION:PT2H");
        assert_eq!(render_duration(150), "DURATION:PT2H30M");
        assert_eq!(render_duration(1_440), "DURATION:P1D");
        assert_eq!(render_duration(525_600), "DURATION:P365D");
    }

    #[test]
    fn generation_is_deterministic() {
        let spec = &calendar_specs(Tier::Scaled(1))[10];

        let a = generate_calendar(5, 10, spec);
        let b = generate_calendar(5, 10, spec);

        assert_eq!(a.events.len(), b.events.len());

        for (event_a, event_b) in a.events.iter().zip(&b.events) {
            assert_eq!(event_a.properties, event_b.properties);
            assert_eq!(event_a.overrides.len(), event_b.overrides.len());
        }
    }

    #[test]
    fn largest_one_x_calendar_reaches_its_override_target() {
        let specs = calendar_specs(Tier::Scaled(1));
        let spec = &specs[18];

        let calendar = generate_calendar(1, 18, spec);
        let overrides = calendar.override_count();

        assert_eq!(calendar.events.len(), 2_500);
        assert!(
            overrides * 10 >= spec.override_target * 9,
            "{overrides} of {}",
            spec.override_target
        );
    }

    #[test]
    fn every_event_has_three_related_to_values() {
        let spec = &calendar_specs(Tier::Scaled(1))[12];

        for event in generate_calendar(3, 12, spec).events {
            let count = event
                .properties
                .iter()
                .filter(|property| property.starts_with("RELATED-TO"))
                .count();

            assert_eq!(count, 3);
        }
    }
}
