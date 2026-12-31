#[cfg(test)]
#[path = "std_time_tests.rs"]
mod tests;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::ConversionReason;

use super::temporal_util::{
    PG_EPOCH_UNIX_USECS, finite_timestamp_usecs, impl_temporal_wire_value, parse_timestamptz_usecs,
    timestamp_usecs_from_binary, timestamp_usecs_to_binary,
};

const NANOS_PER_USEC: i128 = 1_000;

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

    pub(super) fn to_binary(self) -> [u8; 16] {
        let mut binary = [0; 16];
        binary[..8].copy_from_slice(&self.microseconds.to_be_bytes());
        binary[8..12].copy_from_slice(&self.days.to_be_bytes());
        binary[12..].copy_from_slice(&self.months.to_be_bytes());
        binary
    }
}

pub(super) fn interval_from_text<T>(_bytes: &[u8]) -> Result<T, ConversionReason> {
    Err(ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED))
}

impl_temporal_wire_value!(
    Interval,
    INTERVAL,
    interval_from_text,
    Interval::parse_binary,
    |interval| Ok(interval.to_binary())
);

fn system_time_from_pg_usecs(pg_usecs: i64) -> Result<SystemTime, ConversionReason> {
    let unix_usecs = i128::from(pg_usecs) + i128::from(PG_EPOCH_UNIX_USECS);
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

impl_temporal_wire_value!(
    SystemTime,
    TIMESTAMPTZ,
    |bytes| parse_timestamptz_usecs(bytes).and_then(system_time_from_pg_usecs),
    |bytes| timestamp_usecs_from_binary(bytes).and_then(system_time_from_pg_usecs),
    |system_time| {
        let (unix_usecs, subsec_nanos) = match system_time.duration_since(UNIX_EPOCH) {
            Ok(distance) => (distance.as_micros() as i128, distance.subsec_nanos()),
            Err(error) => {
                let distance = error.duration();
                (-(distance.as_micros() as i128), distance.subsec_nanos())
            }
        };
        timestamp_usecs_to_binary(
            subsec_nanos,
            finite_timestamp_usecs(unix_usecs - i128::from(PG_EPOCH_UNIX_USECS))?,
        )
    }
);

impl_temporal_wire_value!(
    Duration,
    INTERVAL,
    interval_from_text,
    |bytes| {
        u64::try_from(Interval::parse_binary(bytes)?.microseconds_only()?)
            .map(Duration::from_micros)
            .map_err(|_unhelpful_err| {
                ConversionReason::OutOfRange(
                    "negative interval cannot be decoded as Duration; decode as Interval instead",
                )
            })
    },
    |duration| Interval::from_nanos(0, 0, duration.as_nanos() as i128).map(Interval::to_binary)
);
