use super::*;
use crate::conversion::temporal_util::tests::{
    USECS_PER_DAY as PG_USECS_PER_DAY, assert_converts_binary_up_to_the_limits,
    assert_converts_intervals, assert_converts_server_values, assert_encodes_out_of_range,
    assert_encodes_unless_out_of_range, assert_precision_loss, assert_rejects_infinity,
    assert_rejects_other_types_and_lengths, encoded, server_timestamps,
};
use crate::conversion::{ConnContext, FromWireValue, PgArray, PgRange, ToWireValue};
use crate::protocol::types::oid;
use core::ops::{Bound, RangeInclusive};
use time::macros::{date, datetime, time};

const LARGE_DATES: bool = time::Date::MAX.year() > 9999;

const DATE_PG_DAYS: RangeInclusive<i64> = if LARGE_DATES {
    -365_972_619..=364_512_014
} else {
    -4_382_544..=2_921_939
};

const TIMESTAMP_PG_USECS: RangeInclusive<i64> = if LARGE_DATES {
    i64::MIN + 1..=i64::MAX - 1
} else {
    *DATE_PG_DAYS.start() * PG_USECS_PER_DAY..=(*DATE_PG_DAYS.end() + 1) * PG_USECS_PER_DAY - 1
};

#[test]
fn date_conversions() {
    assert_converts_server_values::<time::Date>(oid::DATE, DATE_PG_DAYS);
    assert_converts_binary_up_to_the_limits::<time::Date>(oid::DATE, DATE_PG_DAYS);
    assert_rejects_other_types_and_lengths(oid::DATE, &[date!(2024 - 01 - 15)]);
}

#[test]
fn time_conversions() {
    let pg_usecs = 0..=PG_USECS_PER_DAY - 1;
    assert_converts_server_values::<time::Time>(oid::TIME, pg_usecs.clone());
    assert_converts_binary_up_to_the_limits::<time::Time>(oid::TIME, pg_usecs);
    let sub_microsecond = [
        time!(00:00:00.000000001),
        time!(10:30:45.0000002),
        time!(10:30:45.0000005),
        time!(10:30:45.123456789),
        time!(23:59:59.999999999),
    ];
    assert_precision_loss(oid::TIME, &sub_microsecond);
    assert_rejects_other_types_and_lengths(oid::TIME, &[time!(10:30:45), sub_microsecond[0]]);
}

const SUB_MICROSECOND_DATETIMES: [time::PrimitiveDateTime; 6] = [
    datetime!(2024-01-15 10:30:45.000000001),
    datetime!(2024-01-15 10:30:45.0000002),
    datetime!(2024-01-15 10:30:45.0000005),
    datetime!(1999-12-31 23:59:59.999999999),
    datetime!(1969-07-20 20:17:40.000000999),
    datetime!(9999-12-31 23:59:59.999999999),
];

#[test]
fn primitive_datetime_conversions() {
    assert_converts_server_values::<time::PrimitiveDateTime>(oid::TIMESTAMP, TIMESTAMP_PG_USECS);
    assert_converts_binary_up_to_the_limits::<time::PrimitiveDateTime>(
        oid::TIMESTAMP,
        TIMESTAMP_PG_USECS,
    );
    assert_precision_loss(oid::TIMESTAMP, &SUB_MICROSECOND_DATETIMES);
    assert_rejects_other_types_and_lengths(
        oid::TIMESTAMP,
        &[
            datetime!(2024-01-15 10:30:45),
            SUB_MICROSECOND_DATETIMES[0],
            time::PrimitiveDateTime::MIN,
        ],
    );
}

#[test]
fn offset_datetime_conversions() {
    assert_converts_server_values::<time::OffsetDateTime>(oid::TIMESTAMPTZ, TIMESTAMP_PG_USECS);
    assert_converts_binary_up_to_the_limits::<time::OffsetDateTime>(
        oid::TIMESTAMPTZ,
        TIMESTAMP_PG_USECS,
    );
    let context = ConnContext::default();
    for (text, pg_usecs) in
        server_timestamps().filter(|(_, pg_usecs)| TIMESTAMP_PG_USECS.contains(pg_usecs))
    {
        let decoded =
            time::OffsetDateTime::from_binary(oid::TIMESTAMPTZ, &pg_usecs.to_be_bytes(), &context)
                .unwrap();
        let datetime =
            time::PrimitiveDateTime::from_text(oid::TIMESTAMP, text.as_bytes(), &context).unwrap();
        assert_eq!(
            (decoded.date(), decoded.time(), decoded.offset()),
            (datetime.date(), datetime.time(), time::UtcOffset::UTC)
        );
    }
    let sub_microsecond =
        SUB_MICROSECOND_DATETIMES.map(|datetime| datetime.assume_offset(time::macros::offset!(+9)));
    assert_precision_loss(oid::TIMESTAMPTZ, &sub_microsecond);
    assert_rejects_other_types_and_lengths(
        oid::TIMESTAMPTZ,
        &[
            datetime!(2024-01-15 10:30:45 +09:00),
            sub_microsecond[0],
            time::PrimitiveDateTime::MIN.assume_utc(),
        ],
    );
}

#[test]
fn infinity_is_rejected() {
    assert_rejects_infinity::<time::Date>(oid::DATE);
    assert_rejects_infinity::<time::PrimitiveDateTime>(oid::TIMESTAMP);
    assert_rejects_infinity::<time::OffsetDateTime>(oid::TIMESTAMPTZ);
}

fn first_and_last_datetime() -> [(time::PrimitiveDateTime, i128); 2] {
    let usecs_per_day = i128::from(PG_USECS_PER_DAY);
    let (first_pg_day, last_pg_day) = DATE_PG_DAYS.into_inner();
    [
        (
            time::PrimitiveDateTime::MIN,
            i128::from(first_pg_day) * usecs_per_day,
        ),
        (
            time::Date::MAX.with_time(time!(23:59:59.999999)),
            i128::from(last_pg_day + 1) * usecs_per_day - 1,
        ),
    ]
}

#[test]
fn datetimes_past_i64_microseconds_are_out_of_range() {
    for (datetime, pg_usecs) in first_and_last_datetime() {
        assert_encodes_unless_out_of_range(&datetime, oid::TIMESTAMP, pg_usecs);
        assert_encodes_unless_out_of_range(&datetime.assume_utc(), oid::TIMESTAMPTZ, pg_usecs);
    }
    let (min, max) = (i128::from(i64::MIN), i128::from(i64::MAX));
    for pg_usecs in [min - 1, min, min + 1, max - 1, max, max + 1] {
        let datetime = datetime!(2000-01-01 00:00:00).checked_add(time::SignedDuration::new(
            pg_usecs.div_euclid(1_000_000) as i64,
            pg_usecs.rem_euclid(1_000_000) as i32 * 1000,
        ));
        assert_eq!(datetime.is_some(), LARGE_DATES);
        if let Some(datetime) = datetime {
            assert_encodes_unless_out_of_range(&datetime, oid::TIMESTAMP, pg_usecs);
            assert_encodes_unless_out_of_range(&datetime.assume_utc(), oid::TIMESTAMPTZ, pg_usecs);
        }
    }
}

#[test]
fn offset_datetime_encodes_as_utc() {
    let [(first, first_pg_usecs), (last, last_pg_usecs)] = first_and_last_datetime();
    for (datetime, pg_usecs) in [
        (datetime!(2024-01-15 10:30:45.123456), 758_629_845_123_456),
        (datetime!(1999-12-31 23:59:59.999999), -1),
        (first, first_pg_usecs),
        (last, last_pg_usecs),
    ] {
        for (hours, minutes, seconds) in [(9, 0, 0), (-5, -30, 0), (25, 59, 59), (-25, -59, -59)] {
            let utc_offset = time::UtcOffset::from_hms(hours, minutes, seconds).unwrap();
            assert_encodes_unless_out_of_range(
                &datetime.assume_offset(utc_offset),
                oid::TIMESTAMPTZ,
                pg_usecs - i128::from(utc_offset.whole_seconds()) * 1_000_000,
            );
        }
    }
}

#[test]
fn signed_duration_conversions() {
    assert_converts_intervals(
        |signed_duration: time::SignedDuration| signed_duration,
        |interval| match interval {
            Interval {
                months: 0,
                days: 0,
                microseconds,
            } => Some(time::SignedDuration::microseconds(microseconds)),
            _ => None,
        },
    );
    let sub_microsecond = [1, -1, 200, -500, 1_001, -1_001].map(time::SignedDuration::nanoseconds);
    assert_precision_loss(oid::INTERVAL, &sub_microsecond);
    for microseconds in [i64::MIN, i64::MAX] {
        let limit = time::SignedDuration::microseconds(microseconds);
        assert_encodes_out_of_range(
            &(limit + time::SignedDuration::MICROSECOND * microseconds.signum() as i32),
            oid::INTERVAL,
        );
    }
    assert_rejects_other_types_and_lengths(
        oid::INTERVAL,
        &[time::SignedDuration::SECOND, sub_microsecond[0]],
    );
}

#[test]
fn time_binary_out_of_range() {
    let context = ConnContext::default();
    for (usecs, message) in [
        (
            86_400_000_000_i64,
            "24:00:00 cannot be decoded as this type",
        ),
        (-1, "time is negative"),
        (i64::MIN, "time is negative"),
        (-256 * 3_600_000_000, "time is negative"),
        (86_400_000_001, "time is past 24:00:00"),
        (256 * 3_600_000_000, "time is past 24:00:00"),
        (i64::MAX, "time is past 24:00:00"),
    ] {
        let error = time::Time::from_binary(oid::TIME, &usecs.to_be_bytes(), &context).unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::OutOfRange(reason) if reason == message),
            "{usecs}: {error}"
        );
    }
}

#[test]
fn time_zone_crossing_rejected_through_array() {
    let context = ConnContext::default();
    let sub_microsecond_datetimes = PgArray::new(
        &[2],
        &[1],
        vec![
            datetime!(2024-01-15 10:30:45),
            datetime!(2024-01-15 10:30:45.000000001),
        ],
    )
    .unwrap();
    let datetimes = PgArray::new(&[1], &[1], vec![datetime!(2024-01-15 10:30:45)]).unwrap();
    let offset_datetimes =
        PgArray::new(&[1], &[1], vec![datetime!(1970-01-01 00:00:00 UTC)]).unwrap();
    let mut buf = vec![0xAA];
    for (result, target_oid) in [
        (
            sub_microsecond_datetimes.encode(oid::TIMESTAMPTZ_ARRAY, &mut buf, &context),
            oid::TIMESTAMPTZ,
        ),
        (
            datetimes.encode(oid::TIMESTAMPTZ_ARRAY, &mut buf, &context),
            oid::TIMESTAMPTZ,
        ),
        (
            offset_datetimes.encode(oid::TIMESTAMP_ARRAY, &mut buf, &context),
            oid::TIMESTAMP,
        ),
    ] {
        let error = result.unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::TypeMismatch("type mismatch")
            ),
            "{error}"
        );
        assert_eq!(error.target_oid, target_oid);
    }
    assert_eq!(buf, [0xAA]);

    let encoded_datetimes = encoded(&datetimes, oid::TIMESTAMP_ARRAY);
    let encoded_offset_datetimes = encoded(&offset_datetimes, oid::TIMESTAMPTZ_ARRAY);
    assert_eq!(
        PgArray::<time::PrimitiveDateTime>::from_binary(
            oid::TIMESTAMP_ARRAY,
            &encoded_datetimes[4..],
            &context
        )
        .unwrap(),
        datetimes
    );
    for error in [
        PgArray::<time::PrimitiveDateTime>::from_binary(
            oid::TIMESTAMPTZ_ARRAY,
            &encoded_offset_datetimes[4..],
            &context,
        )
        .unwrap_err(),
        PgArray::<time::PrimitiveDateTime>::from_text(
            oid::TIMESTAMPTZ_ARRAY,
            b"{\"1970-01-01 00:00:00+00\"}",
            &context,
        )
        .unwrap_err(),
        PgArray::<time::OffsetDateTime>::from_binary(
            oid::TIMESTAMP_ARRAY,
            &encoded_datetimes[4..],
            &context,
        )
        .unwrap_err(),
        PgArray::<time::OffsetDateTime>::from_text(
            oid::TIMESTAMP_ARRAY,
            b"{\"2024-01-15 10:30:45\"}",
            &context,
        )
        .unwrap_err(),
    ] {
        assert!(
            matches!(
                error.reason,
                ConversionReason::TypeMismatch("type mismatch")
            ),
            "{error}"
        );
    }
}

#[test]
fn time_zone_crossing_rejected_through_range() {
    let context = ConnContext::default();
    let start = datetime!(2024-01-15 10:30:45);
    let end = datetime!(2024-01-16 10:30:45);
    let mut buf = vec![0xAA];
    for error in [
        (start..end).encode(oid::TSTZRANGE, &mut buf, &context),
        (start..).encode(oid::TSTZRANGE, &mut buf, &context),
        (..=end).encode(oid::TSTZRANGE, &mut buf, &context),
        (start..=end).encode(oid::TSTZRANGE, &mut buf, &context),
        PgRange::NonEmpty {
            lower: Bound::Unbounded,
            upper: Bound::Excluded(end),
        }
        .encode(oid::TSTZRANGE, &mut buf, &context),
        (start.assume_utc()..end.assume_utc()).encode(oid::TSRANGE, &mut buf, &context),
    ] {
        let error = error.unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::TypeMismatch("type mismatch")
            ),
            "{error}"
        );
    }
    assert_eq!(buf, [0xAA]);

    let datetime_range = encoded(&(start..end), oid::TSRANGE);
    let offset_datetime_range = encoded(&(start.assume_utc()..end.assume_utc()), oid::TSTZRANGE);
    for error in [
        PgRange::<time::PrimitiveDateTime>::from_binary(
            oid::TSTZRANGE,
            &offset_datetime_range[4..],
            &context,
        )
        .unwrap_err(),
        PgRange::<time::PrimitiveDateTime>::from_text(
            oid::TSTZRANGE,
            b"[\"2024-01-15 10:30:45+00\",\"2024-01-16 10:30:45+00\")",
            &context,
        )
        .unwrap_err(),
        PgRange::<time::OffsetDateTime>::from_binary(oid::TSRANGE, &datetime_range[4..], &context)
            .unwrap_err(),
        PgRange::<time::OffsetDateTime>::from_text(
            oid::TSRANGE,
            b"[\"2024-01-15 10:30:45\",\"2024-01-16 10:30:45\")",
            &context,
        )
        .unwrap_err(),
    ] {
        assert!(
            matches!(
                error.reason,
                ConversionReason::TypeMismatch("type mismatch")
            ),
            "{error}"
        );
    }
    assert_eq!(
        PgRange::<time::PrimitiveDateTime>::from_binary(
            oid::TSRANGE,
            &datetime_range[4..],
            &context
        )
        .unwrap(),
        PgRange::NonEmpty {
            lower: Bound::Included(start),
            upper: Bound::Excluded(end),
        }
    );
}
