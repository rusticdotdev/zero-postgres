#[cfg(test)]
#[path = "temporal_util_tests.rs"]
pub(super) mod tests;

use crate::error::ConversionReason;

use super::time_of_day_util::{
    SUB_MICROSECOND, TimeOfDay, leading_decimal, number2, parse_time_of_day, sexagesimal,
};

macro_rules! impl_temporal_wire_value {
    ($rust:ty, $oid:ident, $from_text:expr, $from_binary:expr, $to_binary:expr) => {
        impl $crate::conversion::FromWireValue<'_> for $rust {
            fn from_text(
                oid: $crate::protocol::types::Oid,
                bytes: &[u8],
                _context: &$crate::conversion::ConnContext,
            ) -> Result<Self, $crate::error::ValueDecodeError> {
                if oid != $crate::protocol::types::oid::$oid {
                    return Err($crate::error::ValueDecodeError::type_mismatch::<Self>(oid));
                }
                let from_text: fn(&[u8]) -> Result<Self, $crate::error::ConversionReason> =
                    $from_text;
                from_text(bytes)
                    .map_err(|reason| $crate::error::ValueDecodeError::new::<Self>(oid, reason))
            }

            fn from_unescaped_text(
                oid: $crate::protocol::types::Oid,
                bytes: &[u8],
                context: &$crate::conversion::ConnContext,
            ) -> Result<Self, $crate::error::ValueDecodeError> {
                Self::from_text(oid, bytes, context)
            }

            fn from_binary(
                oid: $crate::protocol::types::Oid,
                bytes: &[u8],
                _context: &$crate::conversion::ConnContext,
            ) -> Result<Self, $crate::error::ValueDecodeError> {
                if oid != $crate::protocol::types::oid::$oid {
                    return Err($crate::error::ValueDecodeError::type_mismatch::<Self>(oid));
                }
                let from_binary: fn(&[u8]) -> Result<Self, $crate::error::ConversionReason> =
                    $from_binary;
                from_binary(bytes)
                    .map_err(|reason| $crate::error::ValueDecodeError::new::<Self>(oid, reason))
            }
        }

        impl $crate::conversion::ToWireValue for $rust {
            fn natural_oid(
                _context: &$crate::conversion::ConnContext,
            ) -> Option<$crate::protocol::types::Oid> {
                Some($crate::protocol::types::oid::$oid)
            }

            fn encode(
                &self,
                target_oid: $crate::protocol::types::Oid,
                buf: &mut Vec<u8>,
                _context: &$crate::conversion::ConnContext,
            ) -> Result<(), $crate::error::ValueEncodeError> {
                if target_oid != $crate::protocol::types::oid::$oid {
                    return Err($crate::error::ValueEncodeError::type_mismatch::<Self>(
                        target_oid,
                    ));
                }
                let to_binary: fn(&Self) -> Result<[u8; _], $crate::error::ConversionReason> =
                    $to_binary;
                let binary = to_binary(self).map_err(|reason| {
                    $crate::error::ValueEncodeError::new::<Self>(target_oid, reason)
                })?;
                buf.extend_from_slice(&(binary.len() as i32).to_be_bytes());
                buf.extend_from_slice(&binary);
                Ok(())
            }
        }
    };
}
pub(super) use impl_temporal_wire_value;

// Text sent by PostgreSQL when `DateStyle` is `ISO`:
//
//   DATE         <date>( BC)?
//   TIME         <time>
//   TIMESTAMP    <date> <time>( BC)?
//   TIMESTAMPTZ  <date> <time><offset>( BC)?
//
//   date    (\d{4}|[1-9]\d{4,6})-\d{2}-\d{2}
//   time    \d{2}:\d{2}:\d{2}(\.\d{0,5}[1-9])?
//   offset  [+-](\d{2}|[1-9]\d{2})(:(\d{2}:)?(?!00)\d{2})?, never `-00`
//
// All of them except TIME can also be `infinity` or `-infinity`.

const USECS_PER_SEC: i64 = 1_000_000;

const SECS_PER_DAY: i64 = 86_400;

const PG_EPOCH_UNIX_DAYS: i64 = 10_957;

pub(super) const PG_EPOCH_UNIX_USECS: i64 = PG_EPOCH_UNIX_DAYS * SECS_PER_DAY * USECS_PER_SEC;

#[cfg(any(test, feature = "with-jiff", feature = "with-time"))]
const INFINITE_DATE: &str = "infinite date";

const INFINITE_TIMESTAMP: &str = "infinite timestamp";

pub(super) struct CalendarDate {
    pub(super) year: i32,
    pub(super) month: u8,
    pub(super) day: u8,
}

#[cfg(any(test, feature = "with-jiff", feature = "with-time"))]
pub(super) fn parse_date(bytes: &[u8]) -> Result<CalendarDate, ConversionReason> {
    match split_date(bytes) {
        Some((date, [])) => Ok(date),
        _ => Err(infinite_or_malformed(bytes, INFINITE_DATE, "invalid date")),
    }
}

#[cfg(any(test, feature = "with-jiff", feature = "with-time"))]
pub(super) fn parse_timestamp(bytes: &[u8]) -> Result<(CalendarDate, TimeOfDay), ConversionReason> {
    match split_date_and_time(bytes) {
        Some((date, time_of_day, [])) => Ok((date, time_of_day)),
        _ => Err(infinite_or_malformed(
            bytes,
            INFINITE_TIMESTAMP,
            "invalid timestamp",
        )),
    }
}

pub(super) fn parse_timestamptz_usecs(bytes: &[u8]) -> Result<i64, ConversionReason> {
    let (date, time_of_day, utc_offset) = split_date_and_time(bytes)
        .and_then(|(date, time_of_day, rest)| Some((date, time_of_day, parse_utc_offset(rest)?)))
        .ok_or_else(|| infinite_or_malformed(bytes, INFINITE_TIMESTAMP, "invalid timestamptz"))?;
    let seconds_of_day = i64::from(time_of_day.hour) * 3600
        + i64::from(time_of_day.minute) * 60
        + i64::from(time_of_day.second);
    let pg_days = unix_days(&date) - PG_EPOCH_UNIX_DAYS;
    (pg_days * SECS_PER_DAY + seconds_of_day - utc_offset)
        .checked_mul(USECS_PER_SEC)
        .and_then(|usecs| usecs.checked_add(i64::from(time_of_day.microsecond)))
        .ok_or(ConversionReason::OutOfRange("timestamp overflow"))
}

#[cfg(any(feature = "with-jiff", feature = "with-time"))]
pub(super) fn pg_days_from_binary(bytes: &[u8]) -> Result<i32, ConversionReason> {
    match bytes.try_into().map(i32::from_be_bytes) {
        Ok(i32::MIN | i32::MAX) => Err(ConversionReason::OutOfRange(INFINITE_DATE)),
        Ok(pg_days) => Ok(pg_days),
        Err(_) => Err(ConversionReason::Malformed("invalid Date length")),
    }
}

pub(super) fn timestamp_usecs_from_binary(bytes: &[u8]) -> Result<i64, ConversionReason> {
    match bytes.try_into().map(i64::from_be_bytes) {
        Ok(i64::MIN | i64::MAX) => Err(ConversionReason::OutOfRange(INFINITE_TIMESTAMP)),
        Ok(pg_usecs) => Ok(pg_usecs),
        Err(_) => Err(ConversionReason::Malformed("invalid Timestamp length")),
    }
}

pub(super) fn finite_timestamp_usecs(pg_usecs: i128) -> Result<i64, ConversionReason> {
    match i64::try_from(pg_usecs) {
        Ok(i64::MIN | i64::MAX) | Err(_) => {
            Err(ConversionReason::OutOfRange("timestamp out of range"))
        }
        Ok(pg_usecs) => Ok(pg_usecs),
    }
}

pub(super) fn timestamp_usecs_to_binary(
    subsec_nanos: u32,
    pg_usecs: i64,
) -> Result<[u8; 8], ConversionReason> {
    if !subsec_nanos.is_multiple_of(1_000) {
        return Err(ConversionReason::PrecisionLoss(SUB_MICROSECOND));
    }
    Ok(pg_usecs.to_be_bytes())
}

fn infinite_or_malformed(
    bytes: &[u8],
    infinite: &'static str,
    malformed: &'static str,
) -> ConversionReason {
    match bytes {
        b"infinity" | b"-infinity" => ConversionReason::OutOfRange(infinite),
        _ => ConversionReason::Malformed(malformed),
    }
}

fn split_date(bytes: &[u8]) -> Option<(CalendarDate, &[u8])> {
    let (bytes, is_bc) = match bytes {
        [bytes @ .., b' ', b'B', b'C'] => (bytes, true),
        _ => (bytes, false),
    };
    let (era_year, year_len, rest) = leading_decimal(bytes, 7)?;
    let [
        b'-',
        month_tens,
        month_ones,
        b'-',
        day_tens,
        day_ones,
        rest @ ..,
    ] = rest
    else {
        return None;
    };
    let year = match (era_year.cast_signed(), is_bc) {
        (0, _) => return None,
        _ if year_len < 4 || (year_len > 4 && bytes.starts_with(b"0")) => return None,
        (era_year, true) => 1 - era_year,
        (era_year, false) => era_year,
    };
    let month = number2(*month_tens, *month_ones).filter(|month| (1..=12).contains(month))?;
    let day = number2(*day_tens, *day_ones)
        .filter(|&day| (1..=days_in_month(year, month)).contains(&day))?;
    Some((CalendarDate { year, month, day }, rest))
}

fn split_date_and_time(bytes: &[u8]) -> Option<(CalendarDate, TimeOfDay, &[u8])> {
    let (date, rest) = split_date(bytes)?;
    let (time_of_day, rest) = parse_time_of_day(rest.strip_prefix(b" ")?)?;
    (time_of_day.hour < 24).then_some((date, time_of_day, rest))
}

fn parse_utc_offset(bytes: &[u8]) -> Option<i64> {
    let (sign, rest) = bytes.split_first()?;
    let (hours, rest) = match leading_decimal(rest, 3)? {
        (hours, 2, rest) | (hours @ 100.., 3, rest) => (hours, rest),
        _ => return None,
    };
    let (minutes, seconds) = match rest {
        [] => (0, 0),
        [b':', minute_tens, minute_ones] => (
            sexagesimal(*minute_tens, *minute_ones).filter(|&minutes| minutes != 0)?,
            0,
        ),
        [
            b':',
            minute_tens,
            minute_ones,
            b':',
            second_tens,
            second_ones,
        ] => (
            sexagesimal(*minute_tens, *minute_ones)?,
            sexagesimal(*second_tens, *second_ones).filter(|&seconds| seconds != 0)?,
        ),
        _ => return None,
    };
    let offset = i64::from(hours) * 3600 + i64::from(minutes) * 60 + i64::from(seconds);
    match (sign, offset) {
        (b'+', offset) => Some(offset),
        (b'-', offset @ 1..) => Some(-offset),
        _ => None,
    }
}

fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 31,
    }
}

fn unix_days(date: &CalendarDate) -> i64 {
    let month = i64::from(date.month);
    let shifted_year = i64::from(date.year) - i64::from(month <= 2);
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year.rem_euclid(400);
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(date.day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
