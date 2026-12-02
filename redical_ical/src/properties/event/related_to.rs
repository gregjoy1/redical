use itertools::Itertools;

use nom::branch::alt;
use nom::combinator::{cut, map, opt, recognize};
use nom::error::context;
use nom::multi::separated_list1;
use nom::sequence::{pair, preceded};
use nom::Parser;

use crate::values::reltype::Reltype;
use crate::values::text::Text;

use crate::grammar::{colon, comma, iana_token, param_value, semicolon, tag, x_name};

use crate::properties::{
    define_property_params_ical_parser, ICalendarProperty, ICalendarPropertyParams,
};

use crate::content_line::{ContentLine, ContentLineParams};

use serde::{Deserialize, Serialize};

use crate::{
    impl_icalendar_entity_traits, ICalendarEntity, ParserInput, ParserResult, RenderingContext,
};

use std::collections::HashMap;

#[derive(Debug, Clone, Eq, PartialEq, Default, Serialize, Deserialize)]
pub struct RelatedToPropertyParams {
    pub reltype: Option<Reltype>,
    pub other: HashMap<String, String>,
}

impl ICalendarEntity for RelatedToPropertyParams {
    define_property_params_ical_parser!(
        RelatedToPropertyParams,
        (
            pair(tag("RELTYPE"), cut(preceded(tag("="), Reltype::parse_ical))),
            |params: &mut RelatedToPropertyParams, (_key, reltype): (ParserInput, Reltype)| {
                params.reltype = Some(reltype)
            },
        ),
        (
            pair(
                alt((x_name, iana_token)),
                cut(preceded(
                    tag("="),
                    recognize(separated_list1(comma, param_value))
                ))
            ),
            |params: &mut RelatedToPropertyParams, (key, value): (ParserInput, ParserInput)| params
                .other
                .insert(key.to_string(), value.to_string()),
        ),
    );

    fn render_ical_with_context(&self, context: Option<&RenderingContext>) -> String {
        self.to_content_line_params_with_context(context)
            .render_ical()
    }
}

impl ICalendarPropertyParams for RelatedToPropertyParams {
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

        if let Some(reltype) = self.reltype.as_ref() {
            content_line_params.insert(String::from("RELTYPE"), reltype.render_ical());
        }

        content_line_params
    }
}

impl From<RelatedToPropertyParams> for ContentLineParams {
    fn from(related_to_params: RelatedToPropertyParams) -> Self {
        ContentLineParams::from(&related_to_params)
    }
}

// Related To
//
// Property Name:  RELATED-TO
//
// Purpose:  This property is used to represent a relationship or
//    reference between one calendar component and another.
//
// Value Type:  TEXT
//
// Property Parameters:  IANA, non-standard, and relationship type
//    property parameters can be specified on this property.
//
// Conformance:  This property can be specified in the "VEVENT",
//    "VTODO", and "VJOURNAL" calendar components.
//
// Format Definition:  This property is defined by the following
//    notation:
//
//     related    = "RELATED-TO" relparam ":" text CRLF
//
//     relparam   = *(
//                ;
//                ; The following is OPTIONAL,
//                ; but MUST NOT occur more than once.
//                ;
//                (";" reltypeparam) /
//                ;
//                ; The following is OPTIONAL,
//                ; and MAY occur more than once.
//                ;
//                (";" other-param)
//                ;
//                )
//
//    The following is an example of this property:
//
//     RELATED-TO:jsmith.part7.19960817T083000.xyzMail@example.com
//
//     RELATED-TO:19960401-080045-4000F192713-0052@example.com
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct RelatedToProperty {
    pub params: RelatedToPropertyParams,
    pub uid: Text,
}

impl ICalendarEntity for RelatedToProperty {
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        context(
            "RELATED-TO",
            preceded(
                tag("RELATED-TO"),
                cut(map(
                    pair(
                        opt(RelatedToPropertyParams::parse_ical),
                        preceded(colon, Text::parse_ical),
                    ),
                    |(params, uid)| RelatedToProperty {
                        params: params.unwrap_or(RelatedToPropertyParams::default()),
                        uid,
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

impl RelatedToProperty {
    /// Returns the RELTYPE for this property, if not present we return the default
    /// `Reltype::Parent`.
    pub fn get_reltype(&self) -> Reltype {
        self.params.reltype.to_owned().unwrap_or(Reltype::Parent)
    }

    /// Returns a tuple pair comprised of the RELTYPE and UID defined in this property.
    /// If RELTYPE is not defined, we use the default `Reltype::Parent`.
    // Index rebuilds call this for every RELATED-TO of every Override, so it renders each part
    // straight into its own String instead of cloning and formatting it.
    pub fn to_reltype_uid_pair(&self) -> (String, String) {
        let reltype = match &self.params.reltype {
            Some(reltype) => reltype.render_ical(),
            None => Reltype::Parent.render_ical(),
        };

        (reltype, self.uid.0.clone())
    }
}

impl ICalendarProperty for RelatedToProperty {
    /// Build a `ContentLineParams` instance with consideration to the optionally provided
    /// `RenderingContext`.
    fn to_content_line_with_context(&self, _context: Option<&RenderingContext>) -> ContentLine {
        ContentLine::from((
            "RELATED-TO",
            (ContentLineParams::from(&self.params), self.uid.to_string()),
        ))
    }
}

impl std::hash::Hash for RelatedToProperty {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.render_ical().hash(state)
    }
}

impl_icalendar_entity_traits!(RelatedToProperty);

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::assert_parser_output;

    #[test]
    fn parse_ical() {
        assert_parser_output!(
            RelatedToProperty::parse_ical(
                "RELATED-TO:jsmith.part7.19960817T083000.xyzMail@example.com DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                RelatedToProperty {
                    params: RelatedToPropertyParams::default(),
                    uid: Text(String::from("jsmith.part7.19960817T083000.xyzMail@example.com")),
                },
            ),
        );

        assert_parser_output!(
            RelatedToProperty::parse_ical("RELATED-TO;RELTYPE=CHILD;X-TEST=X_VALUE;TEST=VALUE:19960401-080045-4000F192713-0052@example.com".into()),
            (
                "",
                RelatedToProperty {
                    params: RelatedToPropertyParams {
                        reltype: Some(Reltype::Child),
                        other: HashMap::from([
                            (String::from("X-TEST"), String::from("X_VALUE")),
                            (String::from("TEST"), String::from("VALUE")),
                        ]),
                    },
                    uid: Text(String::from("19960401-080045-4000F192713-0052@example.com")),
                },
            ),
        );

        assert!(RelatedToProperty::parse_ical(":".into()).is_err());
    }

    #[test]
    fn render_ical() {
        assert_eq!(
            RelatedToProperty {
                params: RelatedToPropertyParams::default(),
                uid: Text(String::from(
                    "jsmith.part7.19960817T083000.xyzMail@example.com"
                )),
            }
            .render_ical(),
            String::from("RELATED-TO:jsmith.part7.19960817T083000.xyzMail@example.com"),
        );

        assert_eq!(
            RelatedToProperty {
                params: RelatedToPropertyParams {
                    reltype: Some(Reltype::Child),
                    other: HashMap::from([
                        (String::from("X-TEST"), String::from("X_VALUE")),
                        (String::from("TEST"), String::from("VALUE")),
                    ]),
                },
                uid: Text(String::from("19960401-080045-4000F192713-0052@example.com")),
            }.render_ical(),
            String::from("RELATED-TO;TEST=VALUE;X-TEST=X_VALUE;RELTYPE=CHILD:19960401-080045-4000F192713-0052@example.com"),
        );
    }

    #[test]
    fn to_reltype_uid_pair() {
        let pair = |reltype: Option<Reltype>| {
            RelatedToProperty {
                params: RelatedToPropertyParams {
                    reltype,
                    other: HashMap::new(),
                },
                uid: Text(String::from("UID")),
            }
            .to_reltype_uid_pair()
        };

        assert_eq!(pair(None), (String::from("PARENT"), String::from("UID")));
        assert_eq!(
            pair(Some(Reltype::Child)),
            (String::from("CHILD"), String::from("UID"))
        );
        assert_eq!(
            pair(Some(Reltype::XName(String::from("X-BOOKED")))),
            (String::from("X-BOOKED"), String::from("UID"))
        );
    }
}
