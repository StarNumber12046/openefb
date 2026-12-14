//! The local time of the computer.
//!
//! The original shows the day of the change of a manual in the local time
//! of the computer. The port asks Windows for the rules of the time zone of
//! the year of the moment and turns the moment into the local time.

use std::time::SystemTime;

/// The names of the months of the English calendar.
const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Formats the day of a moment in the local time of the computer.
///
/// The original formats the moment of the change of a manual with
/// `dd MMMM yyyy`.
pub(crate) fn format_day(time: SystemTime) -> String {
    let (year, month, day) = local_calendar(time);
    let month = MONTH_NAMES
        .get(month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("January");
    format!("{day:02} {month} {year}")
}

/// The calendar parts of a moment in the local time of the computer.
#[cfg(windows)]
fn local_calendar(time: SystemTime) -> (i64, u32, u32) {
    let (year, month, day, _, _, _, _) = local_moment(time);
    (year, month, day)
}

/// The parts of a moment in the local time of the computer.
///
/// The original names the files of the screenshots with the local time of the
/// computer, so the port needs the hour and the minute as well.
#[cfg(windows)]
fn local_moment(time: SystemTime) -> (i64, u32, u32, u32, u32, u32, u16) {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::Time::{
        GetDynamicTimeZoneInformation, GetTimeZoneInformationForYear,
        SystemTimeToTzSpecificLocalTime, DYNAMIC_TIME_ZONE_INFORMATION, TIME_ZONE_INFORMATION,
    };

    let duration = time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let (year, month, day, hour, minute, second) =
        super::utc::civil_from_seconds(duration.as_secs() as i64);
    let universal = SYSTEMTIME {
        wYear: year as u16,
        wMonth: month as u16,
        wDayOfWeek: 0,
        wDay: day as u16,
        wHour: hour as u16,
        wMinute: minute as u16,
        wSecond: second as u16,
        wMilliseconds: duration.subsec_millis() as u16,
    };

    // The rules of the time zone of the year of the moment decide whether
    // the moment lies in the daylight saving time.
    unsafe {
        let mut dynamic = DYNAMIC_TIME_ZONE_INFORMATION::default();
        GetDynamicTimeZoneInformation(&mut dynamic);
        let mut rules = TIME_ZONE_INFORMATION::default();
        if GetTimeZoneInformationForYear(year as u16, Some(&dynamic), &mut rules).is_err() {
            return (
                year,
                month,
                day,
                hour,
                minute,
                second,
                duration.subsec_millis() as u16,
            );
        }
        let mut local = SYSTEMTIME::default();
        if SystemTimeToTzSpecificLocalTime(Some(&rules), &universal, &mut local).is_err() {
            return (
                year,
                month,
                day,
                hour,
                minute,
                second,
                duration.subsec_millis() as u16,
            );
        }
        (
            i64::from(local.wYear),
            u32::from(local.wMonth),
            u32::from(local.wDay),
            u32::from(local.wHour),
            u32::from(local.wMinute),
            u32::from(local.wSecond),
            local.wMilliseconds,
        )
    }
}

/// The calendar parts of a moment in the local time of the computer.
///
/// The port only ships the Windows build of the connector, so the other
/// platforms fall back to the UTC calendar.
#[cfg(not(windows))]
fn local_calendar(time: SystemTime) -> (i64, u32, u32) {
    let (year, month, day, _, _, _, _) = local_moment(time);
    (year, month, day)
}

/// The parts of a moment in the local time of the computer.
#[cfg(not(windows))]
fn local_moment(time: SystemTime) -> (i64, u32, u32, u32, u32, u32, u16) {
    let duration = time
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let (year, month, day, hour, minute, second) =
        super::utc::civil_from_seconds(duration.as_secs() as i64);
    (
        year,
        month,
        day,
        hour,
        minute,
        second,
        duration.subsec_millis() as u16,
    )
}

/// Names a moment with the stamp that the original uses for the files of the
/// screenshots.
///
/// The stamp holds the year, the month, the day, the hour, the minute, the
/// second and the millisecond of the local time of the computer.
pub(crate) fn format_file_stamp(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second, millis) = local_moment(time);
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}_{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::{format_day, MONTH_NAMES};
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn formats_the_day_of_a_moment() {
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let day = format_day(time);
        // The moment is the 14th of November 2023 in UTC, so the local
        // calendar of the computer lies around that day.
        assert!(day.ends_with(" 2023"), "{day}");
        assert!(
            day.starts_with("13 ") || day.starts_with("14 ") || day.starts_with("15 "),
            "{day}"
        );
        let parts = day.split(' ').collect::<Vec<_>>();
        assert_eq!(parts.len(), 3, "{day}");
        assert_eq!(parts[0].len(), 2, "{day}");
        assert!(
            parts[0].chars().all(|character| character.is_ascii_digit()),
            "{day}"
        );
        assert!(MONTH_NAMES.contains(&parts[1]), "{day}");
    }
}
