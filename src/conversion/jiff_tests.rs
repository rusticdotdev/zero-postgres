use super::*;
use crate::conversion::temporal_util::tests::{
    JIFF_SPAN_LIMITS, USECS_PER_DAY, assert_converts_binary_up_to_the_limits,
    assert_converts_intervals, assert_converts_server_values, assert_encodes_out_of_range,
    assert_precision_loss, assert_rejects_infinity, assert_rejects_other_types_and_lengths,
    encoded, server_timestamps,
};
use crate::conversion::{ConnContext, FromWireValue, PgArray, PgRange, ToWireValue};
use crate::protocol::types::oid;
use core::ops::{Bound, RangeInclusive};
use jiff::civil::{date, time};

const DATE_PG_DAYS: RangeInclusive<i64> = -4_382_544..=2_921_939;

const DATETIME_PG_USECS: RangeInclusive<i64> =
    -4_382_544 * USECS_PER_DAY..=2_921_940 * USECS_PER_DAY - 1;

const TIMESTAMP_PG_USECS: RangeInclusive<i64> =
    -4_382_543 * USECS_PER_DAY + 7_199_000_000..=2_921_938 * USECS_PER_DAY + 79_200_999_999;

#[test]
fn date_conversions() {
    assert_converts_server_values::<Date>(oid::DATE, DATE_PG_DAYS);
    assert_converts_binary_up_to_the_limits::<Date>(oid::DATE, DATE_PG_DAYS);
    assert_rejects_other_types_and_lengths(oid::DATE, &[date(2024, 1, 15)]);
}

#[test]
fn time_conversions() {
    let pg_usecs = 0..=USECS_PER_DAY - 1;
    assert_converts_server_values::<Time>(oid::TIME, pg_usecs.clone());
    assert_converts_binary_up_to_the_limits::<Time>(oid::TIME, pg_usecs);
    let sub_microsecond = [
        time(0, 0, 0, 1),
        time(10, 30, 45, 200),
        time(10, 30, 45, 500),
        Time::MAX,
    ];
    assert_precision_loss(oid::TIME, &sub_microsecond);
    assert_rejects_other_types_and_lengths(oid::TIME, &[time(10, 30, 45, 0), sub_microsecond[0]]);
}

#[test]
fn datetime_conversions() {
    assert_converts_server_values::<DateTime>(oid::TIMESTAMP, DATETIME_PG_USECS);
    assert_converts_binary_up_to_the_limits::<DateTime>(oid::TIMESTAMP, DATETIME_PG_USECS);
    let sub_microsecond = [
        date(2024, 1, 15).at(10, 30, 45, 1),
        date(2024, 1, 15).at(10, 30, 45, 200),
        date(2024, 1, 15).at(10, 30, 45, 500),
        date(1969, 7, 20).at(20, 17, 40, 999),
        DateTime::MAX,
    ];
    assert_precision_loss(oid::TIMESTAMP, &sub_microsecond);
    assert_rejects_other_types_and_lengths(
        oid::TIMESTAMP,
        &[
            date(2024, 1, 15).at(10, 30, 45, 0),
            sub_microsecond[0],
            DateTime::MIN,
        ],
    );
}

#[test]
fn timestamp_and_zoned_conversions() {
    assert_converts_server_values::<Timestamp>(oid::TIMESTAMPTZ, TIMESTAMP_PG_USECS);
    assert_converts_server_values::<ZonedDateTime>(oid::TIMESTAMPTZ, TIMESTAMP_PG_USECS);
    assert_converts_binary_up_to_the_limits::<Timestamp>(oid::TIMESTAMPTZ, TIMESTAMP_PG_USECS);
    assert_converts_binary_up_to_the_limits::<ZonedDateTime>(oid::TIMESTAMPTZ, TIMESTAMP_PG_USECS);
    let context = ConnContext::default();
    for (text, pg_usecs) in
        server_timestamps().filter(|(_, pg_usecs)| TIMESTAMP_PG_USECS.contains(pg_usecs))
    {
        let binary = pg_usecs.to_be_bytes();
        let zoned = ZonedDateTime::from_binary(oid::TIMESTAMPTZ, &binary, &context).unwrap();
        let datetime = DateTime::from_text(oid::TIMESTAMP, text.as_bytes(), &context).unwrap();
        assert_eq!(zoned.datetime(), datetime);
        assert_eq!(zoned.time_zone(), &TimeZone::UTC);
        assert_eq!(
            zoned.timestamp(),
            Timestamp::from_binary(oid::TIMESTAMPTZ, &binary, &context).unwrap()
        );
    }
    let sub_microsecond = [
        Timestamp::new(1_700_000_000, 1).unwrap(),
        Timestamp::new(1_700_000_000, 200).unwrap(),
        Timestamp::new(-1_700_000_000, -500).unwrap(),
        Timestamp::new(-1_700_000_000, -999).unwrap(),
        Timestamp::MAX,
    ];
    let sub_microsecond_zoned =
        sub_microsecond.map(|timestamp| timestamp.to_zoned_datetime(TimeZone::UTC));
    assert_precision_loss(oid::TIMESTAMPTZ, &sub_microsecond);
    assert_precision_loss(oid::TIMESTAMPTZ, &sub_microsecond_zoned);
    assert_rejects_other_types_and_lengths(
        oid::TIMESTAMPTZ,
        &[Timestamp::UNIX_EPOCH, sub_microsecond[0], Timestamp::MIN],
    );
    assert_rejects_other_types_and_lengths(
        oid::TIMESTAMPTZ,
        &[
            Timestamp::UNIX_EPOCH.to_zoned_datetime(TimeZone::UTC),
            sub_microsecond_zoned[0].clone(),
        ],
    );
}

#[test]
fn zoned_text_decodes_as_utc() {
    let zoned = ZonedDateTime::from_text(
        oid::TIMESTAMPTZ,
        b"2024-01-15 19:30:45.123456+09",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(
        zoned.datetime(),
        date(2024, 1, 15).at(10, 30, 45, 123_456_000)
    );
    assert_eq!(zoned.time_zone(), &TimeZone::UTC);
}

#[test]
fn zoned_encodes_as_utc() {
    for (hours, pg_usecs) in [
        (0, 758_629_845_123_456),
        (9, 758_597_445_123_456),
        (-5, 758_647_845_123_456_i64),
    ] {
        let zoned = date(2024, 1, 15)
            .at(10, 30, 45, 123_456_000)
            .to_zoned_datetime(TimeZone::fixed(jiff::tz::offset(hours)))
            .unwrap();
        assert_eq!(
            encoded(&zoned, oid::TIMESTAMPTZ)[4..],
            pg_usecs.to_be_bytes()
        );
    }
}

#[test]
fn infinity_is_rejected() {
    assert_rejects_infinity::<Date>(oid::DATE);
    assert_rejects_infinity::<DateTime>(oid::TIMESTAMP);
    assert_rejects_infinity::<Timestamp>(oid::TIMESTAMPTZ);
    assert_rejects_infinity::<ZonedDateTime>(oid::TIMESTAMPTZ);
}

#[test]
fn span_conversions() {
    assert_converts_intervals(
        |span: Span| span.fieldwise(),
        |interval| {
            let Interval {
                months,
                days,
                microseconds,
            } = interval;
            let is_non_negative = months >= 0 && days >= 0 && microseconds >= 0;
            let is_non_positive = months <= 0 && days <= 0 && microseconds <= 0;
            let is_within_limits = months.unsigned_abs() <= JIFF_SPAN_LIMITS.months.unsigned_abs()
                && days.unsigned_abs() <= JIFF_SPAN_LIMITS.days.unsigned_abs()
                && microseconds.unsigned_abs() <= JIFF_SPAN_LIMITS.microseconds.unsigned_abs();
            ((is_non_negative || is_non_positive) && is_within_limits).then(|| {
                Span::new()
                    .months(months)
                    .days(days)
                    .microseconds(microseconds)
            })
        },
    );
    let sub_microsecond = [
        Span::new().nanoseconds(1),
        Span::new().microseconds(-1).nanoseconds(-1_500),
    ];
    assert_precision_loss(oid::INTERVAL, &sub_microsecond);
    assert_rejects_other_types_and_lengths(
        oid::INTERVAL,
        &[Span::new().days(1), sub_microsecond[0]],
    );
}

#[test]
fn span_encodes_the_sum_of_its_units() {
    for sign in [1, -1] {
        for (span, months, days, microseconds) in [
            (
                Span::new()
                    .years(1)
                    .months(2)
                    .weeks(1)
                    .days(3)
                    .hours(4)
                    .minutes(5)
                    .seconds(6)
                    .milliseconds(789)
                    .microseconds(10)
                    .nanoseconds(2_000),
                14,
                10,
                14_706_789_012,
            ),
            (
                Span::new()
                    .years(19_998)
                    .months(239_976)
                    .weeks(1_043_497)
                    .days(7_304_484)
                    .hours(175_307_616)
                    .minutes(10_518_456_960_i64)
                    .seconds(631_107_417_600_i64)
                    .milliseconds(631_107_417_600_000_i64)
                    .microseconds(631_107_417_600_000_000_i64)
                    .nanoseconds(9_223_372_036_854_775_000_i64),
                479_952,
                14_608_963,
                3_164_760_460_036_854_775,
            ),
        ] {
            let interval = Interval {
                months: months * sign as i32,
                days: days * sign as i32,
                microseconds: microseconds * sign,
            };
            assert_eq!(
                encoded(&(span * sign), oid::INTERVAL),
                encoded(&interval, oid::INTERVAL)
            );
        }
    }
}

#[test]
fn signed_duration_conversions() {
    assert_converts_intervals(
        |signed_duration: SignedDuration| signed_duration,
        |interval| match interval {
            Interval {
                months: 0,
                days: 0,
                microseconds,
            } => Some(SignedDuration::from_micros(microseconds)),
            _ => None,
        },
    );
    let sub_microsecond = [1, -1, 200, -500, 1_001, -1_001].map(SignedDuration::from_nanos);
    assert_precision_loss(oid::INTERVAL, &sub_microsecond);
    for microseconds in [i64::MIN, i64::MAX] {
        assert_encodes_out_of_range(
            &(SignedDuration::from_micros(microseconds)
                + SignedDuration::from_micros(microseconds.signum())),
            oid::INTERVAL,
        );
    }
    assert_rejects_other_types_and_lengths(
        oid::INTERVAL,
        &[SignedDuration::from_secs(1), sub_microsecond[0]],
    );
}

#[test]
fn time_zone_crossing_rejected_through_array() {
    let context = ConnContext::default();
    let sub_microsecond_datetimes = PgArray::new(
        &[2],
        &[1],
        vec![
            date(2024, 1, 15).at(10, 30, 45, 0),
            date(2024, 1, 15).at(10, 30, 45, 1),
        ],
    )
    .unwrap();
    let datetimes = PgArray::new(&[1], &[1], vec![date(2024, 1, 15).at(10, 30, 45, 0)]).unwrap();
    let timestamps = PgArray::new(&[1], &[1], vec![Timestamp::UNIX_EPOCH]).unwrap();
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
            timestamps.encode(oid::TIMESTAMP_ARRAY, &mut buf, &context),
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
    let encoded_timestamps = encoded(&timestamps, oid::TIMESTAMPTZ_ARRAY);
    assert_eq!(
        PgArray::<DateTime>::from_binary(oid::TIMESTAMP_ARRAY, &encoded_datetimes[4..], &context)
            .unwrap(),
        datetimes
    );
    for error in [
        PgArray::<DateTime>::from_binary(
            oid::TIMESTAMPTZ_ARRAY,
            &encoded_timestamps[4..],
            &context,
        )
        .unwrap_err(),
        PgArray::<DateTime>::from_text(
            oid::TIMESTAMPTZ_ARRAY,
            b"{\"1970-01-01 00:00:00+00\"}",
            &context,
        )
        .unwrap_err(),
        PgArray::<Timestamp>::from_binary(oid::TIMESTAMP_ARRAY, &encoded_datetimes[4..], &context)
            .unwrap_err(),
        PgArray::<Timestamp>::from_text(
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
    let start = date(2024, 1, 15).at(10, 30, 45, 0);
    let end = date(2024, 1, 16).at(10, 30, 45, 0);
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
        (Timestamp::UNIX_EPOCH..Timestamp::MAX).encode(oid::TSRANGE, &mut buf, &context),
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
    let timestamp_range = encoded(
        &(Timestamp::UNIX_EPOCH..Timestamp::from_second(86_400).unwrap()),
        oid::TSTZRANGE,
    );
    for error in [
        PgRange::<DateTime>::from_binary(oid::TSTZRANGE, &timestamp_range[4..], &context)
            .unwrap_err(),
        PgRange::<DateTime>::from_text(
            oid::TSTZRANGE,
            b"[\"2024-01-15 10:30:45+00\",\"2024-01-16 10:30:45+00\")",
            &context,
        )
        .unwrap_err(),
        PgRange::<Timestamp>::from_binary(oid::TSRANGE, &datetime_range[4..], &context)
            .unwrap_err(),
        PgRange::<Timestamp>::from_text(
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
        PgRange::<DateTime>::from_binary(oid::TSRANGE, &datetime_range[4..], &context).unwrap(),
        PgRange::NonEmpty {
            lower: Bound::Included(start),
            upper: Bound::Excluded(end),
        }
    );
}
