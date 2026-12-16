#[cfg(test)]
#[path = "std_time_tests.rs"]
mod tests;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::timestamptz_text::parse_timestamptz_usecs;
use super::{ConnContext, FromWireValue, ToWireValue};

const NANOS_PER_USEC: i128 = 1_000;

const USECS_PER_SEC: i128 = 1_000_000;

const PG_EPOCH_UNIX_USECS: i128 = 946_684_800 * USECS_PER_SEC;

pub(super) const INTERVAL_TEXT_UNSUPPORTED: &str =
    "interval text format is not supported; use the extended query protocol";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Interval {
    pub months: i32,
    pub days: i32,
    pub microseconds: i64,
}

impl Interval {
    pub(super) fn from_nanos(
        months: i64,
        days: i64,
        nanos: i128,
    ) -> Result<Self, ConversionReason> {
        if nanos % NANOS_PER_USEC != 0 {
            return Err(ConversionReason::PrecisionLoss(
                "interval has sub-microsecond precision",
            ));
        }
        let out_of_range = || ConversionReason::OutOfRange("interval out of range");
        Ok(Self {
            months: i32::try_from(months).map_err(|_unhelpful_err| out_of_range())?,
            days: i32::try_from(days).map_err(|_unhelpful_err| out_of_range())?,
            microseconds: i64::try_from(nanos / NANOS_PER_USEC)
                .map_err(|_unhelpful_err| out_of_range())?,
        })
    }

    pub(super) fn microseconds_only(&self) -> Result<i64, ConversionReason> {
        match (self.months, self.days) {
            (0, 0) => Ok(self.microseconds),
            _ => Err(ConversionReason::OutOfRange(
                "interval with months and days cannot be decoded as this type; decode as Interval instead",
            )),
        }
    }

    pub(super) fn parse_binary(bytes: &[u8]) -> Result<Self, ConversionReason> {
        let invalid_length = || ConversionReason::Malformed("invalid Interval length");
        let (microseconds, days_and_months) =
            bytes.split_first_chunk::<8>().ok_or_else(invalid_length)?;
        let (days, months) = days_and_months
            .split_first_chunk::<4>()
            .ok_or_else(invalid_length)?;
        let months: [u8; 4] = months
            .try_into()
            .map_err(|_unhelpful_err| invalid_length())?;
        Ok(Self {
            months: i32::from_be_bytes(months),
            days: i32::from_be_bytes(*days),
            microseconds: i64::from_be_bytes(*microseconds),
        })
    }

    pub(super) fn write_binary(&self, buf: &mut Vec<u8>) {
        buf.extend_from_slice(&16_i32.to_be_bytes());
        buf.extend_from_slice(&self.microseconds.to_be_bytes());
        buf.extend_from_slice(&self.days.to_be_bytes());
        buf.extend_from_slice(&self.months.to_be_bytes());
    }
}

impl FromWireValue<'_> for Interval {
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
        Self::parse_binary(bytes).map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
    }
}

impl ToWireValue for Interval {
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
                self.write_binary(buf);
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

fn system_time_from_unix_usecs(unix_usecs: i128) -> Result<SystemTime, ConversionReason> {
    let magnitude = unix_usecs.unsigned_abs();
    let secs = u64::try_from(magnitude / 1_000_000).ok();
    let nanos = (magnitude % 1_000_000 * 1_000) as u32;
    secs.map(|secs| Duration::new(secs, nanos))
        .and_then(|distance| {
            if unix_usecs < 0 {
                UNIX_EPOCH.checked_sub(distance)
            } else {
                UNIX_EPOCH.checked_add(distance)
            }
        })
        .ok_or(ConversionReason::OutOfRange("timestamp overflow"))
}

impl FromWireValue<'_> for SystemTime {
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
        system_time_from_unix_usecs(i128::from(usecs) + PG_EPOCH_UNIX_USECS)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
    }
}

impl ToWireValue for SystemTime {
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
                let unix_nanos = match self.duration_since(UNIX_EPOCH) {
                    Ok(distance) => distance.as_nanos() as i128,
                    Err(e) => -(e.duration().as_nanos() as i128),
                };
                if unix_nanos % NANOS_PER_USEC != 0 {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "SystemTime has sub-microsecond precision",
                    ));
                }
                let usecs = i64::try_from(unix_nanos / NANOS_PER_USEC - PG_EPOCH_UNIX_USECS)
                    .ok()
                    .filter(|usecs| !matches!(*usecs, i64::MAX | i64::MIN))
                    .ok_or_else(|| {
                        ValueEncodeError::out_of_range::<Self>(target_oid, "timestamp out of range")
                    })?;
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&usecs.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl FromWireValue<'_> for Duration {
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
            .and_then(duration_from_interval)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
    }
}

fn duration_from_interval(interval: Interval) -> Result<Duration, ConversionReason> {
    u64::try_from(interval.microseconds_only()?)
        .map(Duration::from_micros)
        .map_err(|_unhelpful_err| {
            ConversionReason::OutOfRange(
                "negative interval cannot be decoded as Duration; decode as Interval instead",
            )
        })
}

impl ToWireValue for Duration {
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
                Interval::from_nanos(0, 0, self.as_nanos() as i128)
                    .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))?
                    .write_binary(buf);
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}
