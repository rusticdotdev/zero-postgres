//! Time crate type implementations (Date, Time, PrimitiveDateTime, OffsetDateTime).

#[cfg(test)]
#[path = "time_tests.rs"]
mod tests;

use crate::error::ConversionReason;

use super::PG_EPOCH_JULIAN_DAY;
use super::std_time::{Interval, interval_from_text};
use super::temporal_util::{
    CalendarDate, finite_timestamp_usecs, impl_temporal_wire_value, parse_date, parse_timestamp,
    parse_timestamptz_usecs, pg_days_from_binary, timestamp_usecs_from_binary,
    timestamp_usecs_to_binary,
};
use super::time_of_day_util::{
    TIME_PAST_24, TimeOfDay, USECS_PER_DAY, parse_time, time_of_day_from_binary,
    time_of_day_from_usecs, time_of_day_to_binary,
};

const PG_EPOCH: time::PrimitiveDateTime = time::macros::datetime!(2000-01-01 00:00:00);

fn date_from_calendar_date(date: CalendarDate) -> Result<time::Date, ConversionReason> {
    time::Month::try_from(date.month)
        .and_then(|month| time::Date::from_calendar_date(date.year, month, date.day))
        .map_err(|_unhelpful_err| ConversionReason::OutOfRange("date out of range"))
}

fn time_from_time_of_day(time_of_day: TimeOfDay) -> Result<time::Time, ConversionReason> {
    time::Time::from_hms_micro(
        time_of_day.hour,
        time_of_day.minute,
        time_of_day.second,
        time_of_day.microsecond,
    )
    .map_err(|_unhelpful_err| ConversionReason::OutOfRange(TIME_PAST_24))
}

fn date_from_pg_days(pg_days: i32) -> Result<time::Date, ConversionReason> {
    pg_days
        .checked_add(PG_EPOCH_JULIAN_DAY)
        .and_then(|julian_day| time::Date::from_julian_day(julian_day).ok())
        .ok_or(ConversionReason::OutOfRange("date out of range"))
}

fn primitive_datetime_from_pg_usecs(
    pg_usecs: i64,
) -> Result<time::PrimitiveDateTime, ConversionReason> {
    let pg_days = pg_usecs.div_euclid(USECS_PER_DAY) as i32;
    let usecs_of_day = pg_usecs.rem_euclid(USECS_PER_DAY);
    Ok(time::PrimitiveDateTime::new(
        date_from_pg_days(pg_days)?,
        time_from_time_of_day(time_of_day_from_usecs(usecs_of_day))?,
    ))
}

impl_temporal_wire_value!(
    time::Date,
    DATE,
    |bytes| parse_date(bytes).and_then(date_from_calendar_date),
    |bytes| pg_days_from_binary(bytes).and_then(date_from_pg_days),
    |date| Ok((date.to_julian_day() - PG_EPOCH_JULIAN_DAY).to_be_bytes())
);

impl_temporal_wire_value!(
    time::Time,
    TIME,
    |bytes| parse_time(bytes).and_then(time_from_time_of_day),
    |bytes| time_of_day_from_binary(bytes).and_then(time_from_time_of_day),
    |time| {
        let (hour, minute, second, nanosecond) = time.as_hms_nano();
        time_of_day_to_binary(hour, minute, second, nanosecond)
    }
);

impl_temporal_wire_value!(
    time::PrimitiveDateTime,
    TIMESTAMP,
    |bytes| {
        let (date, time_of_day) = parse_timestamp(bytes)?;
        Ok(Self::new(
            date_from_calendar_date(date)?,
            time_from_time_of_day(time_of_day)?,
        ))
    },
    |bytes| timestamp_usecs_from_binary(bytes).and_then(primitive_datetime_from_pg_usecs),
    |datetime| {
        let since_pg_epoch = *datetime - PG_EPOCH;
        timestamp_usecs_to_binary(
            datetime.nanosecond(),
            finite_timestamp_usecs(since_pg_epoch.whole_microseconds())?,
        )
    }
);

impl_temporal_wire_value!(
    time::OffsetDateTime,
    TIMESTAMPTZ,
    |bytes| {
        parse_timestamptz_usecs(bytes)
            .and_then(primitive_datetime_from_pg_usecs)
            .map(time::PrimitiveDateTime::assume_utc)
    },
    |bytes| {
        timestamp_usecs_from_binary(bytes)
            .and_then(primitive_datetime_from_pg_usecs)
            .map(time::PrimitiveDateTime::assume_utc)
    },
    |datetime| {
        let since_pg_epoch = *datetime - PG_EPOCH.assume_utc();
        timestamp_usecs_to_binary(
            datetime.nanosecond(),
            finite_timestamp_usecs(since_pg_epoch.whole_microseconds())?,
        )
    }
);

impl_temporal_wire_value!(
    time::SignedDuration,
    INTERVAL,
    interval_from_text,
    |bytes| {
        Interval::parse_binary(bytes)?
            .microseconds_only()
            .map(time::SignedDuration::microseconds)
    },
    |duration| Interval::from_nanos(0, 0, duration.whole_nanoseconds()).map(Interval::to_binary)
);
