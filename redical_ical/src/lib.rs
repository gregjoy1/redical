use nom::{Input, Parser};
use std::collections::BTreeSet;

pub mod content_line;
pub mod grammar;
pub mod properties;
pub mod values;

use content_line::ContentLine;

/// The message of a `ParserError`. Parsers discard most errors when they backtrack, so the
/// common messages stay unformatted until something shows them.
#[derive(Clone)]
enum ErrorMessage {
    Text(String),
    Static(&'static str),
    ErrorKind(nom::error::ErrorKind),
    UnexpectedChar(char),
    ExpectedTag(&'static str),
}

impl std::fmt::Display for ErrorMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ErrorMessage::Text(message) => f.write_str(message),
            ErrorMessage::Static(message) => f.write_str(message),
            ErrorMessage::ErrorKind(kind) => write!(f, "parse error {kind:?}"),
            ErrorMessage::UnexpectedChar(char) => write!(f, "unexpected character '{char}'"),
            ErrorMessage::ExpectedTag(tag) => write!(f, "expected '{tag}'"),
        }
    }
}

// Debug and PartialEq use the rendered text, so two errors with the same text match whichever
// variant holds the message.
impl std::fmt::Debug for ErrorMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.to_string(), f)
    }
}

impl PartialEq for ErrorMessage {
    fn eq(&self, other: &Self) -> bool {
        self.to_string() == other.to_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParserError<'a> {
    span: ParserInput<'a>,
    message: Option<ErrorMessage>,
    context: Vec<String>,
}

impl std::fmt::Display for ParserError<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            convert_error(self.span.into_fragment(), self.to_owned())
        )
    }
}

impl<'a> ParserError<'a> {
    pub fn new(message: String, span: ParserInput<'a>) -> Self {
        Self::with_message(ErrorMessage::Text(message), span)
    }

    /// Builds the error for input that does not start with `tag`.
    pub fn expected_tag(tag: &'static str, span: ParserInput<'a>) -> Self {
        Self::with_message(ErrorMessage::ExpectedTag(tag), span)
    }

    fn with_message(message: ErrorMessage, span: ParserInput<'a>) -> Self {
        Self {
            span,
            message: Some(message),
            context: Vec::new(),
        }
    }

    pub fn clear_context(&mut self) {
        self.context.clear();
    }

    pub fn set_message(&mut self, message: String) {
        self.message = Some(ErrorMessage::Text(message));
    }

    pub fn set_static_message(&mut self, message: &'static str) {
        self.message = Some(ErrorMessage::Static(message));
    }

    pub fn message(&self) -> Option<String> {
        self.message.as_ref().map(ErrorMessage::to_string)
    }

    pub fn span(&self) -> &ParserInput<'_> {
        &self.span
    }

    pub fn line(&self) -> u32 {
        self.span().location_line()
    }

    pub fn offset(&self) -> usize {
        self.span().location_offset()
    }
}

impl<'a> nom::error::ParseError<ParserInput<'a>> for ParserError<'a> {
    fn from_error_kind(input: ParserInput<'a>, kind: nom::error::ErrorKind) -> Self {
        Self::with_message(ErrorMessage::ErrorKind(kind), input)
    }

    fn append(_input: ParserInput<'a>, _kind: nom::error::ErrorKind, other: Self) -> Self {
        other
    }

    fn from_char(input: ParserInput<'a>, unexpected: char) -> Self {
        Self::with_message(ErrorMessage::UnexpectedChar(unexpected), input)
    }
}

impl<'a> nom::error::ContextError<ParserInput<'a>> for ParserError<'a> {
    fn add_context(_input: ParserInput, context: &'static str, mut other: Self) -> Self {
        other.context.insert(0, String::from(context));
        other
    }
}

impl<'a, E> nom::error::FromExternalError<ParserInput<'a>, E> for ParserError<'a>
where
    E: ToString,
{
    /// Create a new error from an input position and an external error
    fn from_external_error(input: ParserInput<'a>, _kind: nom::error::ErrorKind, error: E) -> Self {
        Self::new(error.to_string(), input)
    }
}

/// Transforms a `VerboseError` into a trace with input position information
/// Copy, pasted, overridden from nom::error::convert_error to return single
/// line errors which are more redis friendly.
pub fn convert_error<I: core::ops::Deref<Target = str>>(
    _input: I,
    error: ParserError,
) -> std::string::String {
    // TODO: Implement this...
    let error_message = error.message().unwrap_or(String::from("no error"));
    let invalid_span: String = error.span.trim().chars().take(45).collect();

    if error.context.is_empty() {
        format!("Error - {error_message} at \"{invalid_span}\"")
    } else {
        format!(
            "Error - {error_message} at \"{invalid_span}\" -- Context: {}",
            error.context.join(" -> ")
        )
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum DistanceUnit {
    Kilometers,
    Miles,
}

#[derive(Debug, Clone, Eq, PartialEq, Default)]
pub struct RenderingContext {
    pub tz: Option<chrono_tz::Tz>,
    pub distance_unit: Option<DistanceUnit>,
}

#[derive(Default, Debug, Clone, Eq, PartialEq)]
pub enum ParserContext {
    #[default]
    None,
    Event,
    Query,
}

impl Copy for ParserContext {}

impl ParserContext {
    /// Parses the head of the property that ends a free-text value: whitespace (or a `)` in a
    /// Query Group), a known property name, any params, and `:`. It never parses the value, so
    /// each check stays short (ADR 0002).
    ///
    /// `brackets_balanced` says whether the `(` and `)` in the value so far are balanced.
    fn property_head_lookahead(
        self,
        input: ParserInput,
        brackets_balanced: bool,
    ) -> ParserResult<()> {
        use grammar::{iana_token, wsp, wsp_1_1};
        use nom::combinator::value;
        use nom::sequence::preceded;
        use properties::event::EventProperty;
        use properties::query::QueryProperty;

        match self {
            ParserContext::Event => preceded(wsp_1_1, EventProperty::parse_head).parse(input),

            ParserContext::Query => QueryProperty::boundary_lookahead(input, brackets_balanced),

            ParserContext::None => {
                value((), preceded(wsp, content_line::property_head(iana_token))).parse(input)
            }
        }
    }

    fn is_boundary_char(self, char: char) -> bool {
        grammar::is_wsp_char(char) || (self == ParserContext::Query && char == ')')
    }
}

pub type ParserInput<'a> = nom_locate::LocatedSpan<&'a str, ParserContext>;
pub type ParserResult<'a, O> = nom::IResult<ParserInput<'a>, O, ParserError<'a>>;

// TODO: document this
pub trait UnicodeSegmentation {
    fn wrapped_grapheme_indices(
        &self,
        is_extended: bool,
    ) -> unicode_segmentation::GraphemeIndices<'_>;
}

impl UnicodeSegmentation for ParserInput<'_> {
    #[inline]
    fn wrapped_grapheme_indices(
        &self,
        is_extended: bool,
    ) -> unicode_segmentation::GraphemeIndices<'_> {
        unicode_segmentation::UnicodeSegmentation::grapheme_indices(
            self.into_fragment(),
            is_extended,
        )
    }
}

impl UnicodeSegmentation for &str {
    #[inline]
    fn wrapped_grapheme_indices(
        &self,
        is_extended: bool,
    ) -> unicode_segmentation::GraphemeIndices<'_> {
        unicode_segmentation::UnicodeSegmentation::grapheme_indices(*self, is_extended)
    }
}

/// Maps a nom Err::Error ParserError so it can be transformed and reworded.
///
/// This will only allow the transformation of errors wrapped in nom::Err::Error. Anything
/// wrapped in either nom::Err::Failure, nom::Err::Incomplete, or anything else will not be
/// transformable. The intention is to enrich errors that are not hard failing.
///
/// # Arguments
/// * `first` The first parser to apply.
/// * `second` The error transformation function.
///
/// ```rust
/// use nom::bytes::complete::tag;
/// use nom::combinator::cut;
/// use redical_ical::{ParserError, map_err};
///
/// let mut mapped_err_parser =
///     map_err(
///         tag("-"),
///         |mut error: ParserError| {
///             error.set_message(String::from("Transformed Error Message"));
///
///             error
///         },
///     );
///
/// if let Err(nom::Err::Error(error)) = mapped_err_parser(":".into()) {
///     assert_eq!(error.message(), Some(String::from("Transformed Error Message")));
/// } else {
///     panic!("Expected map_err to return transformed nom::Err::Error(ParserError).");
/// }
///
/// let mut non_mapped_err_parser =
///     map_err(
///         cut(tag("-")),
///         |mut error: ParserError| {
///             error.set_message(String::from("Transformed Error Message"));
///
///             error
///         },
///     );
///
/// if let Err(nom::Err::Failure(error)) = non_mapped_err_parser(":".into()) {
///     assert_eq!(error.message(), Some(String::from("parse error Tag")));
/// } else {
///     panic!("Expected map_err to return non-transformed nom::Err::Error(ParserError).");
/// }
/// ```
pub fn map_err<I, O, E, F, G>(
    mut parser: F,
    mut error_handler: G,
) -> impl FnMut(I) -> nom::IResult<I, O, E>
where
    F: nom::Parser<I, Output = O, Error = E>,
    G: FnMut(E) -> E,
{
    move |input: I| match parser.parse(input) {
        Ok((remainder, value)) => Ok((remainder, value)),
        Err(nom::Err::Error(error)) => Err(nom::Err::Error(error_handler(error))),
        Err(error) => Err(error),
    }
}

/// Runs `value_parser` on a free-text value that ends at the next property head (ADR 0002).
///
/// Only a grapheme that starts with a boundary char can start a head, so only those positions
/// are checked. The earliest head found is the boundary. Then `value_parser` runs once on the
/// input before the boundary, and the rest of the input is returned from the boundary.
///
/// To find out whether the value reaches the next candidate position, `value_parser` also runs
/// on each stretch between candidates. This keeps parsing linear. It assumes no value token
/// spans a boundary char, which holds for `grammar::value` and `values::text::text`.
pub fn terminated_at_property_head<'a, O, F>(
    mut value_parser: F,
) -> impl FnMut(ParserInput<'a>) -> ParserResult<'a, O>
where
    F: Parser<ParserInput<'a>, Output = O, Error = ParserError<'a>>,
{
    move |input: ParserInput<'a>| {
        let value_end = find_value_end(&mut value_parser, input);

        let (unparsed, output) = value_parser.parse(input.take(value_end))?;

        Ok((input.take_from(value_end - unparsed.len()), output))
    }
}

fn find_value_end<'a, O, F>(value_parser: &mut F, input: ParserInput<'a>) -> usize
where
    F: Parser<ParserInput<'a>, Output = O, Error = ParserError<'a>>,
{
    let context = input.extra;

    // Slicing a `ParserInput` counts the lines it skips, so each slice starts from the previous
    // candidate, not from the start of the input. This keeps the scan linear.
    let mut stretch = input;
    let mut stretch_start = 0;

    // Counted as the scan goes, so the balance check never re-reads the value.
    let mut open_brackets: usize = 0;

    for (candidate, grapheme) in input.wrapped_grapheme_indices(true) {
        if grapheme.starts_with(|char| context.is_boundary_char(char)) {
            match value_parser.parse(stretch.take(candidate - stretch_start)) {
                Ok((unparsed, _)) if unparsed.is_empty() => {}
                Ok((unparsed, _)) => return candidate - unparsed.len(),
                Err(_) => return stretch_start,
            }

            stretch = stretch.take_from(candidate - stretch_start);
            stretch_start = candidate;

            if context
                .property_head_lookahead(stretch, open_brackets == 0)
                .is_ok()
            {
                return candidate;
            }
        }

        match grapheme {
            "(" => open_brackets += 1,
            ")" => open_brackets = open_brackets.saturating_sub(1),
            _ => {}
        }
    }

    match value_parser.parse(stretch) {
        Ok((unparsed, _)) => input.len() - unparsed.len(),
        Err(_) => stretch_start,
    }
}

pub trait ICalendarComponent {
    fn to_rendered_content_lines_with_context(
        &self,
        context: Option<&RenderingContext>,
    ) -> Vec<String> {
        Vec::from_iter(
            self.to_content_line_set_with_context(context)
                .into_iter()
                .map(|content_line| content_line.render_ical()),
        )
    }

    fn to_rendered_content_lines(&self) -> Vec<String> {
        self.to_rendered_content_lines_with_context(None)
    }

    fn to_content_line_set(&self) -> BTreeSet<ContentLine> {
        self.to_content_line_set_with_context(None)
    }

    fn to_content_line_set_with_context(
        &self,
        context: Option<&RenderingContext>,
    ) -> BTreeSet<ContentLine>;
}

pub trait ICalendarEntity {
    fn parse_ical(input: ParserInput) -> ParserResult<Self>
    where
        Self: Sized;

    fn render_ical_with_context(&self, _context: Option<&RenderingContext>) -> String;

    fn render_ical(&self) -> String {
        self.render_ical_with_context(None)
    }

    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

impl<T> ICalendarEntity for Option<T>
where
    T: ICalendarEntity,
{
    fn parse_ical(input: ParserInput) -> ParserResult<Self> {
        T::parse_ical(input).map(|(remaining, parsed)| (remaining, Some(parsed)))
    }

    fn render_ical_with_context(&self, _context: Option<&RenderingContext>) -> String {
        if let Some(entity) = self {
            entity.render_ical()
        } else {
            String::new()
        }
    }
}

#[macro_export]
macro_rules! map_err_message {
    ($parser:expr, $error_message:expr $(,)*) => {
        $crate::map_err($parser, |mut error: $crate::ParserError| {
            error.clear_context();
            error.set_static_message($error_message);

            error
        })
    };
}

#[macro_export]
macro_rules! impl_icalendar_entity_traits {
    ($entity:ident) => {
        impl std::str::FromStr for $entity {
            type Err = String;

            fn from_str(input: &str) -> Result<Self, Self::Err> {
                let parser_result = nom::Parser::parse(
                    &mut nom::combinator::all_consuming(Self::parse_ical),
                    input.into(),
                );

                match parser_result {
                    Ok((_remaining, value)) => Ok(value),

                    Err(error) => {
                        if let nom::Err::Error(error) = error {
                            Err($crate::convert_error(input, error))
                        } else {
                            Err(error.to_string())
                        }
                    }
                }
            }
        }

        impl std::fmt::Display for $entity {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.render_ical())
            }
        }
    };
}

#[cfg(test)]
mod tests {

    #[macro_export]
    macro_rules! assert_finishes_within_duration {
        ($duration_ms:expr, $process:expr $(,)*) => {
            let (done_tx, done_rx) = std::sync::mpsc::channel();

            let handle = std::thread::spawn(move || {
                let _ = $process;

                done_tx.send(()).expect("Unable to send completion signal");
            });

            match done_rx.recv_timeout(std::time::Duration::from_millis($duration_ms)) {
                Ok(_) => handle.join().expect("Thread panicked"),
                Err(_) => panic!("Thread took too long"),
            }
        };
    }

    #[allow(unused_imports)]
    pub use assert_finishes_within_duration;

    #[macro_export]
    macro_rules! assert_parser_output {
        ($subject:expr, ($remaining:expr, $expected:expr $(,)*) $(,)*) => {
            let result = $subject;

            let Ok((remaining, parsed_value)) = result else {
                panic!("Expected to be Ok, Actual: {:#?}", result);
            };

            pretty_assertions_sorted::assert_eq!(remaining.to_string(), String::from($remaining));
            pretty_assertions_sorted::assert_eq_sorted!(parsed_value, $expected);
        };
    }

    pub use assert_parser_output;

    /// Defines `$all_variants`, the name of every variant of `$enum`, and `$variant_of`, which
    /// returns the variant name of a value. The `match` in `$variant_of` is exhaustive, so a
    /// new variant fails to compile until it is listed here.
    #[macro_export]
    macro_rules! define_variant_names {
        ($enum:ident, $all_variants:ident, $variant_of:ident, [$($variant:ident),* $(,)?]) => {
            const $all_variants: &[&str] = &[$(stringify!($variant)),*];

            fn $variant_of(value: &$enum) -> &'static str {
                match value {
                    $($enum::$variant(..) => stringify!($variant),)*
                }
            }
        };
    }

    pub use define_variant_names;

    /// Returns the variants in `all_variants` that are not in `seen`.
    pub fn missing_variants(
        all_variants: &[&'static str],
        seen: &std::collections::HashSet<&'static str>,
    ) -> Vec<&'static str> {
        all_variants
            .iter()
            .copied()
            .filter(|variant| !seen.contains(variant))
            .collect()
    }

    #[macro_export]
    macro_rules! assert_parser_error {
        ($subject:expr, nom::Err::Error(span: $span:expr, message: $message:expr, context: [$($context:expr $(,)*)* $(,)*] $(,)*) $(,)*) => {
            let result = $subject;

            let Err(nom::Err::Error(parser_error)) = result else {
                panic!("Expected to be nom::Err::Error Error, Actual: {:#?}", result);
            };

            pretty_assertions_sorted::assert_eq!(parser_error.span.to_string(), String::from($span));
            pretty_assertions_sorted::assert_eq!(parser_error.message(), Some(String::from($message)));

            pretty_assertions_sorted::assert_eq!(
                parser_error.context,
                Vec::<String>::from([
                    $(
                        $context.to_string(),
                    )*
                ]),
            );
        };

        ($subject:expr, nom::Err::Failure(span: $span:expr, message: $message:expr, context: [$($context:expr $(,)*)* $(,)*] $(,)*) $(,)*) => {
            let result = $subject;

            let Err(nom::Err::Failure(parser_error)) = result else {
                panic!("Expected to be nom::Err::Failure Error, Actual: {:#?}", result);
            };

            pretty_assertions_sorted::assert_eq!(parser_error.span.to_string(), String::from($span));
            pretty_assertions_sorted::assert_eq!(parser_error.message(), Some(String::from($message)));

            pretty_assertions_sorted::assert_eq!(
                parser_error.context,
                Vec::<String>::from([
                    $(
                        $context.to_string(),
                    )*
                ]),
            );
        };
    }

    pub use assert_parser_error;

    #[test]
    fn convert_error_truncates_span_with_multi_byte_character_across_byte_45() {
        let input = format!("{}éé", "a".repeat(44));

        let error = super::ParserError {
            span: super::ParserInput::new_extra(&input, super::ParserContext::None),
            message: Some(super::ErrorMessage::Static("bad input")),
            context: vec![],
        };

        assert_eq!(
            super::convert_error(input.as_str(), error),
            format!("Error - bad input at \"{}é\"", "a".repeat(44)),
        );
    }

    fn error_text<'a, O>(
        mut parser: impl nom::Parser<super::ParserInput<'a>, Output = O, Error = super::ParserError<'a>>,
        input: &'a str,
    ) -> String {
        let input = super::ParserInput::new_extra(input, super::ParserContext::None);

        match parser.parse(input) {
            Err(nom::Err::Error(error)) | Err(nom::Err::Failure(error)) => error.to_string(),
            _ => panic!("Expected the parser to fail."),
        }
    }

    #[test]
    fn parser_error_text_for_each_kind_of_message() {
        use nom::error::context;

        assert_eq!(
            error_text(nom::character::complete::digit1, "abc"),
            "Error - parse error Digit at \"abc\"",
        );

        assert_eq!(
            error_text(nom::character::complete::char('a'), "xyz"),
            "Error - unexpected character 'a' at \"xyz\"",
        );

        assert_eq!(
            error_text(crate::grammar::tag("DTSTART"), "DTEND"),
            "Error - expected 'DTSTART' at \"DTEND\"",
        );

        assert_eq!(
            error_text(
                crate::map_err_message!(nom::character::complete::digit1, "expected a digit"),
                "abc",
            ),
            "Error - expected a digit at \"abc\"",
        );

        assert_eq!(
            error_text(
                nom::combinator::map_res(nom::character::complete::alpha1, |_| {
                    Err::<(), _>("external error")
                }),
                "abc",
            ),
            "Error - external error at \"abc\"",
        );

        assert_eq!(
            error_text(
                context(
                    "OUTER",
                    context("INNER", nom::character::complete::char('a')),
                ),
                "xyz",
            ),
            "Error - unexpected character 'a' at \"xyz\" -- Context: OUTER -> INNER",
        );
    }
}
