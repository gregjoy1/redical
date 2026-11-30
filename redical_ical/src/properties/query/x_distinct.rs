use nom::combinator::{cut, map};
use nom::error::context;
use nom::sequence::preceded;
use nom::Parser;

use crate::grammar::{colon, tag};

use crate::properties::ICalendarProperty;

use crate::content_line::{ContentLine, ContentLineParams};

use crate::{
    impl_icalendar_entity_traits, ICalendarEntity, ParserInput, ParserResult, RenderingContext,
};

/// Query distinct property, groups by the specified value.
///
/// Currently only UID value is available.
///
/// Example:
///
/// X-DISTINCT:UID
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum XDistinctProperty {
    UID,
}

impl ICalendarEntity for XDistinctProperty {
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        context(
            "X-DISTINCT",
            preceded(
                tag("X-DISTINCT"),
                cut(map(preceded(colon, tag("UID")), |_| XDistinctProperty::UID)),
            ),
        )
        .parse(input)
    }

    fn render_ical_with_context(&self, context: Option<&RenderingContext>) -> String {
        self.to_content_line_with_context(context).render_ical()
    }
}

impl ICalendarProperty for XDistinctProperty {
    /// Build a `ContentLineParams` instance with consideration to the optionally provided
    /// `RenderingContext`.
    fn to_content_line_with_context(&self, _context: Option<&RenderingContext>) -> ContentLine {
        ContentLine::from((
            "X-DISTINCT",
            (ContentLineParams::default(), String::from("UID")),
        ))
    }
}

impl std::hash::Hash for XDistinctProperty {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.render_ical().hash(state)
    }
}

impl_icalendar_entity_traits!(XDistinctProperty);

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::assert_parser_output;

    #[test]
    fn parse_ical() {
        assert_parser_output!(
            XDistinctProperty::parse_ical("X-DISTINCT:UID DESCRIPTION:Description text".into()),
            (" DESCRIPTION:Description text", XDistinctProperty::UID,),
        );

        assert!(XDistinctProperty::parse_ical("X-DISTINCT:SOMETHING".into()).is_err());
    }

    #[test]
    fn render_ical() {
        assert_eq!(
            XDistinctProperty::UID.render_ical(),
            String::from("X-DISTINCT:UID"),
        );
    }
}
