use crate::core::{Calendar, Event, EventOccurrenceOverride};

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
