# Free text ends at the next property head

RediCal receives properties on one line, separated by spaces, not by the newlines that RFC 5545 uses. So the parser has to decide where a free-text value, such as `DESCRIPTION`, ends. A free-text value ends at the first whitespace that is followed by a known property head. A head is a known property name, any parameters that parse, and a `:`. Inside a **Query Group**, a value also ends at a `)` that would leave the value's own brackets unbalanced. The parser checks only the head, not the whole next property, so parsing stays linear.

## Consequences

- Text that contains a known head splits into two properties. For example, `DESCRIPTION:Bring CLASS:PUBLIC` becomes a `DESCRIPTION` and a `CLASS`. There is no way to escape this.
- Outside a Query Group, `)` is literal text. Inside one, `(X-CATEGORIES:Smile :))` does not parse.
- A malformed next property is an error, not part of the previous value. For example, `X-CATEGORIES:foo X-LIMIT:abc` fails at `X-LIMIT`.

## Considered Options

- **Newline delimiters.** These match RFC 5545, but every client and every Redis command would have to change.
- **An escape for property names and brackets in text.** This needs a new convention for the Source System, and it would change how stored data is read.
- **Look ahead for a whole valid property.** We did this before. It parsed each following property in full at every candidate position, which made parsing slow on large inputs, and it accepted malformed properties as text.
