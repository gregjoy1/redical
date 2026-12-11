use crate::core::{
    Calendar, Event, EventOccurrenceOverride, IndexedConclusion, InvertedCalendarIndexTerm,
};

pub fn build_test_calendar() -> Calendar {
    let mut calendar = Calendar::new(String::from("LOAD_TEST_UID"));

    let mut event = Event::parse_ical(
        "EVENT_UID",
        "RRULE:FREQ=WEEKLY;UNTIL=19700101T000500Z;INTERVAL=1 \
         CLASS:PUBLIC CATEGORIES:CATEGORY_ONE \
         DTSTART:19700101T000500Z \
         LAST-MODIFIED:19700101T010500Z",
    )
    .unwrap();

    let event_override = EventOccurrenceOverride::parse_ical(
        "19700101T000500Z",
        "CLASS:PRIVATE \
         CATEGORIES:\"CATEGORY THREE\",CATEGORY_ONE,CATEGORY_TWO \
         LAST-MODIFIED:19700101T020500Z",
    )
    .unwrap();

    event.override_occurrence(&event_override, true).unwrap();
    event.validate().unwrap();

    calendar.insert_event(event);
    calendar.validate_and_rebuild_indexes().unwrap();

    calendar
}

/// One Event with every indexed property and an Override at 19700108T000500Z that changes each
/// of them, plus a second Event that shares some terms.
pub fn build_indexed_test_calendar() -> Calendar {
    let mut calendar = Calendar::new(String::from("INDEXED_TEST_UID"));

    let mut event = Event::parse_ical(
        "EVENT_UID",
        "RRULE:FREQ=WEEKLY;COUNT=10;INTERVAL=1 \
         DTSTART:19700101T000500Z \
         CLASS:PUBLIC \
         CATEGORIES:CATEGORY_ONE,CATEGORY_TWO \
         RELATED-TO;RELTYPE=PARENT:PARENT_UID \
         LOCATION-TYPE:ONLINE \
         GEO:51.5;-0.1 \
         LAST-MODIFIED:19700101T010500Z",
    )
    .unwrap();

    let event_override = EventOccurrenceOverride::parse_ical(
        "19700108T000500Z",
        "CLASS:PRIVATE \
         CATEGORIES:CATEGORY_THREE \
         RELATED-TO;RELTYPE=CHILD:CHILD_UID \
         LOCATION-TYPE:IN-PERSON \
         GEO:48.8;2.3 \
         LAST-MODIFIED:19700101T020500Z",
    )
    .unwrap();

    event.override_occurrence(&event_override, true).unwrap();

    calendar.insert_event(event);

    calendar.insert_event(
        Event::parse_ical(
            "OTHER_EVENT_UID",
            "DTSTART:19700101T000500Z CATEGORIES:CATEGORY_ONE GEO:51.5;-0.1 \
             LAST-MODIFIED:19700101T010500Z",
        )
        .unwrap(),
    );

    calendar.validate_and_rebuild_indexes().unwrap();

    calendar
}

/// `build_indexed_test_calendar` with two more Overrides on EVENT_UID, stored one at a time.
pub fn build_indexed_test_calendar_with_overrides() -> Calendar {
    let mut calendar = build_indexed_test_calendar();

    add_test_override(
        &mut calendar,
        "EVENT_UID",
        "19700115T000500Z",
        "CATEGORIES:CATEGORY_ONE RELATED-TO;RELTYPE=X-BOOKED:BOOKED_UID GEO:;",
    );

    add_test_override(
        &mut calendar,
        "EVENT_UID",
        "19700122T000500Z",
        "CLASS:PRIVATE LOCATION-TYPE:ONLINE,IN-PERSON",
    );

    calendar
}

/// Stores an Override on the Event, updating the indexes, to set up a test.
pub fn add_test_override(calendar: &mut Calendar, event_uid: &str, date_string: &str, ical: &str) {
    let event_occurrence_override = EventOccurrenceOverride::parse_ical(
        date_string,
        format!("{ical} LAST-MODIFIED:19700101T020500Z").as_str(),
    )
    .unwrap();

    let timestamp = event_occurrence_override.get_dtstart_timestamp().unwrap();

    let update_indexes = calendar.indexes_active;

    calendar
        .change_event_overrides(event_uid, &[timestamp], |event| {
            event.override_occurrence(&event_occurrence_override, update_indexes)
        })
        .unwrap();
}

/// Asserts that no Event has an index, as when the Calendar's indexes are disabled.
pub fn assert_no_event_indexes(calendar: &Calendar, context: &str) {
    for (event_uid, event) in &calendar.events {
        assert!(!event.has_any_index(), "{context}: Event {event_uid}");
    }
}

/// Asserts that the Events' and the Calendar's indexes equal a rebuild from scratch.
pub fn assert_indexes_match_a_full_rebuild(calendar: &Calendar) {
    assert_indexes_match_a_full_rebuild_of(calendar, calendar.clone());
}

/// Asserts that the Events' and the Calendar's indexes equal a rebuild from scratch of `source`.
pub fn assert_indexes_match_a_full_rebuild_of(calendar: &Calendar, source: Calendar) {
    let mut rebuilt = source;

    // Disabling clears every index, so the rebuild builds each one from scratch.
    rebuilt.disable_indexes();
    rebuilt.validate_and_rebuild_indexes().unwrap();

    for (event_uid, event) in &calendar.events {
        assert_eq!(event, &rebuilt.events[event_uid], "Event {event_uid}");
    }

    assert_eq!(index_contents(calendar), index_contents(&rebuilt));

    // A rebuild makes no empty terms, so equal term counts mean none are left behind.
    let term_counts = |calendar: &Calendar| {
        [
            calendar.indexed_categories.len(),
            calendar.indexed_location_type.len(),
            calendar.indexed_related_to.len(),
            calendar.indexed_class.len(),
            calendar.indexed_geo.coords.size(),
        ]
    };

    assert_eq!(term_counts(calendar), term_counts(&rebuilt));
}

/// Points into each of EVENT_UID's indexes. The address moves with the index, so it is unchanged
/// while the Event keeps the index, and changes when the index is built again.
pub fn event_index_addresses(calendar: &Calendar) -> [*const IndexedConclusion; 5] {
    let event = &calendar.events["EVENT_UID"];

    [
        event
            .indexed_categories
            .as_ref()
            .unwrap()
            .terms
            .values()
            .next()
            .unwrap(),
        event
            .indexed_location_type
            .as_ref()
            .unwrap()
            .terms
            .values()
            .next()
            .unwrap(),
        event
            .indexed_related_to
            .as_ref()
            .unwrap()
            .terms
            .values()
            .next()
            .unwrap(),
        event
            .indexed_geo
            .as_ref()
            .unwrap()
            .terms
            .values()
            .next()
            .unwrap(),
        event
            .indexed_class
            .as_ref()
            .unwrap()
            .terms
            .values()
            .next()
            .unwrap(),
    ]
}

/// Lists every Calendar index entry as `index term event conclusion`, sorted, with exceptions
/// sorted. An empty term lists nothing, as a rebuild never makes one.
pub fn index_contents(calendar: &Calendar) -> Vec<String> {
    let mut contents = Vec::new();

    let mut push_term = |index: &str, term: String, term_events: &InvertedCalendarIndexTerm| {
        for (event_uid, conclusion) in &term_events.events {
            contents.push(format!(
                "{index} {term} {event_uid} {}",
                describe_conclusion(conclusion)
            ));
        }
    };

    for (term, term_events) in calendar.indexed_categories.iter() {
        push_term("categories", term.to_string(), term_events);
    }

    for (term, term_events) in calendar.indexed_location_type.iter() {
        push_term("location_type", term.to_string(), term_events);
    }

    for (term, term_events) in calendar.indexed_related_to.iter() {
        push_term("related_to", format!("{term:?}"), term_events);
    }

    for (term, term_events) in calendar.indexed_class.iter() {
        push_term("class", term.to_string(), term_events);
    }

    for entry in calendar.indexed_geo.coords.iter() {
        push_term("geo", entry.geom().to_string(), &entry.data);
    }

    contents.sort();

    contents
}

fn describe_conclusion(conclusion: &IndexedConclusion) -> String {
    let (kind, exceptions) = match conclusion {
        IndexedConclusion::Include(exceptions) => ("Include", exceptions),
        IndexedConclusion::Exclude(exceptions) => ("Exclude", exceptions),
    };

    let mut exceptions: Vec<i64> = exceptions.iter().flatten().copied().collect();

    exceptions.sort();

    format!("{kind}{exceptions:?}")
}

/// Builds a Calendar that holds every serialized property type at least once, in both events and
/// overrides. Each set holds one item and each property at most one X-param, because sets and
/// param maps serialize in hash order, which changes between runs.
pub fn build_raw_dump_fixture_calendar() -> Calendar {
    let mut calendar = Calendar::new(String::from("RAW_DUMP_FIXTURE_UID"));

    let mut event_with_dtend = Event::parse_ical(
        "EVENT_WITH_DTEND_UID",
        "DTSTART;TZID=Europe/Paris:19700101T100000 \
         DTEND;TZID=Europe/Paris:19700101T110000 \
         RRULE:FREQ=WEEKLY;UNTIL=19700301T090000Z;INTERVAL=1;BYDAY=TH \
         EXRULE:FREQ=MONTHLY;COUNT=2;INTERVAL=1 \
         RDATE;TZID=Europe/Paris:19700115T100000,19700116T100000 \
         EXDATE;VALUE=DATE-TIME:19700108T090000Z \
         CLASS:PUBLIC \
         CATEGORIES;LANGUAGE=en:CATEGORY_ONE,CATEGORY_TWO \
         GEO:51.5074;-0.1278 \
         LOCATION-TYPE:ONLINE,PHYSICAL \
         RELATED-TO;RELTYPE=PARENT:PARENT_UID \
         DESCRIPTION;LANGUAGE=en:Event description \
         X-CUSTOM;X-PARAM=one:Custom value \
         LAST-MODIFIED:19700101T010500Z",
    )
    .unwrap();

    let dtend_override = EventOccurrenceOverride::parse_ical(
        "19700101T090000Z",
        "DTSTART:19700101T090000Z \
         DTEND:19700101T093000Z \
         CLASS:PRIVATE \
         CATEGORIES:\"CATEGORY THREE\" \
         GEO:48.8566;2.3522 \
         LOCATION-TYPE;X-ZONE=eu:HYBRID \
         RELATED-TO:OVERRIDE_PARENT_UID \
         SUMMARY:Override summary \
         X-OVERRIDE-NOTE:Override note \
         LAST-MODIFIED:19700101T020500Z",
    )
    .unwrap();

    event_with_dtend
        .override_occurrence(&dtend_override, true)
        .unwrap();

    event_with_dtend.validate().unwrap();

    let mut event_with_duration = Event::parse_ical(
        "EVENT_WITH_DURATION_UID",
        "DTSTART:19700101T120000Z \
         DURATION:PT1H30M \
         RDATE:19700102T120000Z \
         EXDATE:19700102T120000Z \
         LOCATION:Somewhere \
         LAST-MODIFIED:19700101T030500Z",
    )
    .unwrap();

    let duration_override = EventOccurrenceOverride::parse_ical(
        "19700101T120000Z",
        "DURATION;X-REASON=overrun:PT2H \
         COMMENT:Override comment \
         LAST-MODIFIED:19700101T040500Z",
    )
    .unwrap();

    event_with_duration
        .override_occurrence(&duration_override, true)
        .unwrap();

    event_with_duration.validate().unwrap();

    calendar.insert_event(event_with_dtend);
    calendar.insert_event(event_with_duration);
    calendar.validate_and_rebuild_indexes().unwrap();

    calendar
}

pub fn fixture_path(filename: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("tests")
        .join("fixtures")
        .join(filename)
}
