use std::str::FromStr;

use nom::branch::alt;
use nom::combinator::{all_consuming, map, recognize};
use nom::error::context;
use nom::multi::separated_list0;
use nom::sequence::preceded;
use nom::Parser;

mod dtend;
mod dtstart;
mod duration;
mod exdate;
mod exrule;
mod rdate;
mod rrule;

mod categories;
mod class;
mod geo;
mod location_type;
mod related_to;

mod passive;

use crate::grammar::{wsp, wsp_1_1};

pub use dtend::{DTEndProperty, DTEndPropertyParams};
pub use dtstart::{DTStartProperty, DTStartPropertyParams};
pub use duration::{DurationProperty, DurationPropertyParams};
pub use exdate::{ExDateProperty, ExDatePropertyParams};
pub use exrule::{ExRuleProperty, ExRulePropertyParams};
pub use rdate::{RDateProperty, RDatePropertyParams};
pub use rrule::{RRuleProperty, RRulePropertyParams};

pub use categories::{CategoriesProperty, CategoriesPropertyParams};
pub use class::{ClassProperty, ClassPropertyParams};
pub use geo::{GeoProperty, GeoPropertyParams};
pub use location_type::{LocationTypeProperty, LocationTypePropertyParams};
pub use related_to::{RelatedToProperty, RelatedToPropertyParams};

use crate::content_line::ContentLine;

pub use passive::PassiveProperty;

use crate::properties::last_modified::LastModifiedProperty;
use crate::properties::uid::UIDProperty;

use serde::{Deserialize, Serialize};

use crate::{
    convert_error, ICalendarEntity, ParserContext, ParserInput, ParserResult, RenderingContext,
};

#[derive(Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub enum EventProperty {
    UID(UIDProperty),
    LastModified(LastModifiedProperty),
    DTStart(DTStartProperty),
    DTEnd(DTEndProperty),
    ExDate(ExDateProperty),
    RDate(RDateProperty),
    Duration(DurationProperty),
    RRule(RRuleProperty),
    ExRule(ExRuleProperty),
    Categories(CategoriesProperty),
    LocationType(LocationTypeProperty),
    Class(ClassProperty),
    Geo(GeoProperty),
    RelatedTo(RelatedToProperty),
    Passive(PassiveProperty),
}

/// The property names that `EventProperty::parse_ical` accepts, apart from X-names.
/// Any X-name is a `PassiveProperty::X`, so a head parser must match X-names separately.
#[allow(dead_code)]
pub(crate) const EVENT_PROPERTY_NAMES: &[&str] = &[
    "UID",
    "LAST-MODIFIED",
    "DTSTART",
    "DTEND",
    "EXDATE",
    "RDATE",
    "DURATION",
    "RRULE",
    "EXRULE",
    "CATEGORIES",
    "LOCATION-TYPE",
    "CLASS",
    "GEO",
    "RELATED-TO",
    // `PassiveProperty` names.
    "CALSCALE",
    "METHOD",
    "PRODID",
    "VERSION",
    "ATTACH",
    "COMMENT",
    "PERCENT-COMPLETE",
    "PRIORITY",
    "STATUS",
    "COMPLETED",
    "DUE",
    "FREEBUSY",
    "TRANSP",
    "TZID",
    "TZNAME",
    "TZOFFSETFROM",
    "TZOFFSETTO",
    "TZURL",
    "ATTENDEE",
    "CONTACT",
    "ORGANIZER",
    "URL",
    "ACTION",
    "REPEAT",
    "TRIGGER",
    "CREATED",
    "DTSTAMP",
    "SEQUENCE",
    "REQUEST-STATUS",
    "XML",
    "TZUNTIL",
    "TZID-ALIAS-OF",
    "BUSYTYPE",
    "NAME",
    "REFRESH-INTERVAL",
    "SOURCE",
    "COLOR",
    "IMAGE",
    "CONFERENCE",
    "CALENDAR-ADDRESS",
    "PARTICIPANT-TYPE",
    "RESOURCE-TYPE",
    "STRUCTURED-DATA",
    "STYLED-DESCRIPTION",
    "ACKNOWLEDGED",
    "PROXIMITY",
    "CONCEPT",
    "LINK",
    "REFID",
    "DESCRIPTION",
    "SUMMARY",
    "LOCATION",
];

impl EventProperty {
    pub fn parser_context_property_lookahead(input: ParserInput) -> ParserResult<ParserInput> {
        // dbg!(&input.len(), &input.extra);
        context(
            "EVENT PARSER CONTEXT",
            preceded(
                wsp_1_1,
                alt((
                    recognize(ContentLine::parse_ical_for_property("UID")),
                    recognize(ContentLine::parse_ical_for_property("LAST-MODIFIED")),
                    recognize(ContentLine::parse_ical_for_property("DTSTART")),
                    recognize(ContentLine::parse_ical_for_property("DTEND")),
                    recognize(ContentLine::parse_ical_for_property("EXDATE")),
                    recognize(ContentLine::parse_ical_for_property("RDATE")),
                    recognize(ContentLine::parse_ical_for_property("DURATION")),
                    recognize(ContentLine::parse_ical_for_property("RRULE")),
                    recognize(ContentLine::parse_ical_for_property("EXRULE")),
                    recognize(ContentLine::parse_ical_for_property("CATEGORIES")),
                    recognize(ContentLine::parse_ical_for_property("LOCATION-TYPE")),
                    recognize(ContentLine::parse_ical_for_property("CLASS")),
                    recognize(ContentLine::parse_ical_for_property("GEO")),
                    recognize(ContentLine::parse_ical_for_property("RELATED-TO")),
                    recognize(PassiveProperty::parse_ical),
                )),
            ),
        )
        .parse(input)
    }
}

impl ICalendarEntity for EventProperty {
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        alt((
            map(UIDProperty::parse_ical, Self::UID),
            map(LastModifiedProperty::parse_ical, Self::LastModified),
            map(DTStartProperty::parse_ical, Self::DTStart),
            map(DTEndProperty::parse_ical, Self::DTEnd),
            map(ExDateProperty::parse_ical, Self::ExDate),
            map(RDateProperty::parse_ical, Self::RDate),
            map(DurationProperty::parse_ical, Self::Duration),
            map(RRuleProperty::parse_ical, Self::RRule),
            map(ExRuleProperty::parse_ical, Self::ExRule),
            map(CategoriesProperty::parse_ical, Self::Categories),
            map(LocationTypeProperty::parse_ical, Self::LocationType),
            map(ClassProperty::parse_ical, Self::Class),
            map(GeoProperty::parse_ical, Self::Geo),
            map(RelatedToProperty::parse_ical, Self::RelatedTo),
            map(PassiveProperty::parse_ical, Self::Passive),
        ))
        .parse(input)
    }

    fn render_ical_with_context(&self, _context: Option<&RenderingContext>) -> String {
        match self {
            Self::UID(property) => property.render_ical(),
            Self::LastModified(property) => property.render_ical(),
            Self::DTStart(property) => property.render_ical(),
            Self::DTEnd(property) => property.render_ical(),
            Self::ExDate(property) => property.render_ical(),
            Self::RDate(property) => property.render_ical(),
            Self::Duration(property) => property.render_ical(),
            Self::RRule(property) => property.render_ical(),
            Self::ExRule(property) => property.render_ical(),
            Self::Categories(property) => property.render_ical(),
            Self::LocationType(property) => property.render_ical(),
            Self::Class(property) => property.render_ical(),
            Self::Geo(property) => property.render_ical(),
            Self::RelatedTo(property) => property.render_ical(),
            Self::Passive(property) => property.render_ical(),
        }
    }
}

impl std::hash::Hash for EventProperty {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.render_ical().hash(state)
    }
}

impl std::str::FromStr for EventProperty {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let parser_result = all_consuming(Self::parse_ical)
            .parse(ParserInput::new_extra(input, ParserContext::Event));

        match parser_result {
            Ok((_remaining, value)) => Ok(value),

            Err(error) => {
                if let nom::Err::Error(error) = error {
                    Err(crate::convert_error(input, error))
                } else {
                    Err(error.to_string())
                }
            }
        }
    }
}

impl std::fmt::Display for EventProperty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.render_ical())
    }
}

#[derive(Debug, Eq, PartialEq, Clone, Serialize, Deserialize)]
pub struct EventProperties(pub Vec<EventProperty>);

impl FromStr for EventProperties {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let parsed_properties = all_consuming(separated_list0(wsp, EventProperty::parse_ical))
            .parse(ParserInput::new_extra(input, ParserContext::Event));

        match parsed_properties {
            Ok((_remaining, event_properties)) => Ok(EventProperties(event_properties)),

            Err(nom::Err::Error(error)) | Err(nom::Err::Failure(error)) => {
                Err(convert_error(input, error))
            }

            Err(error) => Err(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::{assert_parser_output, missing_variants};

    use std::collections::HashSet;
    use std::str::FromStr;

    #[test]
    fn parse_ical_fuzzing_hang_test() {
        /*
        let message: String = std::fs::read_to_string("./tests/fuzz_finds/hangs/id:000005,src:003038,time:3327034,execs:26454896,op:havoc,rep:2").unwrap();
        dbg!(EventProperties::from_str(message.as_str()));
        let message: String = std::fs::read_to_string("./tests/fuzz_finds/hangs/id:000065,src:004524,time:12952877,execs:78555536,op:havoc,rep:2").unwrap();
        dbg!(EventProperties::from_str(message.as_str()));
        */

        /*
        let paths = std::fs::read_dir("./tests/fuzz_finds/hangs/").unwrap();

        for path in paths {
            dbg!(&path);
            let path = path.unwrap().path();

            let message: String = std::fs::read_to_string(&path).unwrap();

            let (done_tx, done_rx) = std::sync::mpsc::channel();

            let handle = std::thread::spawn(move || {
                let _ = EventProperties::from_str(message.as_str());

                done_tx.send(()).expect("Unable to send completion signal");
            });

            match done_rx.recv_timeout(std::time::Duration::from_millis(1000)) {
                Ok(_) => handle.join().expect("Thread panicked"),
                Err(_) => panic!("Thread took too long -- hang file: {}", &path.display()),
            }
        }
        */
    }

    #[test]
    fn parse_ical() {
        assert_parser_output!(
            EventProperty::parse_ical(
                "DTSTART:19960401T150000Z DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                EventProperty::DTStart(
                    DTStartProperty::from_str("DTSTART:19960401T150000Z").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical("DTEND:19960401T150000Z DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                EventProperty::DTEnd(DTEndProperty::from_str("DTEND:19960401T150000Z").unwrap()),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical("RDATE:19960401T150000Z DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                EventProperty::RDate(RDateProperty::from_str("RDATE:19960401T150000Z").unwrap()),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical(
                "EXDATE:19960401T150000Z DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                EventProperty::ExDate(ExDateProperty::from_str("EXDATE:19960401T150000Z").unwrap()),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical("DURATION:PT1H0M0S DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                EventProperty::Duration(DurationProperty::from_str("DURATION:PT1H0M0S").unwrap()),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical("RRULE:FREQ=YEARLY;INTERVAL=2;BYMONTH=1;BYDAY=-1MO,SU;BYHOUR=8,9;BYMINUTE=30 DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                EventProperty::RRule(
                    RRuleProperty::from_str("RRULE:FREQ=YEARLY;INTERVAL=2;BYMONTH=1;BYDAY=-1MO,SU;BYHOUR=8,9;BYMINUTE=30").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical("EXRULE:FREQ=YEARLY;INTERVAL=2;BYMONTH=1;BYDAY=-1MO,SU;BYHOUR=8,9;BYMINUTE=30 DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                EventProperty::ExRule(
                    ExRuleProperty::from_str("EXRULE:FREQ=YEARLY;INTERVAL=2;BYMONTH=1;BYDAY=-1MO,SU;BYHOUR=8,9;BYMINUTE=30").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical(
                "CATEGORIES:APPOINTMENT,EDUCATION DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                EventProperty::Categories(
                    CategoriesProperty::from_str("CATEGORIES:APPOINTMENT,EDUCATION").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical(
                "LOCATION-TYPE:HOTEL,RESTRAUNT DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                EventProperty::LocationType(
                    LocationTypeProperty::from_str("LOCATION-TYPE:HOTEL,RESTRAUNT").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical("CLASS:PRIVATE DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                EventProperty::Class(ClassProperty::from_str("CLASS:PRIVATE").unwrap()),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical(
                "GEO:37.386013;-122.082932 DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                EventProperty::Geo(GeoProperty::from_str("GEO:37.386013;-122.082932").unwrap()),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical("RELATED-TO:jsmith.part7.19960817T083000.xyzMail@example.com DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                EventProperty::RelatedTo(
                    RelatedToProperty::from_str("RELATED-TO:jsmith.part7.19960817T083000.xyzMail@example.com").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical(ParserInput::new_extra(
                "DESCRIPTION:Description text TEST:ING DTSTART:19960401T150000Z",
                ParserContext::Event
            )),
            (
                " DTSTART:19960401T150000Z",
                EventProperty::Passive(
                    PassiveProperty::from_str("DESCRIPTION:Description text TEST:ING").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            EventProperty::parse_ical(
                "LAST-MODIFIED:19960401T080045Z DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                EventProperty::LastModified(
                    LastModifiedProperty::from_str("LAST-MODIFIED:19960401T080045Z").unwrap(),
                ),
            ),
        );
    }

    #[test]
    fn parse_ical_error() {
        let mut mapped_err_parser = crate::map_err(
            nom::bytes::complete::tag("-"),
            |mut error: crate::ParserError| {
                error.message = Some(String::from("TESTING SOMETHING"));

                error
            },
        );

        if let Err(nom::Err::Error(error)) = mapped_err_parser(":".into()) {
            assert_eq!(error.message, Some(String::from("TESTING SOMETHING")));
        } else {
            panic!("Expected map_err to return transformed nom::Err::Error(ParserError).");
        }

        let mut non_mapped_err_parser = crate::map_err(
            nom::combinator::cut(nom::bytes::complete::tag("-")),
            |mut error: crate::ParserError| {
                error.message = Some(String::from("TESTING SOMETHING"));

                error
            },
        );

        if let Err(nom::Err::Failure(error)) = non_mapped_err_parser(":".into()) {
            assert_eq!(error.message, Some(String::from("parse error Tag")));
        } else {
            panic!("Expected map_err to return non-transformed nom::Err::Error(ParserError).");
        }
    }

    #[test]
    fn event_properties_from_str_with_colon_inside_a_description() {
        assert_eq!(
            EventProperties::from_str("DESCRIPTION:Please note: bring a pen SUMMARY:Hi"),
            Ok(EventProperties(vec![
                EventProperty::Passive(
                    PassiveProperty::from_str("DESCRIPTION:Please note: bring a pen").unwrap()
                ),
                EventProperty::Passive(PassiveProperty::from_str("SUMMARY:Hi").unwrap()),
            ])),
        );
    }

    // ADR 0002: text that contains a known property head splits into two properties.
    #[test]
    fn event_properties_from_str_with_property_head_inside_a_description() {
        assert_eq!(
            EventProperties::from_str("DESCRIPTION:Bring CLASS:PUBLIC SUMMARY:Hi"),
            Ok(EventProperties(vec![
                EventProperty::Passive(PassiveProperty::from_str("DESCRIPTION:Bring").unwrap()),
                EventProperty::Class(ClassProperty::from_str("CLASS:PUBLIC").unwrap()),
                EventProperty::Passive(PassiveProperty::from_str("SUMMARY:Hi").unwrap()),
            ])),
        );
    }

    #[test]
    fn event_properties_from_str_with_invalid_property_params_inside_a_description() {
        assert_eq!(
            EventProperties::from_str("DESCRIPTION:a CLASS;foo:bar"),
            Ok(EventProperties(vec![EventProperty::Passive(
                PassiveProperty::from_str("DESCRIPTION:a CLASS;foo:bar").unwrap()
            )])),
        );
    }

    crate::tests::define_variant_names!(
        EventProperty,
        EVENT_VARIANTS,
        event_variant_of,
        [
            UID,
            LastModified,
            DTStart,
            DTEnd,
            ExDate,
            RDate,
            Duration,
            RRule,
            ExRule,
            Categories,
            LocationType,
            Class,
            Geo,
            RelatedTo,
            Passive,
        ]
    );

    crate::tests::define_variant_names!(
        PassiveProperty,
        PASSIVE_VARIANTS,
        passive_variant_of,
        [
            Calscale,
            Method,
            Prodid,
            Version,
            Attach,
            Comment,
            PercentComplete,
            Priority,
            Status,
            Completed,
            Due,
            Freebusy,
            Transp,
            Tzid,
            Tzname,
            Tzoffsetfrom,
            Tzoffsetto,
            Tzurl,
            Attendee,
            Contact,
            Organizer,
            Url,
            Action,
            Repeat,
            Trigger,
            Created,
            Dtstamp,
            Sequence,
            RequestStatus,
            Xml,
            Tzuntil,
            TzidAliasOf,
            Busytype,
            Name,
            RefreshInterval,
            Source,
            Color,
            Image,
            Conference,
            CalendarAddress,
            ParticipantType,
            ResourceType,
            StructuredData,
            StyledDescription,
            Acknowledged,
            Proximity,
            Concept,
            Link,
            Refid,
            Description,
            Summary,
            Location,
            X,
        ]
    );

    fn sample_value(property_name: &str) -> &'static str {
        match property_name {
            "LAST-MODIFIED" | "DTSTART" | "DTEND" | "EXDATE" | "RDATE" => "19960401T150000Z",
            "DURATION" => "PT1H",
            "RRULE" | "EXRULE" => "FREQ=DAILY;INTERVAL=1",
            "LOCATION-TYPE" => "HOTEL",
            "CLASS" => "PUBLIC",
            "GEO" => "48.85299;2.36885",
            _ => "value",
        }
    }

    // Each name must parse to its own variant, and every variant must be reached. So a variant
    // that `parse_ical` accepts fails this test until its name is in `EVENT_PROPERTY_NAMES`.
    #[test]
    fn event_property_names_cover_every_variant() {
        let mut seen_event_variants = HashSet::new();
        let mut seen_passive_variants = HashSet::new();

        let inputs = EVENT_PROPERTY_NAMES
            .iter()
            .map(|name| format!("{name}:{}", sample_value(name)))
            .chain(std::iter::once(String::from("X-NAME:value")));

        for input in inputs {
            let property = EventProperty::from_str(&input)
                .unwrap_or_else(|error| panic!("{input} does not parse: {error}"));

            assert_eq!(property.render_ical(), input);

            seen_event_variants.insert(event_variant_of(&property));

            if let EventProperty::Passive(passive_property) = &property {
                seen_passive_variants.insert(passive_variant_of(passive_property));
            }
        }

        assert_eq!(
            missing_variants(EVENT_VARIANTS, &seen_event_variants),
            Vec::<&str>::new(),
        );

        assert_eq!(
            missing_variants(PASSIVE_VARIANTS, &seen_passive_variants),
            Vec::<&str>::new(),
        );
    }
}
