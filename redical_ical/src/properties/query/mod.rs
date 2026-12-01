use std::str::FromStr;

use nom::branch::alt;
use nom::combinator::{all_consuming, eof, map, opt, recognize};
use nom::error::context;
use nom::multi::{many1, separated_list1};
use nom::sequence::{pair, preceded};
use nom::Parser;

pub mod where_properties_group;
pub mod x_categories;
pub mod x_class;
pub mod x_distinct;
pub mod x_from;
pub mod x_geo;
pub mod x_limit;
pub mod x_location_type;
pub mod x_offset;
pub mod x_order_by;
pub mod x_related_to;
pub mod x_tzid;
pub mod x_uid;
pub mod x_until;

use crate::grammar::{contentline, tag, wsp, wsp_1_1};

pub use where_properties_group::{GroupedWhereProperty, WherePropertiesGroup};
pub use x_categories::{XCategoriesProperty, XCategoriesPropertyParams};
pub use x_class::{XClassProperty, XClassPropertyParams};
pub use x_distinct::XDistinctProperty;
pub use x_from::{XFromProperty, XFromPropertyParams};
pub use x_geo::{DistValue, XGeoProperty, XGeoPropertyParams};
pub use x_limit::XLimitProperty;
pub use x_location_type::{XLocationTypeProperty, XLocationTypePropertyParams};
pub use x_offset::XOffsetProperty;
pub use x_order_by::XOrderByProperty;
pub use x_related_to::{XRelatedToProperty, XRelatedToPropertyParams};
pub use x_tzid::XTzidProperty;
pub use x_uid::XUIDProperty;
pub use x_until::{XUntilProperty, XUntilPropertyParams};

use crate::values::where_operator::WhereOperator;
use crate::{
    convert_error, ICalendarEntity, ParserContext, ParserError, ParserInput, ParserResult,
    RenderingContext,
};

#[derive(Debug, Eq, PartialEq, Clone)]
pub enum QueryProperty {
    XOffset(XOffsetProperty),
    XLimit(XLimitProperty),
    XDistinct(XDistinctProperty),
    XFrom(XFromProperty),
    XUntil(XUntilProperty),
    XTzid(XTzidProperty),
    XOrderBy(XOrderByProperty),
    XUID(XUIDProperty),
    XCategories(XCategoriesProperty),
    XLocationType(XLocationTypeProperty),
    XRelatedTo(XRelatedToProperty),
    XGeo(XGeoProperty),
    XClass(XClassProperty),
    WherePropertiesGroup(WherePropertiesGroup),
}

/// The property names that `QueryProperty::parse_ical` and `GroupedWhereProperty::parse_ical`
/// accept. The `-NOT` forms are left out, so a head parser must match them separately.
#[allow(dead_code)]
pub(crate) const QUERY_PROPERTY_NAMES: &[&str] = &[
    "X-OFFSET",
    "X-LIMIT",
    "X-DISTINCT",
    "X-FROM",
    "X-UNTIL",
    "X-TZID",
    "X-ORDER-BY",
    "X-UID",
    "X-CATEGORIES",
    "X-LOCATION-TYPE",
    "X-RELATED-TO",
    "X-GEO",
    "X-CLASS",
];

impl QueryProperty {
    pub fn parser_context_property_lookahead(input: ParserInput) -> ParserResult<ParserInput> {
        context(
            "QUERY PARSER CONTEXT",
            recognize(preceded(
                opt(wsp_1_1),
                alt((
                    // Terminate on operator and opening bracket (grouped where property)
                    // e.g. `OR (` or `AND (`
                    recognize((WhereOperator::parse_ical, opt(wsp), tag("("))),
                    // Terminate on multiple opening brackets (grouped where property)
                    // e.g. `( ((`
                    recognize((
                        opt(wsp),
                        tag("("),
                        opt(wsp),
                        GroupedWhereProperty::parse_ical,
                    )),
                    // Terminate on closing bracket(s) found followed by:
                    // * End of line
                    // * Content line
                    // * Opening bracket (grouped where property)
                    //
                    // Outside a Query Group, `)` is literal text (ADR 0002).
                    recognize(preceded(
                        inside_query_group,
                        pair(
                            many1(recognize(pair(tag(")"), opt(wsp)))),
                            alt((
                                recognize(preceded(
                                    opt(wsp),
                                    alt((
                                        recognize(WhereOperator::parse_ical),
                                        recognize(contentline),
                                        recognize(GroupedWhereProperty::parse_ical),
                                    )),
                                )),
                                eof,
                            )),
                        ),
                    )),
                    // Terminate on grouped where property
                    // e.g. `(X-CATEGORY:ONE)`
                    recognize(GroupedWhereProperty::parse_ical),
                    // Terminate on query property
                    // e.g. `X-CATEGORY:ONE`
                    recognize(QueryProperty::parse_ical),
                )),
            )),
        )
        .parse(input)
    }
}

fn inside_query_group(input: ParserInput) -> ParserResult<()> {
    if where_properties_group::CURRENT_NESTED_DEPTH.get() == 0 {
        return Err(nom::Err::Error(ParserError::new(
            String::from("not inside a Query Group"),
            input,
        )));
    }

    Ok((input, ()))
}

impl ICalendarEntity for QueryProperty {
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        alt((
            map(XOffsetProperty::parse_ical, Self::XOffset),
            map(XLimitProperty::parse_ical, Self::XLimit),
            map(XDistinctProperty::parse_ical, Self::XDistinct),
            map(XFromProperty::parse_ical, Self::XFrom),
            map(XUntilProperty::parse_ical, Self::XUntil),
            map(XTzidProperty::parse_ical, Self::XTzid),
            map(XOrderByProperty::parse_ical, Self::XOrderBy),
            map(XUIDProperty::parse_ical, Self::XUID),
            map(XCategoriesProperty::parse_ical, Self::XCategories),
            map(XLocationTypeProperty::parse_ical, Self::XLocationType),
            map(XRelatedToProperty::parse_ical, Self::XRelatedTo),
            map(XGeoProperty::parse_ical, Self::XGeo),
            map(XClassProperty::parse_ical, Self::XClass),
            map(WherePropertiesGroup::parse_ical, Self::WherePropertiesGroup),
        ))
        .parse(input)
    }

    fn render_ical_with_context(&self, _context: Option<&RenderingContext>) -> String {
        match self {
            Self::XOffset(property) => property.render_ical(),
            Self::XLimit(property) => property.render_ical(),
            Self::XDistinct(property) => property.render_ical(),
            Self::XFrom(property) => property.render_ical(),
            Self::XUntil(property) => property.render_ical(),
            Self::XTzid(property) => property.render_ical(),
            Self::XOrderBy(property) => property.render_ical(),
            Self::XCategories(property) => property.render_ical(),
            Self::XUID(property) => property.render_ical(),
            Self::XLocationType(property) => property.render_ical(),
            Self::XRelatedTo(property) => property.render_ical(),
            Self::XGeo(property) => property.render_ical(),
            Self::XClass(property) => property.render_ical(),
            Self::WherePropertiesGroup(property) => property.render_ical(),
        }
    }
}

impl std::hash::Hash for QueryProperty {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.render_ical().hash(state)
    }
}

impl std::str::FromStr for QueryProperty {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let parser_result = all_consuming(Self::parse_ical)
            .parse(ParserInput::new_extra(input, ParserContext::Query));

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

impl std::fmt::Display for QueryProperty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.render_ical())
    }
}

#[derive(Debug, Eq, PartialEq, Clone)]
pub struct QueryProperties(pub Vec<QueryProperty>);

impl ICalendarEntity for QueryProperties {
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        map(
            separated_list1(wsp, QueryProperty::parse_ical),
            QueryProperties,
        )
        .parse(input)
    }

    fn render_ical_with_context(&self, context: Option<&RenderingContext>) -> String {
        self.0
            .iter()
            .map(|property| property.render_ical_with_context(context))
            .collect::<Vec<String>>()
            .join(" ")
    }
}

impl FromStr for QueryProperties {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let parsed_properties = all_consuming(Self::parse_ical)
            .parse(ParserInput::new_extra(input, ParserContext::Query));

        match parsed_properties {
            Ok((_remaining, query_properties)) => Ok(query_properties),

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
    use crate::values::list::List;
    use crate::values::text::Text;

    use std::collections::HashSet;
    use std::str::FromStr;

    #[test]
    fn parse_ical() {
        assert_parser_output!(
            QueryProperty::parse_ical("() DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::WherePropertiesGroup(WherePropertiesGroup::from_str("()").unwrap()),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-OFFSET:50 DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XOffset(XOffsetProperty::from_str("X-OFFSET:50").unwrap()),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical(
                "X-CATEGORIES:APPOINTMENT,EDUCATION DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XCategories(
                    XCategoriesProperty::from_str("X-CATEGORIES:APPOINTMENT,EDUCATION").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical(
                "X-LOCATION-TYPE:HOTEL,RESTAURANT DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XLocationType(
                    XLocationTypeProperty::from_str("X-LOCATION-TYPE:HOTEL,RESTAURANT").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-TZID:Europe/London DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XTzid(XTzidProperty::from_str("X-TZID:Europe/London").unwrap()),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-CLASS:PUBLIC,PRIVATE DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XClass(XClassProperty::from_str("X-CLASS:PUBLIC,PRIVATE").unwrap()),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-ORDER-BY:DTSTART DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XOrderBy(XOrderByProperty::DTStart),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical(
                "X-FROM:19960401T150000Z DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XFrom(XFromProperty::from_str("X-FROM:19960401T150000Z").unwrap()),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical(
                "X-UNTIL:19960401T150000Z DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XUntil(
                    XUntilProperty::from_str("X-UNTIL:19960401T150000Z").unwrap()
                ),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-LIMIT:50 DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XLimit(XLimitProperty::from_str("X-LIMIT:50").unwrap()),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical(
                "X-RELATED-TO:parent.uid.one,parent.uid.two DESCRIPTION:Description text".into()
            ),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XRelatedTo(
                    XRelatedToProperty::from_str("X-RELATED-TO:parent.uid.one,parent.uid.two")
                        .unwrap()
                ),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-DISTINCT:UID DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XDistinct(XDistinctProperty::UID),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-GEO:48.85299;2.36885 DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XGeo(XGeoProperty::from_str("X-GEO:48.85299;2.36885").unwrap()),
            ),
        );

        assert_parser_output!(
            QueryProperty::parse_ical("X-UID:a,b DESCRIPTION:Description text".into()),
            (
                " DESCRIPTION:Description text",
                QueryProperty::XUID(XUIDProperty::from_str("X-UID:a,b").unwrap()),
            ),
        );
    }

    #[test]
    fn query_properties_from_str_with_top_level_x_uid() {
        assert_eq!(
            QueryProperties::from_str("X-UID:a,b X-LIMIT:5"),
            Ok(QueryProperties(vec![
                QueryProperty::XUID(XUIDProperty::from_str("X-UID:a,b").unwrap()),
                QueryProperty::XLimit(XLimitProperty::from_str("X-LIMIT:5").unwrap()),
            ])),
        );

        assert_eq!(
            QueryProperties::from_str("X-UID-NOT:a"),
            Ok(QueryProperties(vec![QueryProperty::XUID(
                XUIDProperty::from_str("X-UID-NOT:a").unwrap()
            )])),
        );
    }

    #[test]
    fn query_properties_from_str_with_query_group_as_the_whole_query() {
        assert_eq!(
            QueryProperties::from_str("(X-CATEGORIES:A)").map(|query| query.render_ical()),
            Ok(String::from("(X-CATEGORIES;OP=AND:A)")),
        );

        assert_eq!(
            QueryProperties::from_str("(X-UID:a)").map(|query| query.render_ical()),
            Ok(String::from("(X-UID:a)")),
        );

        assert_eq!(
            QueryProperties::from_str("(X-CATEGORIES:A B)").map(|query| query.render_ical()),
            Ok(String::from("(X-CATEGORIES;OP=AND:A B)")),
        );
    }

    fn x_categories(category: &str) -> XCategoriesProperty {
        XCategoriesProperty {
            params: XCategoriesPropertyParams::default(),
            categories: List::from(vec![Text(String::from(category))]),
            negated: false,
        }
    }

    #[test]
    #[ignore = "issue 06: the lookahead matches a property name inside a word"]
    fn query_properties_from_str_with_property_name_inside_a_category() {
        assert_eq!(
            QueryProperties::from_str("X-CATEGORIES:MAX-LIMIT:5"),
            Ok(QueryProperties(vec![QueryProperty::XCategories(
                x_categories("MAX-LIMIT:5")
            )])),
        );

        assert_eq!(
            QueryProperties::from_str("X-CATEGORIES:FOO-X-CLASS:PUBLIC"),
            Ok(QueryProperties(vec![QueryProperty::XCategories(
                x_categories("FOO-X-CLASS:PUBLIC")
            )])),
        );
    }

    #[test]
    #[ignore = "issue 06: a malformed next property is read as part of the category"]
    fn query_properties_from_str_with_malformed_property_after_a_category() {
        let result = QueryProperties::from_str("X-CATEGORIES:foo X-LIMIT:abc");

        assert!(
            result
                .as_ref()
                .is_err_and(|error| error.contains("X-LIMIT")),
            "expected an error at X-LIMIT, got {result:?}",
        );
    }

    #[test]
    fn query_properties_from_str_with_brackets_inside_a_category() {
        assert_eq!(
            QueryProperties::from_str("X-CATEGORIES:Fun (for kids) Time:10"),
            Ok(QueryProperties(vec![QueryProperty::XCategories(
                x_categories("Fun (for kids) Time:10")
            )])),
        );
    }

    #[test]
    #[ignore = "issue 07: OR ( ends the category before the bracketed text"]
    fn query_properties_from_str_with_operator_and_brackets_inside_a_category() {
        assert_eq!(
            QueryProperties::from_str("X-CATEGORIES:A OR (B) X-CLASS:PUBLIC"),
            Ok(QueryProperties(vec![
                QueryProperty::XCategories(x_categories("A OR (B)")),
                QueryProperty::XClass(XClassProperty::from_str("X-CLASS:PUBLIC").unwrap()),
            ])),
        );
    }

    #[test]
    #[ignore = "issue 07: a balanced closing bracket inside a Query Group ends the group"]
    fn query_properties_from_str_with_balanced_brackets_inside_a_query_group() {
        assert_eq!(
            QueryProperties::from_str("(X-CATEGORIES:Fun (for kids))"),
            Ok(QueryProperties(vec![QueryProperty::WherePropertiesGroup(
                WherePropertiesGroup {
                    properties: vec![GroupedWhereProperty::XCategories(
                        None,
                        x_categories("Fun (for kids)"),
                    )],
                }
            )])),
        );
    }

    #[test]
    fn query_properties_from_str_with_unbalanced_bracket_inside_a_query_group() {
        assert!(QueryProperties::from_str("(X-CATEGORIES:Smile :))").is_err());
    }

    #[test]
    fn query_properties_from_str_with_closing_bracket_outside_a_query_group() {
        assert_eq!(
            QueryProperties::from_str("X-CATEGORIES:Smile :)"),
            Ok(QueryProperties(vec![QueryProperty::XCategories(
                x_categories("Smile :)")
            )])),
        );
    }

    crate::tests::define_variant_names!(
        QueryProperty,
        QUERY_VARIANTS,
        query_variant_of,
        [
            XOffset,
            XLimit,
            XDistinct,
            XFrom,
            XUntil,
            XTzid,
            XOrderBy,
            XUID,
            XCategories,
            XLocationType,
            XRelatedTo,
            XGeo,
            XClass,
            WherePropertiesGroup,
        ]
    );

    crate::tests::define_variant_names!(
        GroupedWhereProperty,
        GROUPED_VARIANTS,
        grouped_variant_of,
        [
            XUID,
            XGeo,
            XClass,
            XRelatedTo,
            XCategories,
            XLocationType,
            WherePropertiesGroup,
        ]
    );

    fn sample_value(property_name: &str) -> &'static str {
        match property_name {
            "X-OFFSET" | "X-LIMIT" => "5",
            "X-DISTINCT" => "UID",
            "X-FROM" | "X-UNTIL" => "19960401T150000Z",
            "X-TZID" => "UTC",
            "X-ORDER-BY" => "DTSTART",
            "X-GEO" => "48.85299;2.36885",
            "X-CLASS" => "PUBLIC",
            _ => "value",
        }
    }

    // Each name must parse to its own variant, and every variant must be reached, both at the top
    // level and inside a Query Group. So a variant that `parse_ical` accepts fails this test until
    // its name is in `QUERY_PROPERTY_NAMES`.
    #[test]
    fn query_property_names_cover_every_variant() {
        let mut seen_query_variants = HashSet::new();
        let mut seen_grouped_variants = HashSet::new();

        // A Query Group has no name, so reach its variants with a nested group.
        let nested_group = QueryProperty::from_str("(())").unwrap();

        seen_query_variants.insert(query_variant_of(&nested_group));

        if let QueryProperty::WherePropertiesGroup(group) = &nested_group {
            for grouped_property in &group.properties {
                seen_grouped_variants.insert(grouped_variant_of(grouped_property));
            }
        }

        for name in QUERY_PROPERTY_NAMES {
            let input = format!("{name}:{}", sample_value(name));

            let property = QueryProperty::from_str(&input)
                .unwrap_or_else(|error| panic!("{input} does not parse: {error}"));

            let rendered = property.render_ical();

            assert!(
                rendered.starts_with(&format!("{name}:"))
                    || rendered.starts_with(&format!("{name};")),
                "{input} renders as {rendered}",
            );

            seen_query_variants.insert(query_variant_of(&property));

            if let Ok(QueryProperty::WherePropertiesGroup(group)) =
                QueryProperty::from_str(&format!("({input})"))
            {
                for grouped_property in &group.properties {
                    seen_grouped_variants.insert(grouped_variant_of(grouped_property));
                }
            }
        }

        assert_eq!(
            missing_variants(QUERY_VARIANTS, &seen_query_variants),
            Vec::<&str>::new(),
        );

        assert_eq!(
            missing_variants(GROUPED_VARIANTS, &seen_grouped_variants),
            Vec::<&str>::new(),
        );
    }
}
