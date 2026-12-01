use itertools::Itertools;

use nom::branch::alt;
use nom::combinator::{cut, map, opt, recognize};
use nom::error::context;
use nom::multi::separated_list1;
use nom::sequence::{pair, preceded};
use nom::Parser;

use crate::grammar::{colon, comma, iana_token, param_value, semicolon, tag, x_name};

use crate::properties::{
    define_property_params_ical_parser, ICalendarProperty, ICalendarPropertyParams,
};

use crate::content_line::{ContentLine, ContentLineParams};

use crate::values::class::ClassValue;

use serde::{Deserialize, Serialize};

use crate::{
    impl_icalendar_entity_traits, ICalendarEntity, ParserInput, ParserResult, RenderingContext,
};

use std::collections::HashMap;

#[derive(Debug, Clone, Eq, PartialEq, Default, Serialize, Deserialize)]
pub struct ClassPropertyParams {
    pub other: HashMap<String, String>,
}

impl ICalendarEntity for ClassPropertyParams {
    define_property_params_ical_parser!(
        ClassPropertyParams,
        (
            pair(
                alt((x_name, iana_token)),
                cut(preceded(
                    tag("="),
                    recognize(separated_list1(comma, param_value))
                ))
            ),
            |params: &mut ClassPropertyParams, (key, value): (ParserInput, ParserInput)| params
                .other
                .insert(key.to_string(), value.to_string()),
        ),
    );

    fn render_ical_with_context(&self, context: Option<&RenderingContext>) -> String {
        self.to_content_line_params_with_context(context)
            .render_ical()
    }
}

impl ICalendarPropertyParams for ClassPropertyParams {
    /// Build a `ContentLineParams` instance with consideration to the optionally provided
    /// `RenderingContext`.
    fn to_content_line_params_with_context(
        &self,
        _context: Option<&RenderingContext>,
    ) -> ContentLineParams {
        let mut content_line_params = ContentLineParams::default();

        for (key, value) in self.other.clone().into_iter().sorted() {
            content_line_params.insert(key.to_owned(), value.to_owned());
        }

        content_line_params
    }
}

impl From<ClassPropertyParams> for ContentLineParams {
    fn from(class_params: ClassPropertyParams) -> Self {
        ContentLineParams::from(&class_params)
    }
}

// Classification
//
// Property Name:  CLASS
//
// Purpose:  This property defines the access classification for a
//    calendar component.
//
// Value Type:  TEXT
//
// Property Parameters:  IANA and non-standard property parameters can
//    be specified on this property.
//
// Conformance:  The property can be specified once in a "VEVENT",
//    "VTODO", or "VJOURNAL" calendar components.
//
// Format Definition:  This property is defined by the following
//    notation:
//
//     class      = "CLASS" classparam ":" classvalue CRLF
//
//     classparam = *(";" other-param)
//
//     classvalue = "PUBLIC" / "PRIVATE" / "CONFIDENTIAL" / iana-token
//                / x-name
//     ;Default is PUBLIC
//
// Example:  The following is an example of this property:
//
//     CLASS:PUBLIC
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct ClassProperty {
    pub params: ClassPropertyParams,
    pub class: ClassValue,
}

impl ICalendarEntity for ClassProperty {
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        context(
            "CLASS",
            preceded(
                tag("CLASS"),
                cut(map(
                    pair(
                        opt(ClassPropertyParams::parse_ical),
                        preceded(colon, ClassValue::parse_ical),
                    ),
                    |(params, class)| ClassProperty {
                        params: params.unwrap_or(ClassPropertyParams::default()),
                        class,
                    },
                )),
            ),
        )
        .parse(input)
    }

    fn render_ical_with_context(&self, context: Option<&RenderingContext>) -> String {
        self.to_content_line_with_context(context).render_ical()
    }
}

impl ICalendarProperty for ClassProperty {
    /// Build a `ContentLineParams` instance with consideration to the optionally provided
    /// `RenderingContext`.
    fn to_content_line_with_context(&self, _context: Option<&RenderingContext>) -> ContentLine {
        ContentLine::from((
            "CLASS",
            (
                ContentLineParams::from(&self.params),
                self.class.to_string(),
            ),
        ))
    }
}

impl std::hash::Hash for ClassProperty {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.render_ical().hash(state)
    }
}

impl_icalendar_entity_traits!(ClassProperty);

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::assert_parser_output;

    #[test]
    fn parse_ical() {
        assert_parser_output!(
            ClassProperty::parse_ical("CLASS:PRIVATE DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                ClassProperty {
                    params: ClassPropertyParams::default(),
                    class: ClassValue::Private,
                },
            ),
        );

        assert_parser_output!(
            ClassProperty::parse_ical("CLASS:X-HIDDEN".into()),
            (
                "",
                ClassProperty {
                    params: ClassPropertyParams::default(),
                    class: ClassValue::XName(String::from("X-HIDDEN")),
                },
            ),
        );

        assert_parser_output!(
            ClassProperty::parse_ical("CLASS;X-TEST=X_VALUE;TEST=VALUE:IANA-TOKEN".into()),
            (
                "",
                ClassProperty {
                    params: ClassPropertyParams {
                        other: HashMap::from([
                            (String::from("X-TEST"), String::from("X_VALUE")),
                            (String::from("TEST"), String::from("VALUE")),
                        ]),
                    },
                    class: ClassValue::IanaToken(String::from("IANA-TOKEN")),
                },
            ),
        );

        assert!(ClassProperty::parse_ical(":".into()).is_err());
    }

    #[test]
    fn render_ical() {
        assert_eq!(
            ClassProperty {
                params: ClassPropertyParams::default(),
                class: ClassValue::Private,
            }
            .render_ical(),
            String::from("CLASS:PRIVATE"),
        );

        assert_eq!(
            ClassProperty {
                params: ClassPropertyParams::default(),
                class: ClassValue::XName(String::from("X-HIDDEN")),
            }
            .render_ical(),
            String::from("CLASS:X-HIDDEN"),
        );

        assert_eq!(
            ClassProperty {
                params: ClassPropertyParams {
                    other: HashMap::from([
                        (String::from("X-TEST"), String::from("X_VALUE")),
                        (String::from("TEST"), String::from("VALUE")),
                    ]),
                },
                class: ClassValue::IanaToken(String::from("IANA-TOKEN")),
            }
            .render_ical(),
            String::from("CLASS;TEST=VALUE;X-TEST=X_VALUE:IANA-TOKEN"),
        );
    }
}
