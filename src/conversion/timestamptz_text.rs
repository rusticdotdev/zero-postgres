#[cfg(test)]
#[path = "timestamptz_text_tests.rs"]
pub(super) mod tests;

use crate::error::ConversionReason;

const USECS_PER_SEC: i64 = 1_000_000;

const SECS_PER_DAY: i64 = 86_400;

const PG_EPOCH_UNIX_DAYS: i64 = 10_957;

const NOT_DATESTYLE_ISO: ConversionReason =
    ConversionReason::Malformed("timestamptz text is not in the DateStyle ISO format");

pub(super) fn parse_timestamptz_usecs(bytes: &[u8]) -> Result<i64, ConversionReason> {
    match bytes {
        b"infinity" | b"-infinity" => Err(ConversionReason::OutOfRange("infinite timestamptz")),
        _ => {
            let (seconds, microsecond) = parse_finite(bytes).ok_or(NOT_DATESTYLE_ISO)?;
            seconds
                .checked_mul(USECS_PER_SEC)
                .and_then(|usecs| usecs.checked_add(i64::from(microsecond)))
                .ok_or(ConversionReason::OutOfRange("timestamp overflow"))
        }
    }
}

fn number2(tens: u8, ones: u8) -> Option<u32> {
    (tens.is_ascii_digit() && ones.is_ascii_digit())
        .then(|| u32::from(tens - b'0') * 10 + u32::from(ones - b'0'))
}

fn sexagesimal(tens: u8, ones: u8) -> Option<u32> {
    number2(tens, ones).filter(|&value| value < 60)
}

fn digit_count(bytes: &[u8], max: usize) -> usize {
    bytes
        .iter()
        .take(max + 1)
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(bytes.len().min(max + 1))
}

fn decimal(digits: &[u8]) -> u32 {
    digits
        .iter()
        .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'))
}

fn parse_finite(bytes: &[u8]) -> Option<(i64, u32)> {
    let year_len = digit_count(bytes, 6);
    if !(4..=6).contains(&year_len) {
        return None;
    }
    let (era_year, rest) = bytes.split_at(year_len);
    let [
        b'-',
        month_tens,
        month_ones,
        b'-',
        day_tens,
        day_ones,
        b' ',
        hour_tens,
        hour_ones,
        b':',
        minute_tens,
        minute_ones,
        b':',
        second_tens,
        second_ones,
        rest @ ..,
    ] = rest
    else {
        return None;
    };
    let (microsecond, rest) = match rest {
        [b'.', rest @ ..] => {
            let fraction_len = digit_count(rest, 6);
            if !(1..=6).contains(&fraction_len) {
                return None;
            }
            let (fraction, rest) = rest.split_at(fraction_len);
            (
                decimal(fraction) * 10_u32.pow(6 - fraction_len as u32),
                rest,
            )
        }
        _ => (0, rest),
    };
    let [
        sign @ (b'+' | b'-'),
        offset_hour_tens,
        offset_hour_ones,
        rest @ ..,
    ] = rest
    else {
        return None;
    };
    let offset_hours = number2(*offset_hour_tens, *offset_hour_ones)?;
    let (offset_minutes, offset_seconds, rest) = match rest {
        [
            b':',
            offset_minute_tens,
            offset_minute_ones,
            b':',
            offset_second_tens,
            offset_second_ones,
            rest @ ..,
        ] => (
            sexagesimal(*offset_minute_tens, *offset_minute_ones)?,
            sexagesimal(*offset_second_tens, *offset_second_ones)?,
            rest,
        ),
        [b':', offset_minute_tens, offset_minute_ones, rest @ ..] => (
            sexagesimal(*offset_minute_tens, *offset_minute_ones)?,
            0,
            rest,
        ),
        _ => (0, 0, rest),
    };
    let is_bc = match rest {
        [] => false,
        b" BC" => true,
        _ => return None,
    };

    let era_year = i64::from(decimal(era_year));
    if era_year == 0 {
        return None;
    }
    let year = if is_bc { 1 - era_year } else { era_year };
    let month = number2(*month_tens, *month_ones).filter(|month| (1..=12).contains(month))?;
    let day = number2(*day_tens, *day_ones)
        .filter(|&day| (1..=days_in_month(year, month)).contains(&day))?;
    let hour = number2(*hour_tens, *hour_ones).filter(|&hour| hour < 24)?;
    let minute = sexagesimal(*minute_tens, *minute_ones)?;
    let second = sexagesimal(*second_tens, *second_ones)?;

    let offset = i64::from(offset_hours * 3600 + offset_minutes * 60 + offset_seconds);
    let offset = if *sign == b'-' { -offset } else { offset };
    let seconds_of_day = i64::from(hour * 3600 + minute * 60 + second);
    let pg_days = unix_days(year, month, day) - PG_EPOCH_UNIX_DAYS;
    Some((
        pg_days * SECS_PER_DAY + seconds_of_day - offset,
        microsecond,
    ))
}

fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 31,
    }
}

fn unix_days(year: i64, month: u32, day: u32) -> i64 {
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year.rem_euclid(400);
    let shifted_month = (month + 9) % 12;
    let day_of_year = i64::from((153 * shifted_month + 2) / 5 + day - 1);
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
