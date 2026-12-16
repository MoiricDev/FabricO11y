//! `#![no_std]`-compatible proleptic Gregorian civil calendar (Howard Hinnant algorithm).
//!
//! Pure Sans-I/O date and RFC 3339 arithmetic (`O(1)` time, `0 B` heap for date operations),
//! replacing external `chrono` calendar dependencies.

use core::fmt;
use core::str::FromStr;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Minimum supported year (matches proleptic Gregorian `chrono::NaiveDate` lower bound).
pub const MIN_YEAR: i32 = -262_143;
/// Maximum supported year (matches proleptic Gregorian `chrono::NaiveDate` upper bound).
pub const MAX_YEAR: i32 = 262_142;
/// Milliseconds in one UTC calendar day (`86_400_000`).
pub const MILLIS_PER_DAY: i64 = 86_400_000;
/// Seconds in one UTC calendar day (`86_400`).
pub const SECONDS_PER_DAY: i64 = 86_400;
/// Nanoseconds in one UTC calendar day.
pub const NANOS_PER_DAY: i128 = 86_400_000_000_000;

const MIN_UNIX_DAYS: i64 = days_from_civil(MIN_YEAR, 1, 1);
const MAX_UNIX_DAYS: i64 = days_from_civil(MAX_YEAR, 12, 31);

/// Proleptic Gregorian UTC calendar date (`YYYY-MM-DD`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    year: i32,
    month: u8,
    day: u8,
}

impl CivilDate {
    /// UNIX epoch (`1970-01-01`).
    pub const UNIX_EPOCH: Self = Self {
        year: 1970,
        month: 1,
        day: 1,
    };

    /// Constructs a validated `CivilDate` in `O(1)` time.
    #[must_use]
    pub const fn from_ymd_opt(year: i32, month: u32, day: u32) -> Option<Self> {
        if year < MIN_YEAR || year > MAX_YEAR || month < 1 || month > 12 || day < 1 {
            return None;
        }
        if day > days_in_month(year, month) {
            return None;
        }
        Some(Self {
            year,
            month: month as u8,
            day: day as u8,
        })
    }

    /// Returns the signed proleptic Gregorian year.
    #[must_use]
    pub const fn year(self) -> i32 {
        self.year
    }

    /// Returns the 1-indexed calendar month (`1..=12`).
    #[must_use]
    pub const fn month(self) -> u32 {
        self.month as u32
    }

    /// Returns the 1-indexed day of month (`1..=31`).
    #[must_use]
    pub const fn day(self) -> u32 {
        self.day as u32
    }

    /// Converts this civil date to signed days since `1970-01-01` in `O(1)` time.
    #[must_use]
    pub const fn to_unix_days(self) -> i64 {
        days_from_civil(self.year, self.month as u32, self.day as u32)
    }

    /// Converts signed days since `1970-01-01` to a `CivilDate` in `O(1)` time.
    #[must_use]
    pub const fn from_unix_days(days: i64) -> Option<Self> {
        if days < MIN_UNIX_DAYS || days > MAX_UNIX_DAYS {
            return None;
        }
        let (year, month, day) = civil_from_days(days);
        Some(Self { year, month, day })
    }

    /// Converts a Unix timestamp in milliseconds to its UTC `CivilDate` in `O(1)` time.
    ///
    /// Returns `None` if the timestamp falls outside `[MIN_YEAR, MAX_YEAR]`.
    #[must_use]
    pub const fn from_timestamp_ms_opt(ms: i64) -> Option<Self> {
        let days = ms.div_euclid(MILLIS_PER_DAY);
        Self::from_unix_days(days)
    }

    /// Converts a Unix timestamp in seconds to its UTC `CivilDate` in `O(1)` time.
    #[must_use]
    pub const fn from_timestamp_secs_opt(secs: i64) -> Option<Self> {
        let days = secs.div_euclid(SECONDS_PER_DAY);
        Self::from_unix_days(days)
    }

    /// Returns `self + days` if within range (`O(1)`).
    #[must_use]
    pub const fn checked_add_days(self, days: i64) -> Option<Self> {
        match self.to_unix_days().checked_add(days) {
            Some(next) => Self::from_unix_days(next),
            None => None,
        }
    }

    /// Returns `self - days` if within range (`O(1)`).
    #[must_use]
    pub const fn checked_sub_days(self, days: i64) -> Option<Self> {
        match self.to_unix_days().checked_sub(days) {
            Some(prev) => Self::from_unix_days(prev),
            None => None,
        }
    }

    /// Returns signed whole days elapsed from `earlier` to `self` (`self - earlier`, `O(1)`).
    #[must_use]
    pub const fn signed_days_since(self, earlier: Self) -> i64 {
        self.to_unix_days() - earlier.to_unix_days()
    }

    /// Converts `(self, hour, minute, second)` UTC to Unix milliseconds in `O(1)` time.
    #[must_use]
    pub const fn and_hms_utc_ms(self, hour: u32, minute: u32, second: u32) -> Option<i64> {
        if hour >= 24 || minute >= 60 || second >= 60 {
            return None;
        }
        let Some(day_ms) = self.to_unix_days().checked_mul(MILLIS_PER_DAY) else {
            return None;
        };
        let time_ms = ((hour as i64) * 3600 + (minute as i64) * 60 + (second as i64)) * 1000;
        day_ms.checked_add(time_ms)
    }

    /// Parses a strict `YYYY-MM-DD` date string in `O(1)` time.
    #[must_use]
    pub fn parse_ymd(raw: &str) -> Option<Self> {
        let bytes = raw.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        let year = parse_ascii_u32(&bytes[0..4])? as i32;
        let month = parse_ascii_u32(&bytes[5..7])?;
        let day = parse_ascii_u32(&bytes[8..10])?;
        Self::from_ymd_opt(year, month, day)
    }

    /// Formats `self` as `YYYY-MM-DD` (matching `chrono::NaiveDate::format("%Y-%m-%d")`).
    #[must_use]
    pub fn format_ymd(self) -> String {
        format!("{self}")
    }
}

impl fmt::Display for CivilDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.year < 0 {
            write!(
                f,
                "-{:04}-{:02}-{:02}",
                self.year.unsigned_abs(),
                self.month,
                self.day
            )
        } else {
            write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
        }
    }
}

impl FromStr for CivilDate {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_ymd(s).ok_or_else(|| format!("invalid YYYY-MM-DD civil date '{s}'"))
    }
}

impl Serialize for CivilDate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for CivilDate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse_ymd(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid civil date '{raw}'")))
    }
}

/// Formats a Unix timestamp in nanoseconds as RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SS.nnnnnnnnnZ`).
#[must_use]
pub fn format_rfc3339_ns(ts_ns: i64) -> Option<String> {
    let total = i128::from(ts_ns);
    let days = total.div_euclid(NANOS_PER_DAY) as i64;
    let rem_ns = total.rem_euclid(NANOS_PER_DAY) as u64;
    let date = CivilDate::from_unix_days(days)?;
    let secs_of_day = rem_ns / 1_000_000_000;
    let nanos = rem_ns % 1_000_000_000;
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    Some(format!(
        "{date}T{hour:02}:{minute:02}:{second:02}.{nanos:09}Z"
    ))
}

/// Returns `true` if `year` is a leap year in the proleptic Gregorian calendar.
#[must_use]
pub const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0) && (year % 100 != 0 || year % 400 == 0)
}

/// Returns the number of days in `month` (`1..=12`) of `year`.
#[must_use]
pub const fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's `days_from_civil` algorithm (`O(1)` integer arithmetic).
#[must_use]
pub const fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = (year as i64) - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Howard Hinnant's `civil_from_days` algorithm (`O(1)` integer arithmetic).
#[must_use]
pub const fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u8, d as u8)
}

fn parse_ascii_u32(bytes: &[u8]) -> Option<u32> {
    let mut acc = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(acc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_leap_years_and_roundtrip_match_gregorian_calendar() {
        assert_eq!(CivilDate::UNIX_EPOCH.to_unix_days(), 0);
        assert_eq!(CivilDate::from_unix_days(0), Some(CivilDate::UNIX_EPOCH));
        assert_eq!(
            CivilDate::from_timestamp_ms_opt(1_704_240_000_000),
            CivilDate::from_ymd_opt(2024, 1, 3)
        );
        assert_eq!(
            CivilDate::from_timestamp_ms_opt(1_704_240_000_000 - 1),
            CivilDate::from_ymd_opt(2024, 1, 2)
        );
        assert_eq!(
            CivilDate::from_timestamp_ms_opt(-1),
            CivilDate::from_ymd_opt(1969, 12, 31)
        );
        assert_eq!(CivilDate::from_timestamp_ms_opt(i64::MIN), None);
        assert!(CivilDate::from_ymd_opt(2000, 2, 29).is_some());
        assert!(CivilDate::from_ymd_opt(1900, 2, 29).is_none());
        assert!(CivilDate::from_ymd_opt(2024, 2, 29).is_some());
        assert!(CivilDate::from_ymd_opt(2023, 2, 29).is_none());
        assert_eq!(
            CivilDate::parse_ymd("2026-12-15"),
            CivilDate::from_ymd_opt(2026, 12, 15)
        );
        assert_eq!(CivilDate::parse_ymd("2026-2-5"), None);
        assert_eq!(
            format_rfc3339_ns(1_704_240_000_123_456_789).as_deref(),
            Some("2024-01-03T00:00:00.123456789Z")
        );
        for d in -50_000..=50_000 {
            let date = CivilDate::from_unix_days(d).unwrap();
            assert_eq!(date.to_unix_days(), d);
        }
    }
}
