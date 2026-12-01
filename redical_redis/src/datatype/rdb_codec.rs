//! Binary codec for the RDB dump of a Calendar.
//!
//! RDB dumps saved by older releases used bincode 1. The bincode 2 `legacy` config writes and
//! reads the same bytes, so newer releases still load those dumps.

use serde::{de::DeserializeOwned, Serialize};

pub use bincode::error::{DecodeError, EncodeError};

pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, EncodeError> {
    bincode::serde::encode_to_vec(value, bincode::config::legacy())
}

// Like bincode 1, this ignores trailing bytes after the decoded value.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, DecodeError> {
    bincode::serde::decode_from_slice(bytes, bincode::config::legacy()).map(|(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::datatype::rdb_data::{RDBCalendar, RDBCalendarEnvelope};
    use crate::datatype::test_helpers::fixture_path;

    use pretty_assertions_sorted::assert_eq;

    // bincode 1 wrote these fixtures, so a byte-identical re-encode proves the wire format matches.
    #[test]
    fn encode_matches_bincode_1_logical_dump_bytes() {
        let bytes = std::fs::read(fixture_path("rdb_calendar_logical_dump.bin")).unwrap();

        let rdb_calendar: RDBCalendar = decode(&bytes).unwrap();

        assert_eq!(encode(&rdb_calendar).unwrap(), bytes);
    }

    #[test]
    fn encode_matches_bincode_1_envelope_bytes() {
        let bytes = std::fs::read(fixture_path("rdb_calendar_envelope_mismatch.bin")).unwrap();

        let envelope: RDBCalendarEnvelope = decode(&bytes).unwrap();

        assert_eq!(encode(&envelope).unwrap(), bytes);
    }
}
