//! Jiff crate type implementations (civil::Date, civil::Time, civil::DateTime, Timestamp).

#[cfg(test)]
#[path = "jiff_tests.rs"]
mod tests;

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp, ZonedDateTime};

use crate::error::ConversionReason;

use super::std_time::{Interval, interval_from_text};
use super::temporal_util::{
    CalendarDate, PG_EPOCH_UNIX_USECS, impl_temporal_wire_value, parse_date, parse_timestamp,
    parse_timestamptz_usecs, pg_days_from_binary, timestamp_usecs_from_binary,
    timestamp_usecs_to_binary,
};
use super::time_of_day_util::{
    TIME_PAST_24, TimeOfDay, parse_time, time_of_day_from_binary, time_of_day_to_binary,
};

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

fn timestamp_from_pg_usecs(pg_usecs: i64) -> Result<Timestamp, ConversionReason> {
    pg_usecs
        .checked_add(PG_EPOCH_UNIX_USECS)
        .and_then(|unix_usecs| Timestamp::from_microsecond(unix_usecs).ok())
        .ok_or(ConversionReason::OutOfRange("timestamp overflow"))
}

fn timestamp_to_binary(timestamp: Timestamp) -> Result<[u8; 8], ConversionReason> {
    timestamp_usecs_to_binary(
        timestamp.subsec_nanosecond().unsigned_abs(),
        timestamp.duration_since(PG_EPOCH_TS).as_micros() as i64,
    )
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

impl_temporal_wire_value!(
    Date,
    DATE,
    |bytes| parse_date(bytes).and_then(date_from_calendar_date),
    |bytes| {
        let pg_days = pg_days_from_binary(bytes)?;
        Span::new()
            .try_days(pg_days)
            .and_then(|days| PG_EPOCH.checked_add(days))
            .map_err(|_unhelpful_err| ConversionReason::OutOfRange("date out of range"))
    },
    |date| {
        let pg_days = (date.duration_since(PG_EPOCH).as_hours() / 24) as i32;
        Ok(pg_days.to_be_bytes())
    }
);

impl_temporal_wire_value!(
    Time,
    TIME,
    |bytes| parse_time(bytes).and_then(time_from_time_of_day),
    |bytes| time_of_day_from_binary(bytes).and_then(time_from_time_of_day),
    |time| {
        time_of_day_to_binary(
            time.hour().cast_unsigned(),
            time.minute().cast_unsigned(),
            time.second().cast_unsigned(),
            time.subsec_nanosecond().cast_unsigned(),
        )
    }
);

impl_temporal_wire_value!(
    DateTime,
    TIMESTAMP,
    |bytes| {
        let (date, time_of_day) = parse_timestamp(bytes)?;
        Ok(date_from_calendar_date(date)?.to_datetime(time_from_time_of_day(time_of_day)?))
    },
    |bytes| {
        let pg_usecs = timestamp_usecs_from_binary(bytes)?;
        PG_EPOCH_DT
            .checked_add(SignedDuration::from_micros(pg_usecs))
            .map_err(|_unhelpful_err| ConversionReason::OutOfRange("timestamp overflow"))
    },
    |datetime| {
        timestamp_usecs_to_binary(
            datetime.subsec_nanosecond().unsigned_abs(),
            datetime.duration_since(PG_EPOCH_DT).as_micros() as i64,
        )
    }
);

impl_temporal_wire_value!(
    Timestamp,
    TIMESTAMPTZ,
    |bytes| parse_timestamptz_usecs(bytes).and_then(timestamp_from_pg_usecs),
    |bytes| timestamp_usecs_from_binary(bytes).and_then(timestamp_from_pg_usecs),
    |timestamp| timestamp_to_binary(*timestamp)
);

impl_temporal_wire_value!(
    ZonedDateTime,
    TIMESTAMPTZ,
    |bytes| {
        parse_timestamptz_usecs(bytes)
            .and_then(timestamp_from_pg_usecs)
            .map(|timestamp| timestamp.to_zoned_datetime(TimeZone::UTC))
    },
    |bytes| {
        timestamp_usecs_from_binary(bytes)
            .and_then(timestamp_from_pg_usecs)
            .map(|timestamp| timestamp.to_zoned_datetime(TimeZone::UTC))
    },
    |zoned| timestamp_to_binary(zoned.timestamp())
);

impl_temporal_wire_value!(
    Span,
    INTERVAL,
    interval_from_text,
    |bytes| Interval::parse_binary(bytes).and_then(span_from_interval),
    |span| {
        let months = i64::from(span.get_years()) * 12 + i64::from(span.get_months());
        let days = i64::from(span.get_weeks()) * 7 + i64::from(span.get_days());
        let nanos = i128::from(span.get_hours()) * 3_600_000_000_000
            + i128::from(span.get_minutes()) * 60_000_000_000
            + i128::from(span.get_seconds()) * 1_000_000_000
            + i128::from(span.get_milliseconds()) * 1_000_000
            + i128::from(span.get_microseconds()) * 1_000
            + i128::from(span.get_nanoseconds());
        Interval::from_nanos(months, days, nanos).map(Interval::to_binary)
    }
);

impl_temporal_wire_value!(
    SignedDuration,
    INTERVAL,
    interval_from_text,
    |bytes| {
        Interval::parse_binary(bytes)?
            .microseconds_only()
            .map(SignedDuration::from_micros)
    },
    |duration| Interval::from_nanos(0, 0, duration.as_nanos()).map(Interval::to_binary)
);
