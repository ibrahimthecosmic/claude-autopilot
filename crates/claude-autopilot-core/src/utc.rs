//! UTC timestamps for log lines and log file names, from Unix time (no time zone database, no clock).
//!
//! Spec: specs/autopilot.md "Processes and channels" (the log).

/// `2026-12-09T14:30:05.123Z`, from seconds and milliseconds since the epoch.
#[must_use]
pub fn timestamp(unix_secs: i64, millis: u32) -> String {
    let (y, mo, d, h, mi, s) = civil(unix_secs);
    format!(
        "{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{:03}Z",
        millis.min(999)
    )
}

/// `20261209T143005Z`: the compact form, for file names.
#[must_use]
pub fn compact(unix_secs: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(unix_secs);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// Unix seconds of `2026-12-16T01:59:59Z` (fractional seconds and a
/// `+00:00` offset accepted, other offsets refused): the form cswap writes.
#[must_use]
pub fn parse(text: &str) -> Option<i64> {
    let t = text
        .strip_suffix('Z')
        .or_else(|| text.strip_suffix("+00:00"))?;
    let t = t.split_once('.').map_or(t, |(whole, frac)| {
        if frac.bytes().all(|b| b.is_ascii_digit()) {
            whole
        } else {
            ""
        }
    });
    let b = t.as_bytes();
    if b.len() != 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let s = t.get(r)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, min, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    // Howard Hinnant's `days_from_civil`.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec)
}

/// `2026-12-16 01:59`: a minute, for text Claude reads.
#[must_use]
pub fn minute(unix_secs: i64) -> String {
    let (y, mo, d, h, mi, _) = civil(unix_secs);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

/// Year, month, day, hour, minute, second of a Unix time, proleptic
/// Gregorian (Howard Hinnant's `civil_from_days`).
fn civil(unix_secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = unix_secs.div_euclid(86_400);
    let secs = unix_secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    // Each value is bounded by the arithmetic above (day < 32, month < 13,
    // second of day < 86,400), so the narrowing is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (
        y,
        m as u32,
        d as u32,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        assert_eq!(timestamp(0, 0), "1970-01-01T00:00:00.000Z");
        // `date -u -d @1765290605` → Tue Dec  9 14:30:05 UTC 2025
        assert_eq!(timestamp(1_765_290_605, 7), "2025-12-09T14:30:05.007Z");
        // A leap day.
        assert_eq!(compact(951_782_400), "20000229T000000Z");
        assert_eq!(compact(-1), "19691231T235959Z");
    }

    #[test]
    fn parse_reads_what_timestamp_writes() {
        for t in [0, 951_782_400, 1_765_290_605, 1_797_386_399] {
            assert_eq!(parse(&compact_iso(t)), Some(t), "{t}");
        }
        assert_eq!(
            parse("2026-12-16T01:59:59.123Z"),
            parse("2026-12-16T01:59:59Z")
        );
        assert_eq!(
            parse("2026-12-16T01:59:59+00:00"),
            parse("2026-12-16T01:59:59Z")
        );
        for bad in [
            "",
            "2026-12-16T01:59:59",
            "2026-12-16T01:59:59+02:00",
            "2026-13-16T01:59:59Z",
            "2026-12-16 01:59:59Z",
            "2026-12-16T01:59:59.xZ",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(minute(1_765_290_605), "2025-12-09 14:30");
    }

    fn compact_iso(t: i64) -> String {
        let s = timestamp(t, 0);
        s.replace(".000Z", "Z")
    }
}
