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
}
