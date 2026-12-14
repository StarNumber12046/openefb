//! The UTC timestamps of the original connector.
//!
//! Newtonsoft serialises a UTC `DateTime` with seven fractional digits and
//! the `Z` suffix, so the port formats the moments the same way.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Formats a moment the way Newtonsoft formats a UTC `DateTime`.
///
/// A missing moment is `null` in the original, so it is `None` here.
pub(crate) fn format_utc(value: Option<SystemTime>) -> Option<String> {
    value.map(|time| {
        let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        let seconds = duration.as_secs();
        let ticks = duration.subsec_nanos() / 100;
        let (year, month, day, hour, minute, second) = civil_from_seconds(seconds as i64);
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ticks:07}Z")
    })
}

/// Reads a moment that [`format_utc`] wrote.
///
/// The original reads the moments of the cache of the account, so the port
/// reads them back with the same shape.
pub(crate) fn parse_utc(value: &str) -> Option<SystemTime> {
    let value = value.trim();
    let (date, time) = value.split_once('T')?;
    if !time.ends_with('Z') {
        return None;
    }
    let time = &time[..time.len() - 1];
    let (clock, fraction) = match time.split_once('.') {
        Some((clock, fraction)) => (clock, fraction),
        None => (time, ""),
    };
    if !fraction.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut clock_parts = clock.split(':');
    let hour: u64 = clock_parts.next()?.parse().ok()?;
    let minute: u64 = clock_parts.next()?.parse().ok()?;
    let second: u64 = clock_parts.next()?.parse().ok()?;
    if clock_parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let ticks: u32 = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u32>().ok()?
    };
    let seconds = days_from_civil(year, month, day) * 86_400
        + hour as i64 * 3_600
        + minute as i64 * 60
        + second as i64;
    Some(UNIX_EPOCH + Duration::new(seconds as u64, ticks * 100))
}

/// Turns a number of seconds since the Unix epoch into its calendar parts.
///
/// The connector only needs the UTC calendar, so the port uses the civil
/// calendar algorithm of Howard Hinnant instead of a time zone database.
pub(crate) fn civil_from_seconds(seconds: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = seconds.div_euclid(86_400);
    let remainder = seconds.rem_euclid(86_400);
    let hour = (remainder / 3_600) as u32;
    let minute = ((remainder % 3_600) / 60) as u32;
    let second = (remainder % 60) as u32;

    // The civil calendar of Howard Hinnant, shifted to the year zero.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };

    (year, month, day, hour, minute, second)
}

/// Turns a calendar date into the number of days since the Unix epoch.
///
/// The inverse of [`civil_from_seconds`] for the date part.
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_prime = if month > 2 { month - 3 } else { month + 9 } as i64;
    let day_of_year = (153 * month_prime + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::{civil_from_seconds, days_from_civil, format_utc, parse_utc};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn formats_a_moment_like_newtonsoft() {
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(
            format_utc(Some(time)).as_deref(),
            Some("2023-11-14T22:13:20.0000000Z")
        );
    }

    #[test]
    fn formats_the_epoch() {
        assert_eq!(
            format_utc(Some(UNIX_EPOCH)).as_deref(),
            Some("1970-01-01T00:00:00.0000000Z")
        );
    }

    #[test]
    fn omits_a_missing_moment() {
        assert_eq!(format_utc(None), None);
    }

    #[test]
    fn reads_a_moment_again() {
        let time = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
        let formatted = format_utc(Some(time)).expect("the moment");
        assert_eq!(parse_utc(&formatted), Some(time));
        assert!(parse_utc("2026-12-14T12:00:00.0000000Z").is_some());
        assert_eq!(parse_utc("not a moment"), None);
    }

    #[test]
    fn splits_the_epoch_into_calendar_parts() {
        assert_eq!(civil_from_seconds(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(
            civil_from_seconds(1_700_000_000),
            (2023, 11, 14, 22, 13, 20)
        );
    }

    #[test]
    fn counts_the_days_since_the_epoch() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2025, 1, 23), 20_111);
        assert_eq!(
            civil_from_seconds(days_from_civil(2026, 12, 13) * 86_400),
            (2026, 12, 13, 0, 0, 0)
        );
    }
}
