//! The current time as the RFC 3339 UTC text that `sops` metadata and `age-keygen` files hold.

use std::time::{SystemTime, UNIX_EPOCH};

/// A day of the proleptic Gregorian calendar.
struct Date {
    year: u64,
    month: u64,
    day: u64,
}

/// The date `days` after 1970-01-01, by Howard Hinnant's `civil_from_days`.
const fn date(days: u64) -> Date {
    let shifted = days.wrapping_add(719_468);
    let era = shifted / 146_097;
    let of_era = shifted % 146_097;
    let leaps = (of_era / 1460).wrapping_sub(of_era / 36_524);
    let year_of_era = of_era.wrapping_sub(leaps).wrapping_sub(of_era / 146_096) / 365;
    let before_year = 365_u64
        .wrapping_mul(year_of_era)
        .wrapping_add(year_of_era / 4)
        .wrapping_sub(year_of_era / 100);
    let of_year = of_era.wrapping_sub(before_year);
    let march_month = 5_u64.wrapping_mul(of_year).wrapping_add(2) / 153;
    let before_month = 153_u64.wrapping_mul(march_month).wrapping_add(2) / 5;
    let month = (march_month.wrapping_add(2) % 12).wrapping_add(1);
    let year = year_of_era.wrapping_add(era.wrapping_mul(400));
    Date {
        year: year.wrapping_add(if month <= 2 { 1 } else { 0 }),
        month,
        day: of_year.wrapping_sub(before_month).wrapping_add(1),
    }
}

/// `seconds` after the Unix epoch, as `YYYY-MM-DDTHH:MM:SSZ`.
fn rfc3339(seconds: u64) -> String {
    let Date { year, month, day } = date(seconds / 86_400);
    let hour = seconds % 86_400 / 3600;
    let minute = seconds % 3600 / 60;
    let second = seconds % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// The current time.
pub(super) fn now() -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    rfc3339(since.map_or_default(|elapsed| elapsed.as_secs()))
}

#[cfg(test)]
mod tests {
    use super::rfc3339;

    #[test]
    fn known_moments_are_written_in_utc() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_798_761_599), "2026-12-31T23:59:59Z");
        assert_eq!(rfc3339(4_107_542_400), "2100-03-01T00:00:00Z");
    }
}
