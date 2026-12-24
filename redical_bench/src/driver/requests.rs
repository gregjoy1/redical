//! Build the commands each scenario sends, from values that exist in the seeded data.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::generate::{NOW, PUBLIC_CLASS};
use crate::manifest::{CalendarManifest, Manifest, SampleEvent};
use crate::rng::Rng;
use crate::schedule::format_utc;

const DAY: i64 = 86_400;

/// One command to send, with labels for grouping its latency.
pub struct Request {
    pub label: &'static str,
    pub bucket: &'static str,
    pub args: Vec<String>,
}

pub fn size_bucket(calendar: &CalendarManifest) -> &'static str {
    match calendar.event_count {
        0..=99 => "small(<100 events)",
        100..=999 => "medium(<1k events)",
        _ => "large(>=1k events)",
    }
}

/// State shared across requests, so writes and deletes don't repeat the same target.
pub struct Requests<'a> {
    non_empty: Vec<&'a CalendarManifest>,
    used_free_dates: HashSet<(String, String)>,
    deleted_events: HashSet<String>,
    deleted_overrides: HashSet<(String, String)>,
    pruned_events: HashSet<String>,
    /// Built on first use: (Calendar index, year start) pairs left to prune.
    prune_windows: Option<Vec<(usize, i64)>>,
    sequence: u64,
    /// Overrides this run created, which mixed deletes remove again.
    created_overrides: Vec<(String, String, String)>,
    /// Set when several clients write to the same Events. One counter keeps LAST-MODIFIED
    /// rising across clients, so the server accepts each write instead of rejecting it as stale.
    shared_sequence: Option<Arc<AtomicU64>>,
}

impl<'a> Requests<'a> {
    pub fn new(manifest: &'a Manifest, client_id: u64) -> Self {
        let non_empty = manifest
            .calendars
            .iter()
            .filter(|calendar| !calendar.samples.is_empty())
            .collect();

        Requests {
            non_empty,
            used_free_dates: HashSet::new(),
            deleted_events: HashSet::new(),
            deleted_overrides: HashSet::new(),
            pruned_events: HashSet::new(),
            prune_windows: None,
            sequence: client_id * 1_000_000,
            created_overrides: vec![],
            shared_sequence: None,
        }
    }

    /// Requests that all target the Calendar with the most Events, sharing `sequence`
    /// with the other clients.
    pub fn hot_key(manifest: &'a Manifest, client_id: u64, sequence: Arc<AtomicU64>) -> Self {
        let mut requests = Requests::new(manifest, client_id);

        let largest = requests
            .non_empty
            .iter()
            .copied()
            .max_by_key(|calendar| calendar.event_count);

        requests.non_empty = largest.into_iter().collect();
        requests.shared_sequence = Some(sequence);

        requests
    }

    pub fn hot_calendar_key(&self) -> Option<&'a str> {
        self.non_empty.first().map(|calendar| calendar.key.as_str())
    }

    fn calendar(&self, rng: &mut Rng) -> &'a CalendarManifest {
        self.non_empty[rng.index(self.non_empty.len())]
    }

    fn live_sample(&self, rng: &mut Rng, calendar: &'a CalendarManifest) -> &'a SampleEvent {
        for _ in 0..16 {
            let sample = rng.pick(&calendar.samples);

            if !self.deleted_events.contains(&sample.uid) {
                return sample;
            }
        }

        rng.pick(&calendar.samples)
    }

    fn next_sequence(&mut self) -> u64 {
        if let Some(shared) = &self.shared_sequence {
            return shared.fetch_add(1, Ordering::Relaxed) + 1;
        }

        self.sequence += 1;

        self.sequence
    }

    fn window(rng: &mut Rng, days: i64) -> (String, String) {
        let from = NOW + rng.range(-14, 28) * DAY;

        (format_utc(from), format_utc(from + days * DAY))
    }

    fn request(
        label: &'static str,
        calendar: &CalendarManifest,
        command: &str,
        rest: Vec<String>,
    ) -> Request {
        let mut args = vec![command.to_string(), calendar.key.clone()];
        args.extend(rest);

        Request {
            label,
            bucket: size_bucket(calendar),
            args,
        }
    }

    fn week_filters(rng: &mut Rng, calendar: &CalendarManifest) -> Vec<String> {
        let (from, until) = Self::window(rng, 7);

        let mut filters = vec![format!("X-FROM:{from}"), format!("X-UNTIL:{until}")];

        if !calendar.x_calendars.is_empty() {
            let x_calendar = &calendar.x_calendars[rng.skewed_index(calendar.x_calendars.len())];

            filters.push(format!("X-RELATED-TO;RELTYPE=X-CALENDAR:{x_calendar}"));
        }

        filters.extend([
            format!("X-CLASS:{PUBLIC_CLASS}"),
            String::from("X-ORDER-BY:DTSTART"),
            String::from("X-LIMIT:50"),
        ]);

        filters
    }

    fn month_categories_filters(rng: &mut Rng, calendar: &CalendarManifest) -> Vec<String> {
        let (from, until) = Self::window(rng, 30);

        let mut filters = vec![format!("X-FROM:{from}"), format!("X-UNTIL:{until}")];

        if !calendar.categories.is_empty() {
            let count = rng.range(2, 4) as usize;
            let group: Vec<String> = (0..count)
                .map(|_| {
                    let category =
                        &calendar.categories[rng.skewed_index(calendar.categories.len())];

                    format!("X-CATEGORIES:{category}")
                })
                .collect();

            filters.push(format!("({})", group.join(" OR ")));
        }

        filters.extend([
            String::from("X-ORDER-BY:DTSTART"),
            String::from("X-LIMIT:50"),
        ]);

        filters
    }

    pub fn q_week(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);

        Self::request(
            "q_week",
            calendar,
            "RDCL.EVI_QUERY",
            Self::week_filters(rng, calendar),
        )
    }

    pub fn q_month_cats(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);

        Self::request(
            "q_month_cats",
            calendar,
            "RDCL.EVI_QUERY",
            Self::month_categories_filters(rng, calendar),
        )
    }

    pub fn q_year_deep_offset(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);
        let (from, until) = Self::window(rng, 365);
        let page = rng.range(20, 41);

        Self::request(
            "q_year_deep_offset",
            calendar,
            "RDCL.EVI_QUERY",
            vec![
                format!("X-FROM:{from}"),
                format!("X-UNTIL:{until}"),
                format!("X-CLASS:{PUBLIC_CLASS}"),
                String::from("X-ORDER-BY:DTSTART"),
                String::from("X-LIMIT:50"),
                format!("X-OFFSET:{}", page * 50),
            ],
        )
    }

    pub fn q_geo(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);
        let (from, until) = Self::window(rng, 30);
        let (lat, long) = calendar
            .geo
            .get(rng.index(calendar.geo.len().max(1)))
            .copied()
            .unwrap_or((51.5074, -0.1278));

        Self::request(
            "q_geo",
            calendar,
            "RDCL.EVI_QUERY",
            vec![
                format!("X-FROM:{from}"),
                format!("X-UNTIL:{until}"),
                String::from("X-LOCATION-TYPE:IN-PERSON"),
                format!("X-ORDER-BY:GEO-DIST-DTSTART;{lat:.6};{long:.6}"),
                String::from("X-LIMIT:50"),
            ],
        )
    }

    pub fn q_distinct(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);
        let (from, until) = Self::window(rng, 30);

        Self::request(
            "q_distinct",
            calendar,
            "RDCL.EVI_QUERY",
            vec![
                format!("X-FROM:{from}"),
                format!("X-UNTIL:{until}"),
                String::from("X-DISTINCT:UID"),
                String::from("X-ORDER-BY:DTSTART"),
                String::from("X-LIMIT:50"),
            ],
        )
    }

    pub fn eq_week(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);

        Self::request(
            "eq_week",
            calendar,
            "RDCL.EVT_QUERY",
            Self::week_filters(rng, calendar),
        )
    }

    pub fn eq_month_cats(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);

        Self::request(
            "eq_month_cats",
            calendar,
            "RDCL.EVT_QUERY",
            Self::month_categories_filters(rng, calendar),
        )
    }

    pub fn evt_get(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);
        let sample = self.live_sample(rng, calendar);

        Self::request(
            "evt_get",
            calendar,
            "RDCL.EVT_GET",
            vec![sample.uid.clone()],
        )
    }

    pub fn evo_list(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);
        let sample = self.live_sample(rng, calendar);

        Self::request(
            "evo_list",
            calendar,
            "RDCL.EVO_LIST",
            vec![sample.uid.clone()],
        )
    }

    pub fn cal_get(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);

        Self::request("cal_get", calendar, "RDCL.CAL_GET", vec![])
    }

    pub fn point_read(&mut self, rng: &mut Rng) -> Request {
        match rng.index(3) {
            0 => self.evt_get(rng),
            1 => self.evo_list(rng),
            _ => self.cal_get(rng),
        }
    }

    fn bench_last_modified(&mut self) -> String {
        let sequence = self.next_sequence();

        Self::last_modified_at(sequence)
    }

    fn last_modified_at(sequence: u64) -> String {
        format!("LAST-MODIFIED:{}", format_utc(NOW + sequence as i64))
    }

    /// A new booking: an Override on an Occurrence that has none yet.
    pub fn evo_set(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);
        let sample = self.live_sample(rng, calendar);

        let date = sample
            .free_dates
            .iter()
            .find(|date| {
                !self
                    .used_free_dates
                    .contains(&(sample.uid.clone(), (*date).clone()))
            })
            .or_else(|| sample.free_dates.first())
            .or_else(|| sample.override_dates.first())
            .cloned()
            .unwrap_or_else(|| format_utc(NOW));

        self.used_free_dates
            .insert((sample.uid.clone(), date.clone()));

        let sequence = self.next_sequence();
        let mut rest = vec![sample.uid.clone(), date.clone(), self.bench_last_modified()];

        rest.extend(
            sample
                .properties
                .iter()
                .filter(|property| property.starts_with("RELATED-TO"))
                .cloned(),
        );

        rest.push(format!(
            "RELATED-TO;RELTYPE=X-SCHEDULED-OCCURRENCE:bench-so-{sequence}"
        ));
        rest.push(format!(
            "RELATED-TO;RELTYPE=X-BOOKED-OCCURRENCE:bench-bo-{sequence}"
        ));

        self.created_overrides
            .push((calendar.key.clone(), sample.uid.clone(), date));

        Self::request("evo_set", calendar, "RDCL.EVO_SET", rest)
    }

    /// Update an existing Event: same Schedule, new summary and LAST-MODIFIED.
    pub fn evt_set(&mut self, rng: &mut Rng) -> Request {
        let calendar = self.calendar(rng);
        let sample = self.live_sample(rng, calendar);
        let sequence = self.next_sequence();
        let last_modified = Self::last_modified_at(sequence);

        let mut rest = vec![sample.uid.clone()];

        rest.extend(sample.properties.iter().map(|property| {
            if property.starts_with("LAST-MODIFIED") {
                last_modified.clone()
            } else if property.starts_with("SUMMARY") {
                format!("SUMMARY:Updated by bench {sequence}")
            } else {
                property.clone()
            }
        }));

        Self::request("evt_set", calendar, "RDCL.EVT_SET", rest)
    }

    /// Delete a seeded Override. Returns `None` once all sampled Overrides are gone.
    pub fn evo_del(&mut self, rng: &mut Rng) -> Option<Request> {
        let start = rng.index(self.non_empty.len());

        for offset in 0..self.non_empty.len() {
            let calendar = self.non_empty[(start + offset) % self.non_empty.len()];

            for sample in &calendar.samples {
                for date in &sample.override_dates {
                    let key = (sample.uid.clone(), date.clone());

                    if self.deleted_overrides.insert(key) {
                        return Some(Self::request(
                            "evo_del",
                            calendar,
                            "RDCL.EVO_DEL",
                            vec![sample.uid.clone(), date.clone()],
                        ));
                    }
                }
            }
        }

        None
    }

    /// Delete a sampled Event. Returns `None` once all sampled Events are gone.
    pub fn evt_del(&mut self, rng: &mut Rng) -> Option<Request> {
        let start = rng.index(self.non_empty.len());

        for offset in 0..self.non_empty.len() {
            let calendar = self.non_empty[(start + offset) % self.non_empty.len()];

            for sample in &calendar.samples {
                if self.deleted_events.insert(sample.uid.clone()) {
                    return Some(Self::request(
                        "evt_del",
                        calendar,
                        "RDCL.EVT_DEL",
                        vec![sample.uid.clone()],
                    ));
                }
            }
        }

        None
    }

    /// Prune one sampled Event's Overrides from the year before "now".
    pub fn evo_prune(&mut self, rng: &mut Rng) -> Option<Request> {
        let start = rng.index(self.non_empty.len());

        for offset in 0..self.non_empty.len() {
            let calendar = self.non_empty[(start + offset) % self.non_empty.len()];

            for sample in &calendar.samples {
                if sample.override_count > 0 && self.pruned_events.insert(sample.uid.clone()) {
                    return Some(Self::request(
                        "evo_prune",
                        calendar,
                        "RDCL.EVO_PRUNE",
                        vec![
                            sample.uid.clone(),
                            format_utc(NOW - 365 * DAY),
                            format_utc(NOW),
                        ],
                    ));
                }
            }
        }

        None
    }

    /// Prune Events that ended in one past year, Calendar by Calendar, 2016 to 2025.
    pub fn evt_prune(&mut self) -> Option<Request> {
        const YEAR_STARTS: [i64; 11] = [
            1_451_606_400,
            1_483_228_800,
            1_514_764_800,
            1_546_300_800,
            1_577_836_800,
            1_609_459_200,
            1_640_995_200,
            1_672_531_200,
            1_704_067_200,
            1_735_689_600,
            1_767_225_600,
        ];

        let calendar_count = self.non_empty.len();

        let windows = self.prune_windows.get_or_insert_with(|| {
            (0..calendar_count)
                .flat_map(|calendar| {
                    YEAR_STARTS
                        .windows(2)
                        .map(move |years| (calendar, years[0]))
                })
                .rev()
                .collect()
        });

        let (calendar_index, from) = windows.pop()?;
        let calendar = self.non_empty[calendar_index];

        Some(Self::request(
            "evt_prune",
            calendar,
            "RDCL.EVT_PRUNE",
            vec![format_utc(from), format_utc(from + 365 * DAY)],
        ))
    }

    /// Remove an Override this run created, or a seeded one if there are none.
    pub fn mixed_delete(&mut self, rng: &mut Rng) -> Option<Request> {
        if let Some((key, uid, date)) = self.created_overrides.pop() {
            let calendar = self
                .non_empty
                .iter()
                .find(|calendar| calendar.key == key)
                .copied()?;

            return Some(Self::request(
                "evo_del",
                calendar,
                "RDCL.EVO_DEL",
                vec![uid, date],
            ));
        }

        self.evo_del(rng)
    }
}
