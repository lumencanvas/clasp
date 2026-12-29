//! OPC UA time: 100 nanosecond ticks since 1601-01-01 UTC (Part 6,
//! 5.2.2.5), and the RFC 3339 text the JSON mapping writes it as.

use std::fmt;

/// Ticks from 1601-01-01 to 1970-01-01.
const UNIX_EPOCH: i64 = 116_444_736_000_000_000;
const TICKS_PER_SECOND: i64 = 10_000_000;
const SECONDS_PER_DAY: i64 = 86_400;

/// A time as OPC UA sends it. Zero is "no time".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DateTime(pub i64);

impl DateTime {
    /// The time `micros` microseconds after 1970-01-01 UTC.
    pub fn from_unix_micros(micros: i64) -> DateTime {
        DateTime(micros.saturating_mul(10).saturating_add(UNIX_EPOCH))
    }

    /// Whether this is OPC UA's "no time" (zero or before it).
    pub fn is_null(&self) -> bool {
        self.0 <= 0
    }

    /// Microseconds since 1970-01-01 UTC; None for no time.
    pub fn unix_micros(&self) -> Option<i64> {
        (!self.is_null() && self.0 != i64::MAX).then(|| (self.0 - UNIX_EPOCH).div_euclid(10))
    }

    /// The time as RFC 3339 in UTC, with as many fraction digits as it
    /// needs (up to seven); None for no time.
    pub fn to_rfc3339(&self) -> Option<String> {
        if self.is_null() || self.0 == i64::MAX {
            return None;
        }
        let since = self.0 - UNIX_EPOCH;
        let seconds = since.div_euclid(TICKS_PER_SECOND);
        let ticks = since.rem_euclid(TICKS_PER_SECOND);
        let days = seconds.div_euclid(SECONDS_PER_DAY);
        let of_day = seconds.rem_euclid(SECONDS_PER_DAY);
        let (y, m, d) = civil_from_days(days);
        let mut text = format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
            of_day / 3600,
            of_day % 3600 / 60,
            of_day % 60
        );
        if ticks != 0 {
            let fraction = format!("{ticks:07}");
            text.push('.');
            text.push_str(fraction.trim_end_matches('0'));
        }
        text.push('Z');
        Some(text)
    }

    /// Read RFC 3339 (`2026-12-28T10:15:30.25Z`, or with an offset such as
    /// `+01:00`; a space may stand for the `T`). Digits past the seventh
    /// of a fraction are dropped.
    pub fn parse_rfc3339(text: &str) -> Option<DateTime> {
        let text = text.trim();
        let b = text.as_bytes();
        if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') {
            return None;
        }
        if b[13] != b':' || b[16] != b':' {
            return None;
        }
        let num = |from: usize, to: usize| -> Option<i64> {
            let part = text.get(from..to)?;
            part.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| part.parse().ok())?
        };
        let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
        let (h, mi, s) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
        if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
            return None;
        }
        let mut at = 19;
        let mut ticks = 0i64;
        if b.get(at) == Some(&b'.') {
            at += 1;
            let start = at;
            while b.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            if at == start {
                return None;
            }
            let digits = &text[start..at.min(start + 7)];
            ticks = digits.parse::<i64>().ok()? * 10i64.pow(7 - digits.len() as u32);
        }
        let offset = match &text[at..] {
            "Z" | "z" => 0,
            zone if zone.len() == 6 && matches!(zone.as_bytes()[0], b'+' | b'-') => {
                let zh: i64 = zone.get(1..3)?.parse().ok()?;
                let zm: i64 = zone.get(4..6)?.parse().ok()?;
                let sign = if zone.starts_with('-') { -1 } else { 1 };
                sign * (zh * 3600 + zm * 60)
            }
            _ => return None,
        };
        let days = days_from_civil(y, mo as u32, d as u32);
        let seconds = days * SECONDS_PER_DAY + h * 3600 + mi * 60 + s - offset;
        Some(DateTime(seconds * TICKS_PER_SECOND + ticks + UNIX_EPOCH))
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.to_rfc3339() {
            Some(text) => f.write_str(&text),
            None => f.write_str("no time"),
        }
    }
}

/// Year, month and day of a day count from 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The day count from 1970-01-01 of a year, month and day.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from(if m > 2 { m - 3 } else { m + 9 });
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_and_text() {
        let t = DateTime::from_unix_micros(1_766_916_930_250_000);
        assert_eq!(t.to_rfc3339().unwrap(), "2025-12-28T10:15:30.25Z");
        assert_eq!(t.unix_micros(), Some(1_766_916_930_250_000));
        assert_eq!(DateTime::parse_rfc3339("2025-12-28T10:15:30.25Z"), Some(t));
        assert_eq!(
            DateTime::parse_rfc3339("2025-12-28T11:15:30.250+01:00"),
            Some(t)
        );
        assert_eq!(DateTime::parse_rfc3339("2025-12-28 10:15:30.25Z"), Some(t));
        assert_eq!(DateTime(0).to_rfc3339(), None);
        assert!(DateTime(0).is_null());
    }

    #[test]
    fn far_times_and_seven_digits() {
        // open62541's JSON test writes this time.
        let t = DateTime::parse_rfc3339("1601-01-13T20:38:31.1111111Z").unwrap();
        assert_eq!(t.to_rfc3339().unwrap(), "1601-01-13T20:38:31.1111111Z");
        let t = DateTime::parse_rfc3339("2000-02-29T00:00:00Z").unwrap();
        assert_eq!(t.to_rfc3339().unwrap(), "2000-02-29T00:00:00Z");
        assert_eq!(DateTime::parse_rfc3339("2000-13-01T00:00:00Z"), None);
        assert_eq!(DateTime::parse_rfc3339("yesterday"), None);
        assert_eq!(DateTime::parse_rfc3339("2000-01-01T00:00:00"), None);
    }
}
