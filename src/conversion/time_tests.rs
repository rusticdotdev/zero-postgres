use super::*;
use crate::conversion::datetime_text::tests::{
    SERVER_DATES, SERVER_PLAIN_TIMESTAMPS, SERVER_TIMESTAMPS,
};
use crate::conversion::{PgArray, PgRange};
use core::ops::Bound;

#[test]
fn date_text() {
    let date = time::Date::from_text(oid::DATE, b"2024-01-15", &ConnContext::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month() as u8, 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary() {
    // 2024-01-15 is 8780 days since 2000-01-01
    let days: i32 = 8780;
    let bytes = days.to_be_bytes();
    let date = time::Date::from_binary(oid::DATE, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month() as u8, 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary_infinity() {
    time::Date::from_binary(oid::DATE, &i32::MAX.to_be_bytes(), &ConnContext::default())
        .unwrap_err();
    time::Date::from_binary(oid::DATE, &i32::MIN.to_be_bytes(), &ConnContext::default())
        .unwrap_err();
}

#[test]
fn date_roundtrip() {
    let original = time::Date::from_calendar_date(2024, time::Month::January, 15).unwrap();
    let mut buf = Vec::new();
    original
        .encode(
            time::Date::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded = time::Date::from_binary(oid::DATE, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn time_text() {
    let time = time::Time::from_text(oid::TIME, b"10:30:45", &ConnContext::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
}

#[test]
fn time_text_with_micros() {
    let time =
        time::Time::from_text(oid::TIME, b"10:30:45.123456", &ConnContext::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
    assert_eq!(time.microsecond(), 123456);
}

#[test]
fn time_binary() {
    // 10:30:45 = (10*3600 + 30*60 + 45) * 1_000_000 microseconds
    let usecs: i64 = (10 * 3600 + 30 * 60 + 45) * 1_000_000;
    let bytes = usecs.to_be_bytes();
    let time = time::Time::from_binary(oid::TIME, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
}

#[test]
fn time_roundtrip() {
    let original = time::Time::from_hms_micro(10, 30, 45, 123456).unwrap();
    let mut buf = Vec::new();
    original
        .encode(
            time::Time::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded = time::Time::from_binary(oid::TIME, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamp_text() {
    let ts = time::PrimitiveDateTime::from_text(
        oid::TIMESTAMP,
        b"2024-01-15 10:30:45",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month() as u8, 1);
    assert_eq!(ts.day(), 15);
    assert_eq!(ts.hour(), 10);
    assert_eq!(ts.minute(), 30);
    assert_eq!(ts.second(), 45);
}

fn assert_decode_type_mismatch<T>(result: Result<T, ValueDecodeError>, oid: Oid, input: &[u8])
where
    T: core::fmt::Debug,
{
    let error = result.unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch("type mismatch")
        ),
        "{input:?}: {error}"
    );
    assert_eq!(error.oid, oid, "{input:?}");
    assert_eq!(error.rust_type, core::any::type_name::<T>(), "{input:?}");
}

#[test]
fn primitive_datetime_decode_rejects_timestamptz() {
    let context = ConnContext::default();
    for (text, binary) in SERVER_TIMESTAMPS {
        assert_decode_type_mismatch(
            time::PrimitiveDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &context),
            oid::TIMESTAMPTZ,
            text.as_bytes(),
        );
        assert_decode_type_mismatch(
            time::PrimitiveDateTime::from_binary(oid::TIMESTAMPTZ, &binary.to_be_bytes(), &context),
            oid::TIMESTAMPTZ,
            &binary.to_be_bytes(),
        );
    }
    for text in [
        &b"2024-01-15 10:30:45"[..],
        b"2024-01-15 10:30:45.123456+00",
        b"infinity",
        b"-infinity",
        b"",
        b"not a timestamp",
        b"2024-01-15 10:30:45\0+00",
        b"\xff\xfe",
    ] {
        assert_decode_type_mismatch(
            time::PrimitiveDateTime::from_text(oid::TIMESTAMPTZ, text, &context),
            oid::TIMESTAMPTZ,
            text,
        );
    }
    for binary in [
        &0_i64.to_be_bytes()[..],
        &i64::MAX.to_be_bytes(),
        &i64::MIN.to_be_bytes(),
        &[],
        &[0; 7],
        &[0; 9],
    ] {
        assert_decode_type_mismatch(
            time::PrimitiveDateTime::from_binary(oid::TIMESTAMPTZ, binary, &context),
            oid::TIMESTAMPTZ,
            binary,
        );
    }

    let expected = time::macros::datetime!(2024-01-15 10:30:45.123456);
    assert_eq!(
        time::PrimitiveDateTime::from_text(oid::TIMESTAMP, b"2024-01-15 10:30:45.123456", &context)
            .unwrap(),
        expected
    );
    assert_eq!(
        time::PrimitiveDateTime::from_binary(
            oid::TIMESTAMP,
            &758_629_845_123_456_i64.to_be_bytes(),
            &context
        )
        .unwrap(),
        expected
    );
}

#[test]
fn offset_datetime_decode_rejects_timestamp() {
    let context = ConnContext::default();
    for text in [&b"2024-01-15 10:30:45"[..], b"2024-01-15 10:30:45+00", b""] {
        assert_decode_type_mismatch(
            time::OffsetDateTime::from_text(oid::TIMESTAMP, text, &context),
            oid::TIMESTAMP,
            text,
        );
    }
    for binary in [&0_i64.to_be_bytes()[..], &i64::MAX.to_be_bytes(), &[0; 7]] {
        assert_decode_type_mismatch(
            time::OffsetDateTime::from_binary(oid::TIMESTAMP, binary, &context),
            oid::TIMESTAMP,
            binary,
        );
    }
}

#[test]
fn timestamp_binary() {
    // 2024-01-15 10:30:45 UTC
    // Days since 2000-01-01: 8780
    // Time: 10:30:45 = 37845 seconds = 37845000000 microseconds
    let day_usecs: i64 = 8780 * 24 * 3600 * 1_000_000;
    let time_usecs: i64 = (10 * 3600 + 30 * 60 + 45) * 1_000_000;
    let total_usecs = day_usecs + time_usecs;
    let bytes = total_usecs.to_be_bytes();
    let ts = time::PrimitiveDateTime::from_binary(oid::TIMESTAMP, &bytes, &ConnContext::default())
        .unwrap();
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month() as u8, 1);
    assert_eq!(ts.day(), 15);
    assert_eq!(ts.hour(), 10);
    assert_eq!(ts.minute(), 30);
    assert_eq!(ts.second(), 45);
}

#[test]
fn timestamp_roundtrip() {
    let date = time::Date::from_calendar_date(2024, time::Month::January, 15).unwrap();
    let time = time::Time::from_hms_micro(10, 30, 45, 123456).unwrap();
    let original = time::PrimitiveDateTime::new(date, time);
    let mut buf = Vec::new();
    original
        .encode(
            time::PrimitiveDateTime::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded =
        time::PrimitiveDateTime::from_binary(oid::TIMESTAMP, &buf[4..], &ConnContext::default())
            .unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamptz_binary() {
    // Same as timestamp but with timezone
    let day_usecs: i64 = 8780 * 24 * 3600 * 1_000_000;
    let time_usecs: i64 = (10 * 3600 + 30 * 60 + 45) * 1_000_000;
    let total_usecs = day_usecs + time_usecs;
    let bytes = total_usecs.to_be_bytes();
    let ts = time::OffsetDateTime::from_binary(oid::TIMESTAMPTZ, &bytes, &ConnContext::default())
        .unwrap();
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month() as u8, 1);
    assert_eq!(ts.day(), 15);
    assert_eq!(ts.hour(), 10);
    assert_eq!(ts.minute(), 30);
    assert_eq!(ts.second(), 45);
}

#[test]
fn timestamptz_roundtrip() {
    let original = time::OffsetDateTime::now_utc();
    // Truncate to microseconds (PostgreSQL precision)
    let original = original
        .replace_nanosecond((original.nanosecond() / 1000) * 1000)
        .unwrap();
    let mut buf = Vec::new();
    original
        .encode(
            time::OffsetDateTime::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded =
        time::OffsetDateTime::from_binary(oid::TIMESTAMPTZ, &buf[4..], &ConnContext::default())
            .unwrap();
    assert_eq!(original, decoded);
}

fn interval_bytes(months: i32, days: i32, microseconds: i64) -> Vec<u8> {
    let mut buf = Vec::new();
    Interval {
        months,
        days,
        microseconds,
    }
    .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
    .unwrap();
    buf.split_off(4)
}

#[test]
fn signed_duration_text_unsupported() {
    let error =
        time::SignedDuration::from_text(oid::INTERVAL, b"04:05:06", &ConnContext::default())
            .unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED)
        ),
        "{error}"
    );
    time::SignedDuration::from_text(oid::TIME, b"04:05:06", &ConnContext::default()).unwrap_err();
}

#[test]
fn signed_duration_binary() {
    assert_eq!(
        time::SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, -1),
            &ConnContext::default()
        )
        .unwrap(),
        time::SignedDuration::microseconds(-1)
    );
    assert_eq!(
        time::SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, i64::MAX),
            &ConnContext::default()
        )
        .unwrap(),
        time::SignedDuration::microseconds(i64::MAX)
    );
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(-1, 0, 0),
        &ConnContext::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 2, -1),
        &ConnContext::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &ConnContext::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MIN, i32::MIN, i64::MIN),
        &ConnContext::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(oid::INTERVAL, &[0; 8], &ConnContext::default()).unwrap_err();
    time::SignedDuration::from_binary(oid::TIME, &interval_bytes(0, 0, 1), &ConnContext::default())
        .unwrap_err();
    let error = time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 1, 0),
        &ConnContext::default(),
    )
    .unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::OutOfRange(
                "interval with months and days cannot be decoded as this type; decode as Interval instead"
            )
        ),
        "{error}"
    );
}

#[test]
fn signed_duration_roundtrip() {
    for original in [
        time::SignedDuration::ZERO,
        time::SignedDuration::new(100 * 86_400 + 5, 123_456_000),
        time::SignedDuration::new(-100 * 86_400 - 5, -123_456_000),
        time::SignedDuration::microseconds(i64::MAX),
        time::SignedDuration::microseconds(i64::MIN),
    ] {
        let mut buf = Vec::new();
        original
            .encode(
                time::SignedDuration::natural_oid(&ConnContext::default()).unwrap(),
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        assert_eq!(buf.len(), 20);
        assert_eq!(buf[12..], [0; 8]);
        assert_eq!(
            time::SignedDuration::from_binary(oid::INTERVAL, &buf[4..], &ConnContext::default())
                .unwrap(),
            original
        );
    }
}

#[test]
fn signed_duration_encode_errors() {
    let mut buf = Vec::new();
    time::SignedDuration::nanoseconds(1)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    time::SignedDuration::nanoseconds(-1_001)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    time::SignedDuration::MAX
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    time::SignedDuration::MIN
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    (time::SignedDuration::microseconds(i64::MAX) + time::SignedDuration::MICROSECOND)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    time::SignedDuration::SECOND
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap_err();
}

#[test]
fn encode_sub_microsecond_errors() {
    use time::macros::{datetime, time};

    let context = ConnContext::default();
    let mut buf = Vec::new();
    let assert_precision_loss = |result: Result<(), ValueEncodeError>| {
        let error = result.unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::PrecisionLoss(_)),
            "{error}"
        );
    };

    assert_precision_loss(time!(10:30:45.123456789).encode(oid::TIME, &mut buf, &context));
    time!(10:30:45.123456)
        .encode(oid::TIME, &mut buf, &context)
        .unwrap();

    assert_precision_loss(datetime!(2024-01-15 10:30:45.000000001).encode(
        oid::TIMESTAMP,
        &mut buf,
        &context,
    ));
    assert_precision_loss(datetime!(1969-07-20 20:17:40.999999999).encode(
        oid::TIMESTAMP,
        &mut buf,
        &context,
    ));
    datetime!(2024-01-15 10:30:45.000001)
        .encode(oid::TIMESTAMP, &mut buf, &context)
        .unwrap();

    assert_precision_loss(datetime!(2024-01-15 10:30:45.000000999 +09:00).encode(
        oid::TIMESTAMPTZ,
        &mut buf,
        &context,
    ));
    assert_precision_loss(datetime!(1950-01-15 10:30:45.000000999 UTC).encode(
        oid::TIMESTAMPTZ,
        &mut buf,
        &context,
    ));
    datetime!(1950-01-15 10:30:45.000001 UTC)
        .encode(oid::TIMESTAMPTZ, &mut buf, &context)
        .unwrap();
}

fn assert_encode_type_mismatch<Rejecting, T: ToWireValue>(value: &T, target_oid: Oid) {
    let context = ConnContext::default();
    let mut buf = vec![0xAA];
    let error = value.encode(target_oid, &mut buf, &context).unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch("type mismatch")
        ),
        "{error}"
    );
    assert_eq!(error.target_oid, target_oid);
    assert_eq!(error.rust_type, core::any::type_name::<Rejecting>());
    assert_eq!(buf, [0xAA]);
}

fn encoded<T: ToWireValue>(value: &T, target_oid: Oid) -> Vec<u8> {
    let mut buf = Vec::new();
    value
        .encode(target_oid, &mut buf, &ConnContext::default())
        .unwrap();
    buf
}

#[test]
fn primitive_datetime_encode_rejects_timestamptz() {
    use time::macros::datetime;

    for datetime in [
        datetime!(2024-01-15 10:30:45),
        datetime!(2024-01-15 10:30:45.123456),
        datetime!(1969-07-20 20:17:40),
        datetime!(2000-01-01 00:00:00),
        time::PrimitiveDateTime::MIN,
        time::PrimitiveDateTime::MAX,
        datetime!(2024-01-15 10:30:45.000000001),
        datetime!(2024-01-15 10:30:45.999999999),
    ] {
        assert_encode_type_mismatch::<time::PrimitiveDateTime, _>(&datetime, oid::TIMESTAMPTZ);
        assert_encode_type_mismatch::<time::PrimitiveDateTime, _>(
            &Some(datetime),
            oid::TIMESTAMPTZ,
        );
    }
    assert_eq!(
        encoded(&datetime!(2024-01-15 10:30:45.123456), oid::TIMESTAMP),
        [
            &8_i32.to_be_bytes()[..],
            &758_629_845_123_456_i64.to_be_bytes()
        ]
        .concat()
    );
}

#[test]
fn offset_datetime_encode_rejects_timestamp() {
    use time::macros::datetime;

    for datetime in [
        datetime!(2024-01-15 10:30:45.123456 UTC),
        datetime!(2024-01-15 19:30:45.123456 +09:00),
        datetime!(1970-01-01 00:00:00 UTC),
        datetime!(2000-01-01 00:00:00 UTC),
        datetime!(1950-01-15 10:30:45.000001 -05:30),
        time::PrimitiveDateTime::MIN.assume_utc(),
        time::PrimitiveDateTime::MAX.assume_utc(),
        datetime!(2024-01-15 10:30:45.000000999 +09:00),
        datetime!(1950-01-15 10:30:45.000000999 UTC),
    ] {
        assert_encode_type_mismatch::<time::OffsetDateTime, _>(&datetime, oid::TIMESTAMP);
        assert_encode_type_mismatch::<time::OffsetDateTime, _>(&Some(datetime), oid::TIMESTAMP);
    }
    assert_eq!(
        encoded(
            &datetime!(2024-01-15 19:30:45.123456 +09:00),
            oid::TIMESTAMPTZ
        ),
        [
            &8_i32.to_be_bytes()[..],
            &758_629_845_123_456_i64.to_be_bytes()
        ]
        .concat()
    );
}

#[test]
fn time_zone_crossing_rejected_through_array() {
    use time::macros::datetime;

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
    use time::macros::datetime;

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

#[test]
fn timestamptz_text_matches_binary() {
    let context = ConnContext::default();
    for (text, binary) in SERVER_TIMESTAMPS {
        assert_eq!(
            time::OffsetDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &context)
                .map_err(|error| error.reason.to_string()),
            time::OffsetDateTime::from_binary(oid::TIMESTAMPTZ, &binary.to_be_bytes(), &context)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
    }
}

#[test]
fn time_text_valid() {
    let context = ConnContext::default();
    for (text, expected) in [
        ("00:00:00", time::Time::MIDNIGHT),
        (
            "23:59:59.999999",
            time::Time::from_hms_micro(23, 59, 59, 999_999).unwrap(),
        ),
        ("12:34:56", time::Time::from_hms(12, 34, 56).unwrap()),
        (
            "12:34:56.5",
            time::Time::from_hms_micro(12, 34, 56, 500_000).unwrap(),
        ),
        (
            "12:34:56.05",
            time::Time::from_hms_micro(12, 34, 56, 50_000).unwrap(),
        ),
        (
            "12:34:56.000001",
            time::Time::from_hms_micro(12, 34, 56, 1).unwrap(),
        ),
        (
            "12:34:56.123456",
            time::Time::from_hms_micro(12, 34, 56, 123_456).unwrap(),
        ),
        (
            "12:34:56.999999",
            time::Time::from_hms_micro(12, 34, 56, 999_999).unwrap(),
        ),
        ("12:34:56.0", time::Time::from_hms(12, 34, 56).unwrap()),
        ("00:59:59", time::Time::from_hms(0, 59, 59).unwrap()),
    ] {
        assert_eq!(
            time::Time::from_text(oid::TIME, text.as_bytes(), &context).unwrap(),
            expected,
            "{text}"
        );
    }
}

#[test]
fn time_text_24_00_00() {
    let context = ConnContext::default();
    for text in ["24:00:00", "24:00:00.0", "24:00:00.000000"] {
        let error = time::Time::from_text(oid::TIME, text.as_bytes(), &context).unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::OutOfRange("24:00:00 cannot be decoded as this type")
            ),
            "{text}: {error}"
        );
    }
}

#[test]
fn time_text_past_24_00_00() {
    let context = ConnContext::default();
    for text in [
        "24:00:01",
        "24:01:00",
        "24:00:00.000001",
        "25:00:00",
        "99:59:59",
        "99:59:59.999999",
    ] {
        let error = time::Time::from_text(oid::TIME, text.as_bytes(), &context).unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::OutOfRange("time is past 24:00:00")
            ),
            "{text}: {error}"
        );
    }
}

#[test]
fn time_text_malformed() {
    let context = ConnContext::default();
    for bytes in [
        &b""[..],
        b"1:02:03",
        b"12:34",
        b"12:34:5",
        b"12:60:00",
        b"12:00:60",
        b"12:34:56.",
        b"23:59:59.9999999",
        b"12:34:56+00",
        b"12:34:56 ",
        b" 12:34:56",
        b"-1:00:00",
        b"ab:cd:ef",
        b"12-34-56",
        b"12:34:56,5",
        b"12:34:56.5x",
        b"12:34:56\0",
        b"12:3\x004:56",
        b"\xef\xbc\x91\xef\xbc\x92:34:56",
        b"12:34:56\xff",
        b"\xff\xfe:34:56",
        b"24:00:00 ",
        b"24:60:00",
    ] {
        let error = time::Time::from_text(oid::TIME, bytes, &context).unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::Malformed("time text is not in the HH:MM:SS[.ffffff] format")
            ),
            "{}: {error}",
            bytes.escape_ascii()
        );
    }
}

#[test]
fn time_text_wrong_oid() {
    let context = ConnContext::default();
    for oid in [oid::TIMETZ, oid::TEXT, oid::TIMESTAMP, oid::INTERVAL] {
        let error = time::Time::from_text(oid, b"12:34:56", &context).unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::TypeMismatch(_)),
            "{oid}: {error}"
        );
    }
}

#[test]
fn time_binary_valid() {
    let context = ConnContext::default();
    for (usecs, expected) in [
        (0_i64, time::Time::MIDNIGHT),
        (1, time::Time::from_hms_micro(0, 0, 0, 1).unwrap()),
        (
            86_399_999_999,
            time::Time::from_hms_micro(23, 59, 59, 999_999).unwrap(),
        ),
        (
            45_296_123_456,
            time::Time::from_hms_micro(12, 34, 56, 123_456).unwrap(),
        ),
    ] {
        assert_eq!(
            time::Time::from_binary(oid::TIME, &usecs.to_be_bytes(), &context).unwrap(),
            expected,
            "{usecs}"
        );
    }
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
fn time_binary_wrong_length() {
    let context = ConnContext::default();
    for bytes in [&[][..], &[0; 4], &[0; 7], &[0; 9], &[0; 12]] {
        let error = time::Time::from_binary(oid::TIME, bytes, &context).unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::Malformed("invalid Time length")
            ),
            "{}: {error}",
            bytes.len()
        );
    }
}

#[test]
fn time_text_matches_binary() {
    let context = ConnContext::default();
    for text in [
        "00:00:00",
        "00:00:00.000001",
        "01:02:03.04",
        "12:34:56.5",
        "12:34:56.123456",
        "23:59:59",
        "23:59:59.999999",
    ] {
        let from_text = time::Time::from_text(oid::TIME, text.as_bytes(), &context).unwrap();
        let usecs = i64::from(from_text.hour()) * 3_600_000_000
            + i64::from(from_text.minute()) * 60_000_000
            + i64::from(from_text.second()) * 1_000_000
            + i64::from(from_text.microsecond());
        assert_eq!(
            time::Time::from_binary(oid::TIME, &usecs.to_be_bytes(), &context).unwrap(),
            from_text,
            "{text}"
        );
    }
}

#[test]
fn date_text_matches_binary() {
    let context = ConnContext::default();
    for (text, pg_days) in SERVER_DATES {
        assert_eq!(
            time::Date::from_text(oid::DATE, text.as_bytes(), &context).unwrap(),
            time::Date::from_binary(oid::DATE, &pg_days.to_be_bytes(), &context).unwrap(),
            "{text}"
        );
    }
}

#[test]
fn timestamp_text_matches_binary() {
    let context = ConnContext::default();
    for (text, usecs) in SERVER_PLAIN_TIMESTAMPS {
        assert_eq!(
            time::PrimitiveDateTime::from_text(oid::TIMESTAMP, text.as_bytes(), &context).unwrap(),
            time::PrimitiveDateTime::from_binary(oid::TIMESTAMP, &usecs.to_be_bytes(), &context)
                .unwrap(),
            "{text}"
        );
    }
}

#[test]
fn date_and_timestamp_text_out_of_range() {
    let context = ConnContext::default();
    for text in ["infinity", "-infinity", "10000-01-01", "5874897-12-31"] {
        let error = time::Date::from_text(oid::DATE, text.as_bytes(), &context).unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::OutOfRange(_)),
            "{text}: {error}"
        );
    }
    for text in [
        "infinity",
        "-infinity",
        "10000-01-01 00:00:00",
        "294276-12-31 23:59:59.999999",
    ] {
        let error = time::PrimitiveDateTime::from_text(oid::TIMESTAMP, text.as_bytes(), &context)
            .unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::OutOfRange(_)),
            "{text}: {error}"
        );
    }
}

#[test]
fn bc_text_through_array_and_range() {
    let context = ConnContext::default();
    let date = time::Date::from_text(oid::DATE, b"0044-03-15 BC", &context).unwrap();
    let datetime =
        time::PrimitiveDateTime::from_text(oid::TIMESTAMP, b"0044-03-15 12:00:00 BC", &context)
            .unwrap();
    assert_eq!(
        PgArray::<time::Date>::from_text(oid::DATE_ARRAY, br#"{"0044-03-15 BC"}"#, &context)
            .unwrap()
            .into_elements(),
        [date]
    );
    assert_eq!(
        PgArray::<time::PrimitiveDateTime>::from_text(
            oid::TIMESTAMP_ARRAY,
            br#"{"0044-03-15 12:00:00 BC"}"#,
            &context
        )
        .unwrap()
        .into_elements(),
        [datetime]
    );
    assert_eq!(
        PgRange::<time::Date>::from_text(oid::DATERANGE, br#"["0044-03-15 BC",)"#, &context)
            .unwrap(),
        PgRange::NonEmpty {
            lower: Bound::Included(date),
            upper: Bound::Unbounded,
        }
    );
}
