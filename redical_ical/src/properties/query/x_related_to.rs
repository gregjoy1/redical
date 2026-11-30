use nom::combinator::{cut, map_res, opt};
use nom::error::context;
use nom::sequence::{pair, preceded};
use nom::Parser;

use crate::values::list::List;
use crate::values::reltype::Reltype;
use crate::values::text::Text;
use crate::values::where_operator::WhereOperator;

use crate::grammar::{colon, semicolon, tag};

use crate::properties::{
    define_property_params_ical_parser, ICalendarProperty, ICalendarPropertyParams,
};

use crate::content_line::{ContentLine, ContentLineParams};

use crate::{
    impl_icalendar_entity_traits, ICalendarEntity, ParserError, ParserInput, ParserResult,
    RenderingContext,
};

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct XRelatedToPropertyParams {
    pub reltype: Reltype,
    pub op: WhereOperator,
}

impl ICalendarEntity for XRelatedToPropertyParams {
    define_property_params_ical_parser!(
        XRelatedToPropertyParams,
        (
            pair(tag("RELTYPE"), cut(preceded(tag("="), Reltype::parse_ical))),
            |params: &mut XRelatedToPropertyParams, (_key, reltype): (ParserInput, Reltype)| {
                params.reltype = reltype
            },
        ),
        (
            pair(
                tag("OP"),
                cut(preceded(tag("="), WhereOperator::parse_ical))
            ),
            |params: &mut XRelatedToPropertyParams, (_key, value): (ParserInput, WhereOperator)| {
                params.op = value
            },
        ),
    );

    fn render_ical_with_context(&self, context: Option<&RenderingContext>) -> String {
        self.to_content_line_params_with_context(context)
            .render_ical()
    }
}

impl ICalendarPropertyParams for XRelatedToPropertyParams {
    /// Build a `ContentLineParams` instance with consideration to the optionally provided
    /// `RenderingContext`.
    fn to_content_line_params_with_context(
        &self,
        _context: Option<&RenderingContext>,
    ) -> ContentLineParams {
        let mut content_line_params = ContentLineParams::default();

        content_line_params.insert(String::from("RELTYPE"), self.reltype.render_ical());
        content_line_params.insert(String::from("OP"), self.op.render_ical());

        content_line_params
    }
}

impl From<XRelatedToPropertyParams> for ContentLineParams {
    fn from(related_to_params: XRelatedToPropertyParams) -> Self {
        ContentLineParams::from(&related_to_params)
    }
}

impl Default for XRelatedToPropertyParams {
    fn default() -> Self {
        XRelatedToPropertyParams {
            reltype: Reltype::Parent,
            op: WhereOperator::And,
        }
    }
}

/// Query RELATED-TO where condition property.
///
/// Example:
///
/// X-RELATED-TO;RELTYPE=PARENT:PARENT_UID
/// X-RELATED-TO;RELTYPE=PARENT:PARENT_UID_ONE,PARENT_UID_TWO => X-RELATED-TO;OP=AND;RELTYPE=PARENT:PARENT_UID_ONE,PARENT_UID_TWO
/// X-RELATED-TO;RELTYPE=PARENT;OP=AND:PARENT_UID_ONE,PARENT_UID_TWO
/// X-RELATED-TO;RELTYPE=PARENT;OP=OR:PARENT_UID_ONE,PARENT_UID_TWO
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct XRelatedToProperty {
    pub params: XRelatedToPropertyParams,
    pub uids: List<Text>,
    pub negated: bool,
}

impl ICalendarEntity for XRelatedToProperty {
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        context(
            "X-RELATED-TO",
            preceded(
                tag("X-RELATED-TO"),
                cut(map_res(
                    (
                        opt(tag("-NOT")),
                        opt(XRelatedToPropertyParams::parse_ical),
                        preceded(colon, List::parse_ical),
                    ),
                    |(not, params, uids)| {
                        let property = XRelatedToProperty {
                            params: params.unwrap_or(XRelatedToPropertyParams::default()),
                            uids,
                            negated: not.is_some(),
                        };

                        if property.negated && property.params.op != WhereOperator::And {
                            return Err(ParserError::new(
                                String::from("incompatible NOT operator"),
                                input,
                            ));
                        }

                        Ok(property)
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

impl ICalendarProperty for XRelatedToProperty {
    /// Build a `ContentLineParams` instance with consideration to the optionally provided
    /// `RenderingContext`.
    fn to_content_line_with_context(&self, _context: Option<&RenderingContext>) -> ContentLine {
        let property = if self.negated {
            "X-RELATED-TO-NOT"
        } else {
            "X-RELATED-TO"
        };

        ContentLine::from((
            property,
            (ContentLineParams::from(&self.params), self.uids.to_string()),
        ))
    }
}

impl XRelatedToProperty {
    /// Returns the RELTYPE for this property, if not present we return the default
    /// `Reltype::Parent`.
    pub fn get_reltype(&self) -> Reltype {
        self.params.reltype.to_owned()
    }

    /// Return all UID Strings (blanks stripped out).
    pub fn get_uids(&self) -> Vec<String> {
        self.uids
            .iter()
            .map(|text| text.to_string())
            .skip_while(|text| text.is_empty())
            .collect::<Vec<String>>()
    }
}

impl std::hash::Hash for XRelatedToProperty {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.render_ical().hash(state)
    }
}

impl_icalendar_entity_traits!(XRelatedToProperty);

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tests::assert_parser_output;

    #[test]
    fn parse_ical() {
        assert_parser_output!(
            XRelatedToProperty::parse_ical(
                "X-RELATED-TO:parent.uid.one,parent.uid.two DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                XRelatedToProperty {
                    params: XRelatedToPropertyParams {
                        reltype: Reltype::Parent,
                        op: WhereOperator::And,
                    },
                    uids: List::from(vec![
                        Text(String::from("parent.uid.one")),
                        Text(String::from("parent.uid.two"))
                    ]),
                    negated: false,
                },
            ),
        );

        assert_parser_output!(
            XRelatedToProperty::parse_ical(
                "X-RELATED-TO-NOT:parent.uid.one,parent.uid.two DESCRIPTION:Description text"
                    .into()
            ),
            (
                " DESCRIPTION:Description text",
                XRelatedToProperty {
                    params: XRelatedToPropertyParams {
                        reltype: Reltype::Parent,
                        op: WhereOperator::And,
                    },
                    uids: List::from(vec![
                        Text(String::from("parent.uid.one")),
                        Text(String::from("parent.uid.two"))
                    ]),
                    negated: true,
                },
            ),
        );

        assert_parser_output!(
            XRelatedToProperty::parse_ical("X-RELATED-TO;RELTYPE=X-RELTYPE;OP=OR:x-reltype.uid.one,x-reltype.uid.two DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                XRelatedToProperty {
                    params: XRelatedToPropertyParams {
                        reltype: Reltype::XName(String::from("X-RELTYPE")),
                        op: WhereOperator::Or,
                    },
                    uids: List::from(vec![Text(String::from("x-reltype.uid.one")), Text(String::from("x-reltype.uid.two"))]),
                    negated: false,
                },
            ),
        );

        assert!(XRelatedToProperty::parse_ical("X-RELATED-TO-NOT;RELTYPE=X-RELTYPE;OP=OR:x-reltype.uid.one,x-reltype.uid.two DESCRIPTION:Description text".into()).is_err());

        assert!(XRelatedToProperty::parse_ical(":".into()).is_err());
    }

    #[test]
    fn render_ical() {
        assert_eq!(
            XRelatedToProperty {
                params: XRelatedToPropertyParams {
                    reltype: Reltype::Parent,
                    op: WhereOperator::And,
                },
                uids: List::from(vec![
                    Text(String::from("parent.uid.one")),
                    Text(String::from("parent.uid.two"))
                ]),
                negated: false,
            }
            .render_ical(),
            String::from("X-RELATED-TO;RELTYPE=PARENT;OP=AND:parent.uid.one,parent.uid.two"),
        );

        assert_eq!(
            XRelatedToProperty {
                params: XRelatedToPropertyParams {
                    reltype: Reltype::Parent,
                    op: WhereOperator::And,
                },
                uids: List::from(vec![
                    Text(String::from("parent.uid.one")),
                    Text(String::from("parent.uid.two"))
                ]),
                negated: true,
            }
            .render_ical(),
            String::from("X-RELATED-TO-NOT;RELTYPE=PARENT;OP=AND:parent.uid.one,parent.uid.two"),
        );

        assert_eq!(
            XRelatedToProperty {
                params: XRelatedToPropertyParams {
                    reltype: Reltype::XName(String::from("X-RELTYPE")),
                    op: WhereOperator::Or,
                },
                uids: List::from(vec![
                    Text(String::from("x-reltype.uid.one")),
                    Text(String::from("x-reltype.uid.two"))
                ]),
                negated: false,
            }
            .render_ical(),
            String::from(
                "X-RELATED-TO;RELTYPE=X-RELTYPE;OP=OR:x-reltype.uid.one,x-reltype.uid.two"
            ),
        );

        assert_eq!(
            XRelatedToProperty {
                params: XRelatedToPropertyParams {
                    reltype: Reltype::XName(String::from("X-RELTYPE")),
                    op: WhereOperator::Or,
                },
                uids: List::from(vec![
                    Text(String::from("x-reltype.uid.one")),
                    Text(String::from("x-reltype.uid.two"))
                ]),
                negated: true,
            }
            .render_ical(),
            String::from(
                "X-RELATED-TO-NOT;RELTYPE=X-RELTYPE;OP=OR:x-reltype.uid.one,x-reltype.uid.two"
            ),
        );
    }
}
