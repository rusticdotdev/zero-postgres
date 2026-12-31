//! Jiff crate type implementations (civil::Date, civil::Time, civil::DateTime, Timestamp).

#[cfg(test)]
#[path = "jiff_tests.rs"]
mod tests;

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp, ZonedDateTime};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::std_time::{INTERVAL_TEXT_UNSUPPORTED, Interval};
use super::temporal_util::{CalendarDate, parse_date, parse_timestamp, parse_timestamptz_usecs};
use super::time_of_day_util::{TIME_PAST_24, TimeOfDay, parse_time};
use super::{ConnContext, FromWireValue, ToWireValue};

const PG_EPOCH: Date = jiff::civil::date(2000, 1, 1);

const PG_EPOCH_DT: DateTime = PG_EPOCH.at(0, 0, 0, 0);

const PG_EPOCH_TS: Timestamp = Timestamp::constant(946_684_800, 0);

fn date_from_calendar_date(date: CalendarDate) -> Result<Date, ConversionReason> {
    let out_of_range = || ConversionReason::OutOfRange("date out of range");
    let year = i16::try_from(date.year).map_err(|_unhelpful_err| out_of_range())?;
    Date::new(year, date.month.cast_signed(), date.day.cast_signed())
        .map_err(|_unhelpful_err| out_of_range())
}

fn time_from_time_of_day(time_of_day: TimeOfDay) -> Result<Time, ConversionReason> {
    Time::new(
        time_of_day.hour.cast_signed(),
        time_of_day.minute.cast_signed(),
        time_of_day.second.cast_signed(),
        time_of_day.microsecond.cast_signed() * 1000,
    )
    .map_err(|_unhelpful_err| ConversionReason::OutOfRange(TIME_PAST_24))
}

impl FromWireValue<'_> for Date {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::DATE {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        parse_date(bytes)
            .and_then(date_from_calendar_date)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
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
        if matches!(pg_days, i32::MAX | i32::MIN) {
            return Err(ValueDecodeError::out_of_range::<Self>(oid, "infinite date"));
        }
        Span::new()
            .try_days(pg_days)
            .and_then(|days| PG_EPOCH.checked_add(days))
            .map_err(|_unhelpful_err| {
                ValueDecodeError::out_of_range::<Self>(oid, "date out of range")
            })
    }
}

impl ToWireValue for Date {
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
                let pg_days = (self.duration_since(PG_EPOCH).as_hours() / 24) as i32;
                buf.extend_from_slice(&4_i32.to_be_bytes());
                buf.extend_from_slice(&pg_days.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl FromWireValue<'_> for Time {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIME {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        parse_time(bytes)
            .and_then(time_from_time_of_day)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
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
        let usecs = i64::from_be_bytes(arr);
        Time::midnight()
            .checked_add(SignedDuration::from_micros(usecs))
            .map_err(|_unhelpful_err| ValueDecodeError::out_of_range::<Self>(oid, "invalid time"))
    }
}

impl ToWireValue for Time {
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
                if self.subsec_nanosecond() % 1000 != 0 {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "Time has sub-microsecond precision",
                    ));
                }
                let usecs = self.duration_since(Time::midnight()).as_micros() as i64;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl FromWireValue<'_> for DateTime {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIMESTAMP {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        parse_timestamp(bytes)
            .and_then(|(date, time_of_day)| {
                Ok(date_from_calendar_date(date)?.to_datetime(time_from_time_of_day(time_of_day)?))
            })
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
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
        if matches!(usecs, i64::MAX | i64::MIN) {
            return Err(ValueDecodeError::out_of_range::<Self>(
                oid,
                "infinite timestamp",
            ));
        }
        PG_EPOCH_DT
            .checked_add(SignedDuration::from_micros(usecs))
            .map_err(|_unhelpful_err| {
                ValueDecodeError::out_of_range::<Self>(oid, "timestamp overflow")
            })
    }
}

impl ToWireValue for DateTime {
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
                if self.subsec_nanosecond() % 1000 != 0 {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "DateTime has sub-microsecond precision",
                    ));
                }
                let usecs = self.duration_since(PG_EPOCH_DT).as_micros() as i64;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl FromWireValue<'_> for Timestamp {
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
        if matches!(usecs, i64::MAX | i64::MIN) {
            return Err(ValueDecodeError::out_of_range::<Self>(
                oid,
                "infinite timestamptz",
            ));
        }
        PG_EPOCH_TS
            .checked_add(SignedDuration::from_micros(usecs))
            .map_err(|_unhelpful_err| {
                ValueDecodeError::out_of_range::<Self>(oid, "timestamp overflow")
            })
    }
}

impl ToWireValue for Timestamp {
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
                if self.subsec_nanosecond() % 1000 != 0 {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "Timestamp has sub-microsecond precision",
                    ));
                }
                let usecs = self.duration_since(PG_EPOCH_TS).as_micros() as i64;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl FromWireValue<'_> for ZonedDateTime {
    fn from_text(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIMESTAMPTZ {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        Timestamp::from_text(oid, bytes, context)
            .map(|timestamp| timestamp.to_zoned_datetime(TimeZone::UTC))
            .map_err(|error| ValueDecodeError::new::<Self>(oid, error.reason))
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
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::TIMESTAMPTZ {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        Timestamp::from_binary(oid, bytes, context)
            .map(|timestamp| timestamp.to_zoned_datetime(TimeZone::UTC))
            .map_err(|error| ValueDecodeError::new::<Self>(oid, error.reason))
    }
}

impl ToWireValue for ZonedDateTime {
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
                let timestamp = self.timestamp();
                if timestamp.subsec_nanosecond() % 1000 != 0 {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "ZonedDateTime has sub-microsecond precision",
                    ));
                }
                let usecs = timestamp.duration_since(PG_EPOCH_TS).as_micros() as i64;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

fn span_from_interval(interval: Interval) -> Result<Span, ConversionReason> {
    let signs = [
        i64::from(interval.months).signum(),
        i64::from(interval.days).signum(),
        interval.microseconds.signum(),
    ];
    if signs.contains(&1) && signs.contains(&-1) {
        return Err(ConversionReason::OutOfRange(
            "interval with mixed signs cannot be decoded as Span; decode as Interval instead",
        ));
    }
    Span::new()
        .try_months(interval.months)
        .and_then(|span| span.try_days(interval.days))
        .and_then(|span| span.try_microseconds(interval.microseconds))
        .map_err(|_unhelpful_err| {
            ConversionReason::OutOfRange(
                "interval out of range for Span; decode as Interval instead",
            )
        })
}

impl FromWireValue<'_> for Span {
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
            .and_then(span_from_interval)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
    }
}

impl ToWireValue for Span {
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
                let months = i64::from(self.get_years()) * 12 + i64::from(self.get_months());
                let days = i64::from(self.get_weeks()) * 7 + i64::from(self.get_days());
                let nanos = i128::from(self.get_hours()) * 3_600_000_000_000
                    + i128::from(self.get_minutes()) * 60_000_000_000
                    + i128::from(self.get_seconds()) * 1_000_000_000
                    + i128::from(self.get_milliseconds()) * 1_000_000
                    + i128::from(self.get_microseconds()) * 1_000
                    + i128::from(self.get_nanoseconds());
                Interval::from_nanos(months, days, nanos)
                    .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))?
                    .write_binary(buf);
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

fn signed_duration_from_interval(interval: Interval) -> Result<SignedDuration, ConversionReason> {
    interval
        .microseconds_only()
        .map(SignedDuration::from_micros)
}

impl FromWireValue<'_> for SignedDuration {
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

impl ToWireValue for SignedDuration {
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
                Interval::from_nanos(0, 0, self.as_nanos())
                    .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))?
                    .write_binary(buf);
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}
