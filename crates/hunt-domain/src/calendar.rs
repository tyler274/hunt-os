#![forbid(unsafe_code)]

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ids::{validate_iso_date, DomainError};

const SECS_PER_DAY: i64 = 86_400;

/// Time zone that defines when a campaign day starts and ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CampaignTimeZone {
    /// `America/Phoenix` observes MST (UTC-07:00) all year, with no daylight saving time.
    AmericaPhoenix,
}

impl CampaignTimeZone {
    pub fn iana_name(self) -> &'static str {
        match self {
            Self::AmericaPhoenix => "America/Phoenix",
        }
    }

    fn utc_offset_secs(self) -> i64 {
        match self {
            Self::AmericaPhoenix => -7 * 3_600,
        }
    }

    /// Returns the local calendar date in this zone at `unix_secs` seconds since the epoch.
    pub fn date_at(self, unix_secs: i64) -> CalendarDate {
        let local_days = (unix_secs + self.utc_offset_secs()).div_euclid(SECS_PER_DAY);
        CalendarDate::from_days_since_epoch(local_days)
    }

    /// Returns the local date and `(hour, minute)` in this zone at `unix_secs`.
    pub fn local_clock(self, unix_secs: i64) -> (CalendarDate, u8, u8) {
        let local = unix_secs + self.utc_offset_secs();
        let secs_of_day = local.rem_euclid(SECS_PER_DAY);
        let hour = u8::try_from(secs_of_day / 3_600).unwrap_or(0);
        let minute = u8::try_from((secs_of_day % 3_600) / 60).unwrap_or(0);
        (self.date_at(unix_secs), hour, minute)
    }

    /// Returns the local calendar date of a UTC `YYYY-MM-DDTHH:MM:SSZ` audit timestamp.
    pub fn date_of_utc_timestamp(self, raw: &str) -> Result<CalendarDate, DomainError> {
        Ok(self.date_at(parse_utc_timestamp(raw)?))
    }
}

/// Parses a UTC `YYYY-MM-DDTHH:MM:SSZ` timestamp into seconds since the Unix epoch.
pub fn parse_utc_timestamp(raw: &str) -> Result<i64, DomainError> {
    let invalid = || DomainError::InvalidTimestamp {
        value: raw.to_owned(),
    };
    let trimmed = raw.trim();
    let (date, time) = trimmed.split_once('T').ok_or_else(invalid)?;
    let time = time.strip_suffix('Z').ok_or_else(invalid)?;
    let date = CalendarDate::parse(date)?;
    let mut parts = time.split(':').map(|part| part.parse::<i64>().ok());
    let (Some(Some(hour)), Some(Some(minute)), Some(Some(second)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..61).contains(&second) {
        return Err(invalid());
    }
    Ok(date.days_since_epoch() * SECS_PER_DAY + hour * 3_600 + minute * 60 + second)
}

/// Validated `YYYY-MM-DD` calendar date.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CalendarDate {
    year: i64,
    month: u8,
    day: u8,
}

impl CalendarDate {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let trimmed = raw.trim();
        validate_iso_date(trimmed)?;
        let field = |range: std::ops::Range<usize>| trimmed[range].parse::<i64>().ok();
        let (Some(year), Some(month), Some(day)) = (field(0..4), field(5..7), field(8..10)) else {
            return Err(DomainError::InvalidDate {
                value: raw.to_owned(),
            });
        };
        let date = Self {
            year,
            month: u8::try_from(month).unwrap_or(0),
            day: u8::try_from(day).unwrap_or(0),
        };
        if Self::from_days_since_epoch(date.days_since_epoch()) != date {
            return Err(DomainError::InvalidDate {
                value: raw.to_owned(),
            });
        }
        Ok(date)
    }

    /// Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
    pub fn days_since_epoch(&self) -> i64 {
        let month = i64::from(self.month);
        let year = if month <= 2 { self.year - 1 } else { self.year };
        let era = year.div_euclid(400);
        let yoe = year - era * 400;
        let mp = (month + 9) % 12;
        let doy = (153 * mp + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// Inverse of [`Self::days_since_epoch`] (Howard Hinnant's `civil_from_days`).
    pub fn from_days_since_epoch(days: i64) -> Self {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        Self {
            year,
            month: u8::try_from(month).unwrap_or(1),
            day: u8::try_from(day).unwrap_or(1),
        }
    }
}

impl fmt::Display for CalendarDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl TryFrom<String> for CalendarDate {
    type Error = DomainError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<CalendarDate> for String {
    fn from(value: CalendarDate) -> Self {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(raw_date: &str, hour: i64, minute: i64) -> i64 {
        CalendarDate::parse(raw_date)
            .expect("date")
            .days_since_epoch()
            * SECS_PER_DAY
            + hour * 3_600
            + minute * 60
    }

    #[test]
    fn phoenix_day_ends_at_seven_utc() {
        let zone = CampaignTimeZone::AmericaPhoenix;
        // 23:30 MST on Dec 15 is 06:30 UTC on Dec 16.
        assert_eq!(
            zone.date_at(utc("2026-12-16", 6, 30)).to_string(),
            "2026-12-15"
        );
        assert_eq!(
            zone.date_at(utc("2026-12-16", 6, 59)).to_string(),
            "2026-12-15"
        );
        let (date, hour, minute) = zone.local_clock(utc("2026-12-16", 6, 30));
        assert_eq!(
            (date.to_string(), hour, minute),
            ("2026-12-15".to_owned(), 23, 30)
        );
        // Midnight MST starts the next campaign day.
        assert_eq!(
            zone.date_at(utc("2026-12-16", 7, 0)).to_string(),
            "2026-12-16"
        );
        // No daylight saving shift in July.
        assert_eq!(
            zone.date_at(utc("2026-07-02", 6, 59)).to_string(),
            "2026-07-01"
        );

        assert_eq!(
            zone.date_of_utc_timestamp("2026-12-16T06:30:00Z")
                .expect("timestamp")
                .to_string(),
            "2026-12-15"
        );
        for raw in ["2026-12-16", "2026-12-16T06:30:00", "2026-12-16T25:00:00Z"] {
            assert!(
                zone.date_of_utc_timestamp(raw).is_err(),
                "{raw} must be rejected"
            );
        }
    }

    #[test]
    fn calendar_dates_round_trip_and_reject_impossible_days() {
        for raw in ["1970-01-01", "2024-02-29", "2026-12-31", "2100-12-31"] {
            let date = CalendarDate::parse(raw).expect("valid");
            assert_eq!(date.to_string(), raw);
            assert_eq!(
                CalendarDate::from_days_since_epoch(date.days_since_epoch()),
                date
            );
        }
        assert_eq!(
            CalendarDate::parse("2026-12-16")
                .expect("date")
                .days_since_epoch()
                - CalendarDate::parse("2026-11-16")
                    .expect("date")
                    .days_since_epoch(),
            30
        );
        for raw in ["2026-02-29", "2026-04-31", "2026-13-01", "12/15/2026"] {
            assert!(CalendarDate::parse(raw).is_err(), "{raw} must be rejected");
        }
    }
}
