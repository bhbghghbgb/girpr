//! The named UTC timestamp formats shared across the workspace.
//!
//! A stamp is a byte contract: file names, capture ids, manifest ids, request
//! logs and lock bodies all carry one of these spellings and are compared or
//! parsed verbatim. The formats are deliberately distinct — six fractional
//! digits and a `Z` suffix for the sortable stamp, millisecond precision and a
//! `Z` suffix for request logs, whole seconds for the manifest, and chrono's
//! default RFC 3339 for the lock body. Each has one definition here and one
//! name; none is a parameter of another.
//!
//! Every formatter takes the instant as an argument (so a caller can stamp the
//! moment a run *started* rather than the moment it asks) and has a `_now`
//! companion for the common case. The leaf owns chrono so its callers do not.

// Unit tests assert with `unwrap`/`expect`; the lint is for code a user runs.
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use std::fmt;

use chrono::{DateTime, Datelike, SecondsFormat, Timelike, Utc};

/// Scratch room for the millisecond spelling: 24 bytes for a four-digit year,
/// 26 for chrono's signed five-digit rendering of an out-of-range one.
const MILLIS_STAMP_BYTES: usize = 32;

/// The compact, sortable stamp: `20261014T101500.000000Z`.
///
/// Six fractional digits, a literal `T` separator and a literal `Z` suffix —
/// the spelling is pinned, so none of those may change. Sortable as text, so a
/// `logs/` directory or a bundle root reads oldest-first when listed by name.
pub fn compact_stamp(now: &DateTime<Utc>) -> String {
    now.format("%Y%m%dT%H%M%S%.6fZ").to_string()
}

/// The compact stamp for the current instant.
pub fn compact_stamp_now() -> String {
    compact_stamp(&Utc::now())
}

/// RFC 3339 in UTC, millisecond precision, with a `Z` suffix.
///
/// Spelled by [`write_rfc3339_millis_z`] so the owned `String` and the
/// allocation-free caller-owned sink cannot drift apart.
#[allow(clippy::expect_used)]
pub fn rfc3339_millis_z(now: &DateTime<Utc>) -> String {
    let mut buf = [0u8; MILLIS_STAMP_BYTES];
    let len = millis_stamp_bytes(now, &mut buf);
    // Every byte written is ASCII; the only failure is a caller passing a
    // non-UTF-8 slice, which this fixed scratch buffer cannot produce.
    let text = std::str::from_utf8(&buf[..len]).expect("a stamp is ASCII");
    let mut out = String::with_capacity(len);
    out.push_str(text);
    out
}

/// The millisecond RFC 3339 spelling for the current instant.
pub fn rfc3339_millis_z_now() -> String {
    rfc3339_millis_z(&Utc::now())
}

/// Write the two decimal digits of a 0..=99 value at `i`, advancing it.
fn two_digits(out: &mut [u8; MILLIS_STAMP_BYTES], i: &mut usize, v: u32) {
    out[*i] = b'0' + (v / 10) as u8;
    out[*i + 1] = b'0' + (v % 10) as u8;
    *i += 2;
}

/// Write the same bytes chrono's `to_rfc3339_opts(SecondsFormat::Millis,
/// true)` publishes for a UTC datetime into `out`, returning the used length.
///
/// The byte rules are fixed-width and mirror chrono's own writer: a four-digit
/// year (or its explicit sign for an out-of-range one), `-MM-DDTHH:MM:SS`,
/// three fractional digits truncated from the nanosecond field, and `Z`.
/// Writing bytes directly keeps the hot path free of both an allocation and
/// the formatting machinery a `write!` per field would pull in.
fn millis_stamp_bytes(now: &DateTime<Utc>, out: &mut [u8; MILLIS_STAMP_BYTES]) -> usize {
    let mut i = 0;
    let year = now.year();
    if (0..=9999).contains(&year) {
        two_digits(out, &mut i, (year / 100) as u32);
        two_digits(out, &mut i, (year % 100) as u32);
    } else {
        // One rare branch uses chrono's own spelling so the signed form can
        // never drift from it; `Utc::now()` never takes this path.
        let signed = format!("{year:+05}");
        out[i..i + signed.len()].copy_from_slice(signed.as_bytes());
        i += signed.len();
    }
    out[i] = b'-';
    i += 1;
    two_digits(out, &mut i, now.month());
    out[i] = b'-';
    i += 1;
    two_digits(out, &mut i, now.day());
    out[i] = b'T';
    i += 1;
    let mut sec = now.second();
    let mut nano = now.nanosecond();
    if nano >= 1_000_000_000 {
        sec += 1;
        nano -= 1_000_000_000;
    }
    two_digits(out, &mut i, now.hour());
    out[i] = b':';
    i += 1;
    two_digits(out, &mut i, now.minute());
    out[i] = b':';
    i += 1;
    two_digits(out, &mut i, sec);
    out[i] = b'.';
    i += 1;
    let ms = nano / 1_000_000;
    out[i] = b'0' + (ms / 100) as u8;
    out[i + 1] = b'0' + ((ms / 10) % 10) as u8;
    out[i + 2] = b'0' + (ms % 10) as u8;
    i += 3;
    out[i] = b'Z';
    i += 1;
    i
}

/// Write the same spelling as [`rfc3339_millis_z`] into a caller-owned sink.
///
/// A request log records one stamp per attempt; at ~113 k requests that is
/// one owned `String` per row. Writing into the record's own inline storage
/// removes that allocation without changing a byte of the published spelling.
pub fn write_rfc3339_millis_z<W: fmt::Write + ?Sized>(
    now: &DateTime<Utc>,
    out: &mut W,
) -> fmt::Result {
    let mut buf = [0u8; MILLIS_STAMP_BYTES];
    let len = millis_stamp_bytes(now, &mut buf);
    let text = std::str::from_utf8(&buf[..len]).map_err(|_| fmt::Error)?;
    out.write_str(text)
}

/// [`write_rfc3339_millis_z`] for the current instant.
pub fn write_rfc3339_millis_z_now<W: fmt::Write + ?Sized>(out: &mut W) -> fmt::Result {
    write_rfc3339_millis_z(&Utc::now(), out)
}

/// Write the current instant's millisecond spelling straight into `out`,
/// returning the number of bytes used. This is the allocation-free seam the
/// request record uses to fill its own inline storage.
pub fn write_rfc3339_millis_z_now_bytes(out: &mut [u8; MILLIS_STAMP_BYTES]) -> usize {
    millis_stamp_bytes(&Utc::now(), out)
}

/// RFC 3339 in UTC, whole-second precision, with a `Z` suffix.
pub fn rfc3339_secs_z(now: &DateTime<Utc>) -> String {
    now.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// RFC 3339 as chrono renders it by default, used by the lock body's `started`
/// field. Unlike the two spellings above this carries chrono's own offset
/// rendering and automatic fractional precision; it is its own named format.
pub fn rfc3339(now: &DateTime<Utc>) -> String {
    now.to_rfc3339()
}

/// The default RFC 3339 spelling for the current instant.
pub fn rfc3339_now() -> String {
    rfc3339(&Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instant() -> DateTime<Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-10-14T10:15:00Z")
            .expect("a valid instant")
            .with_timezone(&Utc)
    }

    /// The four names stay distinct and each keeps its exact spelling.
    #[test]
    fn each_named_format_keeps_its_own_spelling() {
        let t = instant();
        assert_eq!(compact_stamp(&t), "20261014T101500.000000Z");
        assert_eq!(rfc3339_millis_z(&t), "2026-10-14T10:15:00.000Z");
        assert_eq!(rfc3339_secs_z(&t), "2026-10-14T10:15:00Z");
        assert_eq!(rfc3339(&t), "2026-10-14T10:15:00+00:00");
    }

    /// Each formatter is still the exact expression its caller used before the
    /// move, including for an instant with a fractional part.
    #[test]
    fn formatters_match_the_original_expressions() {
        let t = instant() + chrono::Duration::milliseconds(123);
        assert_eq!(
            compact_stamp(&t),
            t.format("%Y%m%dT%H%M%S%.6fZ").to_string()
        );
        assert_eq!(
            rfc3339_millis_z(&t),
            t.to_rfc3339_opts(SecondsFormat::Millis, true)
        );
        assert_eq!(
            rfc3339_secs_z(&t),
            t.to_rfc3339_opts(SecondsFormat::Secs, true)
        );
        assert_eq!(rfc3339(&t), t.to_rfc3339());
    }

    /// The allocation-free writer is byte-identical to the owned spelling for
    /// zero, fractional and out-of-range years - the request log's `ts` is the
    /// same string whichever seam renders it.
    #[test]
    fn the_millis_writer_matches_the_owned_spelling() {
        let base = instant();
        let mut instants = vec![
            base,
            base + chrono::Duration::milliseconds(1),
            base + chrono::Duration::milliseconds(999),
            base + chrono::Duration::seconds(1),
        ];
        instants.push(base.with_year(12345).expect("year 12345 is in range"));
        instants.push(base.with_year(-1234).expect("year -1234 is in range"));
        for t in instants {
            let mut written = String::new();
            write_rfc3339_millis_z(&t, &mut written).expect("a String sink cannot fail");
            assert_eq!(written, rfc3339_millis_z(&t), "{t}");
            assert_eq!(
                written,
                t.to_rfc3339_opts(SecondsFormat::Millis, true),
                "{t}"
            );
        }
    }

    /// The compact stamp keeps the shape its old home pinned.
    #[test]
    fn the_compact_stamp_keeps_its_shape() {
        let stamp = compact_stamp_now();
        assert_eq!(stamp.len(), 23, "{stamp}");
        assert_eq!(stamp.as_bytes()[8], b'T');
        assert_eq!(stamp.as_bytes()[15], b'.');
        assert_eq!(stamp.as_bytes()[22], b'Z');
    }

    /// A supplied instant still orders the way a named file needs it to.
    #[test]
    fn a_supplied_instant_orders_as_before() {
        let t = instant();
        let later = t + chrono::Duration::seconds(1);
        assert!(compact_stamp(&later) > compact_stamp(&t));
    }
}
