//! RFC 3339 rendering, parsing and serde support for message timestamps.
//!
//! Messages travel between producers and consumers that may run different
//! versions of this crate, so the timestamp encoding is a wire format, not an
//! implementation detail. Up to 0.6 the crate used `chrono`, which writes a
//! `DateTime<Utc>` as RFC 3339 in UTC with 0, 3, 6 or 9 fractional digits
//! (whichever is the shortest that represents the value exactly): serde wrote
//! a `Z` suffix (`"2026-01-02T03:04:05.120Z"`, see [`format`]) and
//! `to_rfc3339()`, used for the Kafka/NATS `timestamp` header and the SQS
//! `timestamp` message attribute, wrote `+00:00` (see [`format_offset`]). This
//! module writes exactly those forms, so output before and after the switch to
//! `time` is byte-identical, and parses any RFC 3339 timestamp (normalising it
//! to UTC, and accepting a space between date and time as chrono did), so
//! messages produced by older versions still load.

use serde::{Deserialize, Deserializer, Serializer, de::Error as _, ser::Error as _};
use std::fmt::Write as _;
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

/// Render `at` (converted to UTC) the way chrono's serde rendered a
/// `DateTime<Utc>`, with a `Z` suffix.
///
/// Returns `None` only if the instant cannot be represented in UTC (an
/// offset-shifted value at the very edge of `time`'s supported range).
pub(crate) fn format(at: OffsetDateTime) -> Option<String> {
    render(at, "Z")
}

/// Render `at` (converted to UTC) the way chrono's
/// `DateTime<Utc>::to_rfc3339()` did, with a `+00:00` suffix.
///
/// Returns `None` under the same condition as [`format`].
#[cfg_attr(
    not(any(feature = "kafka", feature = "nats", feature = "aws")),
    allow(dead_code)
)]
pub(crate) fn format_offset(at: OffsetDateTime) -> Option<String> {
    render(at, "+00:00")
}

fn render(at: OffsetDateTime, suffix: &str) -> Option<String> {
    let at = at.checked_to_offset(UtcOffset::UTC)?;
    let year = at.year();
    let mut out = String::with_capacity(30);
    // `write!` into a `String` cannot fail.
    let _ = if (0..=9999).contains(&year) {
        write!(out, "{year:04}")
    } else {
        write!(out, "{year:+05}")
    };
    let _ = write!(
        out,
        "-{:02}-{:02}T{:02}:{:02}:{:02}",
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute(),
        at.second()
    );
    let nanos = at.nanosecond();
    let _ = if nanos == 0 {
        Ok(())
    } else if nanos % 1_000_000 == 0 {
        write!(out, ".{:03}", nanos / 1_000_000)
    } else if nanos % 1_000 == 0 {
        write!(out, ".{:06}", nanos / 1_000)
    } else {
        write!(out, ".{nanos:09}")
    };
    out.push_str(suffix);
    Some(out)
}

/// Parse an RFC 3339 timestamp and normalise it to UTC.
///
/// Like chrono's `DateTime::parse_from_rfc3339`, a space is accepted in place
/// of the `T` separating date and time.
pub(crate) fn parse(s: &str) -> Result<OffsetDateTime, String> {
    let spaced = s.as_bytes().get(10) == Some(&b' ');
    let normalised;
    let text = if spaced {
        normalised = format!("{}T{}", &s[..10], &s[11..]);
        normalised.as_str()
    } else {
        s
    };
    OffsetDateTime::parse(text, &Rfc3339)
        .map_err(|e| format!("invalid RFC 3339 timestamp {s:?}: {e}"))?
        .checked_to_offset(UtcOffset::UTC)
        .ok_or_else(|| format!("timestamp {s:?} is out of range in UTC"))
}

/// `#[serde(with = "crate::rfc3339")]` for `OffsetDateTime` fields.
pub(crate) fn serialize<S: Serializer>(at: &OffsetDateTime, s: S) -> Result<S::Ok, S::Error> {
    let text = format(*at).ok_or_else(|| S::Error::custom("timestamp is out of range in UTC"))?;
    s.serialize_str(&text)
}

/// `#[serde(with = "crate::rfc3339")]` for `OffsetDateTime` fields.
pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<OffsetDateTime, D::Error> {
    let text = String::deserialize(d)?;
    parse(&text).map_err(D::Error::custom)
}

/// `#[serde(default, with = "crate::rfc3339::option")]` for
/// `Option<OffsetDateTime>` fields.
///
/// Not used by this crate's types yet; kept so the module matches the shared
/// implementation used across the armature crates.
#[allow(dead_code)]
pub(crate) mod option {
    use super::*;

    pub(crate) fn serialize<S: Serializer>(
        at: &Option<OffsetDateTime>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match at {
            Some(at) => super::serialize(at, s),
            None => s.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<OffsetDateTime>, D::Error> {
        match Option::<String>::deserialize(d)? {
            Some(text) => parse(&text).map(Some).map_err(D::Error::custom),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn formats_like_chrono() {
        assert_eq!(
            format(datetime!(2026-01-02 03:04:05 UTC)).unwrap(),
            "2026-01-02T03:04:05Z"
        );
        assert_eq!(
            format(datetime!(2026-01-02 03:04:05.12 UTC)).unwrap(),
            "2026-01-02T03:04:05.120Z"
        );
        assert_eq!(
            format(datetime!(2026-01-02 03:04:05.1234 UTC)).unwrap(),
            "2026-01-02T03:04:05.123400Z"
        );
        assert_eq!(
            format(datetime!(2026-01-02 03:04:05.000000001 UTC)).unwrap(),
            "2026-01-02T03:04:05.000000001Z"
        );
        // Non-UTC inputs are written in UTC, as `DateTime<Utc>` always was.
        assert_eq!(
            format(datetime!(2026-01-02 05:04:05 +02:00)).unwrap(),
            "2026-01-02T03:04:05Z"
        );
    }

    #[test]
    fn format_offset_matches_chrono_to_rfc3339() {
        assert_eq!(
            format_offset(datetime!(2026-01-02 03:04:05 UTC)).unwrap(),
            "2026-01-02T03:04:05+00:00"
        );
        assert_eq!(
            format_offset(datetime!(2026-01-02 05:04:05.1234 +02:00)).unwrap(),
            "2026-01-02T03:04:05.123400+00:00"
        );
    }

    #[test]
    fn parses_and_normalises_to_utc() {
        let at = parse("2026-01-02T05:04:05.5+02:00").unwrap();
        assert_eq!(at, datetime!(2026-01-02 03:04:05.5 UTC));
        assert_eq!(at.offset(), UtcOffset::UTC);
        assert_eq!(
            parse("2026-01-02 03:04:05Z").unwrap(),
            datetime!(2026-01-02 03:04:05 UTC)
        );
        assert!(parse("not a timestamp").is_err());
    }
}
