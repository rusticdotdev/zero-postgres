//! Time crate type implementations (Date, Time, PrimitiveDateTime, OffsetDateTime).

#[cfg(test)]
#[path = "time_tests.rs"]
mod tests;

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::std_time::{INTERVAL_TEXT_UNSUPPORTED, Interval};
use super::time_of_day_util::{TimeOfDay, parse_time_of_day};
use super::timestamptz_text::parse_timestamptz_usecs;
use super::{ConnContext, FromWireValue, PG_EPOCH_JULIAN_DAY, ToWireValue};

impl FromWireValue<'_> for time::Date {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::DATE {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let s = simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))?;
        let format = time::macros::format_description!("[year]-[month]-[day]");
        time::Date::parse(s, &format)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid date"))
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Self::from_text(oid, bytes, context)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::DATE {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let arr: [u8; 4] = bytes.try_into().map_err(|_unhelpful_err| {
            ValueDecodeError::malformed::<Self>(oid, "invalid Date length")
        })?;
        let pg_days = i32::from_be_bytes(arr);
        let julian_day = pg_days
            .checked_add(PG_EPOCH_JULIAN_DAY)
            .ok_or_else(|| ValueDecodeError::out_of_range::<Self>(oid, "date out of range"))?;
        time::Date::from_julian_day(julian_day)
            .map_err(|_unhelpful_err| ValueDecodeError::out_of_range::<Self>(oid, "invalid date"))
    }
}

impl ToWireValue for time::Date {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::DATE)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::DATE => {
                let pg_days = self.to_julian_day() - PG_EPOCH_JULIAN_DAY;
                buf.extend_from_slice(&4_i32.to_be_bytes());
                buf.extend_from_slice(&pg_days.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

const USECS_PER_DAY: i64 = 86_400_000_000;

const TIME_TEXT_FORMAT: &str = "time text is not in the HH:MM:SS[.ffffff] format";

const TIME_IS_24: &str = "24:00:00 cannot be represented as time::Time";

const TIME_PAST_24: &str = "time is past 24:00:00";

impl FromWireValue<'_> for time::Time {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIME {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        match parse_time_of_day(bytes) {
            Some((
                TimeOfDay {
                    hour: 24,
                    minute: 0,
                    second: 0,
                    microsecond: 0,
                },
                [],
            )) => Err(ValueDecodeError::out_of_range::<Self>(oid, TIME_IS_24)),
            Some((time_of_day, [])) => time::Time::from_hms_micro(
                time_of_day.hour as u8,
                time_of_day.minute as u8,
                time_of_day.second as u8,
                time_of_day.microsecond,
            )
            .map_err(|_unhelpful_err| ValueDecodeError::out_of_range::<Self>(oid, TIME_PAST_24)),
            _ => Err(ValueDecodeError::malformed::<Self>(oid, TIME_TEXT_FORMAT)),
        }
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Self::from_text(oid, bytes, context)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIME {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let arr: [u8; 8] = bytes.try_into().map_err(|_unhelpful_err| {
            ValueDecodeError::malformed::<Self>(oid, "invalid Time length")
        })?;
        match i64::from_be_bytes(arr) {
            usecs @ 0..USECS_PER_DAY => {
                // Convert microseconds to hours, minutes, seconds, microseconds
                let hours = (usecs / 3_600_000_000) as u8;
                let remaining = usecs % 3_600_000_000;
                let minutes = (remaining / 60_000_000) as u8;
                let remaining = remaining % 60_000_000;
                let seconds = (remaining / 1_000_000) as u8;
                let micros = (remaining % 1_000_000) as u32;
                time::Time::from_hms_micro(hours, minutes, seconds, micros).map_err(
                    |_unhelpful_err| ValueDecodeError::out_of_range::<Self>(oid, TIME_PAST_24),
                )
            }
            USECS_PER_DAY => Err(ValueDecodeError::out_of_range::<Self>(oid, TIME_IS_24)),
            ..0 => Err(ValueDecodeError::out_of_range::<Self>(
                oid,
                "time is negative",
            )),
            _ => Err(ValueDecodeError::out_of_range::<Self>(oid, TIME_PAST_24)),
        }
    }
}

impl ToWireValue for time::Time {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::TIME)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::TIME => {
                if !self.nanosecond().is_multiple_of(1000) {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "Time has sub-microsecond precision",
                    ));
                }
                let (hour, minute, second, nano) = self.as_hms_nano();
                let usecs = (hour as i64) * 3_600_000_000
                    + (minute as i64) * 60_000_000
                    + (second as i64) * 1_000_000
                    + (nano as i64) / 1000;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl FromWireValue<'_> for time::PrimitiveDateTime {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIMESTAMP {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let s = simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))?;
        let format_with_micro = time::macros::format_description!(
            "[year]-[month]-[day] [hour]:[minute]:[second].[subsecond]"
        );
        let format_without_micro =
            time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");
        time::PrimitiveDateTime::parse(s, &format_with_micro)
            .or_else(|_| time::PrimitiveDateTime::parse(s, &format_without_micro))
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid timestamp"))
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Self::from_text(oid, bytes, context)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIMESTAMP {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let arr: [u8; 8] = bytes.try_into().map_err(|_unhelpful_err| {
            ValueDecodeError::malformed::<Self>(oid, "invalid Timestamp length")
        })?;
        let usecs = i64::from_be_bytes(arr);
        // PostgreSQL epoch is 2000-01-01 00:00:00
        const PG_EPOCH: time::PrimitiveDateTime = time::macros::datetime!(2000-01-01 00:00:00);
        PG_EPOCH
            .checked_add(time::Duration::microseconds(usecs))
            .ok_or_else(|| ValueDecodeError::out_of_range::<Self>(oid, "timestamp overflow"))
    }
}

impl ToWireValue for time::PrimitiveDateTime {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::TIMESTAMP)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::TIMESTAMP => {
                if !self.nanosecond().is_multiple_of(1000) {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "PrimitiveDateTime has sub-microsecond precision",
                    ));
                }
                // Calculate microseconds since PostgreSQL epoch (2000-01-01 00:00:00)
                const PG_EPOCH: time::PrimitiveDateTime =
                    time::macros::datetime!(2000-01-01 00:00:00);
                let duration = *self - PG_EPOCH;
                let usecs = duration.whole_microseconds() as i64;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl FromWireValue<'_> for time::OffsetDateTime {
    fn from_text(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIMESTAMPTZ {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let usecs = parse_timestamptz_usecs(bytes)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))?;
        Self::from_binary(oid, &usecs.to_be_bytes(), context)
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Self::from_text(oid, bytes, context)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIMESTAMPTZ {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let arr: [u8; 8] = bytes.try_into().map_err(|_unhelpful_err| {
            ValueDecodeError::malformed::<Self>(oid, "invalid Timestamp length")
        })?;
        let usecs = i64::from_be_bytes(arr);
        // PostgreSQL stores TIMESTAMPTZ as UTC microseconds since 2000-01-01 00:00:00 UTC
        const PG_EPOCH: time::OffsetDateTime = time::macros::datetime!(2000-01-01 00:00:00 UTC);
        PG_EPOCH
            .checked_add(time::Duration::microseconds(usecs))
            .ok_or_else(|| ValueDecodeError::out_of_range::<Self>(oid, "timestamp overflow"))
    }
}

impl ToWireValue for time::OffsetDateTime {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::TIMESTAMPTZ)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::TIMESTAMPTZ => {
                if !self.nanosecond().is_multiple_of(1000) {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "OffsetDateTime has sub-microsecond precision",
                    ));
                }
                // Convert to UTC and calculate microseconds since PostgreSQL epoch
                let utc = self.to_offset(time::UtcOffset::UTC);
                const PG_EPOCH: time::OffsetDateTime =
                    time::macros::datetime!(2000-01-01 00:00:00 UTC);
                let duration = utc - PG_EPOCH;
                let usecs = duration.whole_microseconds() as i64;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

fn signed_duration_from_interval(
    interval: Interval,
) -> Result<time::SignedDuration, ConversionReason> {
    interval
        .microseconds_only()
        .map(time::SignedDuration::microseconds)
}

impl FromWireValue<'_> for time::SignedDuration {
    fn from_text(
        oid: Oid,
        _bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::INTERVAL {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        Err(ValueDecodeError::new::<Self>(
            oid,
            ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED),
        ))
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Self::from_text(oid, bytes, context)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::INTERVAL {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        Interval::parse_binary(bytes)
            .and_then(signed_duration_from_interval)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
    }
}

impl ToWireValue for time::SignedDuration {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::INTERVAL)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::INTERVAL => {
                Interval::from_nanos(0, 0, self.whole_nanoseconds())
                    .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))?
                    .write_binary(buf);
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}
