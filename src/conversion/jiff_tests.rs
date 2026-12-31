use super::*;
use crate::conversion::datetime_text::tests::{
    SERVER_DATES, SERVER_PLAIN_TIMESTAMPS, SERVER_TIMESTAMPS,
};
use crate::conversion::{PgArray, PgRange};
use core::ops::Bound;
use jiff::civil::{date, time};

#[test]
fn date_text() {
    let date = Date::from_text(oid::DATE, b"2024-01-15", &ConnContext::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month(), 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary() {
    // 2024-01-15 is 8780 days since 2000-01-01
    let days: i32 = 8780;
    let bytes = days.to_be_bytes();
    let date = Date::from_binary(oid::DATE, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month(), 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary_before_epoch() {
    assert_eq!(
        Date::from_binary(oid::DATE, &(-1_i32).to_be_bytes(), &ConnContext::default()).unwrap(),
        date(1999, 12, 31)
    );
    assert_eq!(
        Date::from_binary(
            oid::DATE,
            &(-36_524_i32).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        date(1900, 1, 1)
    );
}

#[test]
fn date_binary_infinity() {
    Date::from_binary(oid::DATE, &i32::MAX.to_be_bytes(), &ConnContext::default()).unwrap_err();
    Date::from_binary(oid::DATE, &i32::MIN.to_be_bytes(), &ConnContext::default()).unwrap_err();
}

#[test]
fn date_roundtrip() {
    let original = date(2024, 1, 15);
    let mut buf = Vec::new();
    original
        .encode(
            Date::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded = Date::from_binary(oid::DATE, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn date_roundtrip_before_epoch() {
    let original = date(1900, 1, 1);
    let mut buf = Vec::new();
    original
        .encode(
            Date::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    assert_eq!(buf[4..], (-36_524_i32).to_be_bytes());
}

#[test]
fn time_text() {
    let time = Time::from_text(oid::TIME, b"10:30:45", &ConnContext::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
}

#[test]
fn time_text_with_micros() {
    let time = Time::from_text(oid::TIME, b"10:30:45.123456", &ConnContext::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
    assert_eq!(time.subsec_nanosecond(), 123456000);
}

#[test]
fn time_binary() {
    // 10:30:45 = (10*3600 + 30*60 + 45) * 1_000_000 microseconds
    let usecs: i64 = (10 * 3600 + 30 * 60 + 45) * 1_000_000;
    let bytes = usecs.to_be_bytes();
    let time = Time::from_binary(oid::TIME, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
}

#[test]
fn time_binary_out_of_range() {
    Time::from_binary(
        oid::TIME,
        &USECS_PER_DAY.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    Time::from_binary(oid::TIME, &(-1_i64).to_be_bytes(), &ConnContext::default()).unwrap_err();
}

#[test]
fn time_roundtrip() {
    let original = time(10, 30, 45, 123_456_000);
    let mut buf = Vec::new();
    original
        .encode(
            Time::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded = Time::from_binary(oid::TIME, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamp_text() {
    let ts = DateTime::from_text(
        oid::TIMESTAMP,
        b"2024-01-15 10:30:45",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month(), 1);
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
fn datetime_decode_rejects_timestamptz() {
    let context = ConnContext::default();
    for (text, binary) in SERVER_TIMESTAMPS {
        assert_decode_type_mismatch(
            DateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &context),
            oid::TIMESTAMPTZ,
            text.as_bytes(),
        );
        assert_decode_type_mismatch(
            DateTime::from_binary(oid::TIMESTAMPTZ, &binary.to_be_bytes(), &context),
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
            DateTime::from_text(oid::TIMESTAMPTZ, text, &context),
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
            DateTime::from_binary(oid::TIMESTAMPTZ, binary, &context),
            oid::TIMESTAMPTZ,
            binary,
        );
    }

    let text = b"2024-01-15 10:30:45.123456";
    assert_eq!(
        DateTime::from_text(oid::TIMESTAMP, text, &context).unwrap(),
        date(2024, 1, 15).at(10, 30, 45, 123_456_000)
    );
    assert_eq!(
        DateTime::from_binary(
            oid::TIMESTAMP,
            &758_629_845_123_456_i64.to_be_bytes(),
            &context
        )
        .unwrap(),
        date(2024, 1, 15).at(10, 30, 45, 123_456_000)
    );
}

#[test]
fn timestamp_decode_rejects_timestamp() {
    let context = ConnContext::default();
    for text in [&b"2024-01-15 10:30:45"[..], b"2024-01-15 10:30:45+00", b""] {
        assert_decode_type_mismatch(
            Timestamp::from_text(oid::TIMESTAMP, text, &context),
            oid::TIMESTAMP,
            text,
        );
        assert_decode_type_mismatch(
            ZonedDateTime::from_text(oid::TIMESTAMP, text, &context),
            oid::TIMESTAMP,
            text,
        );
    }
    for binary in [&0_i64.to_be_bytes()[..], &i64::MAX.to_be_bytes(), &[0; 7]] {
        assert_decode_type_mismatch(
            Timestamp::from_binary(oid::TIMESTAMP, binary, &context),
            oid::TIMESTAMP,
            binary,
        );
        assert_decode_type_mismatch(
            ZonedDateTime::from_binary(oid::TIMESTAMP, binary, &context),
            oid::TIMESTAMP,
            binary,
        );
    }
}

#[test]
fn timestamp_binary() {
    // 2024-01-15 10:30:45 UTC
    // Days since 2000-01-01: 8780
    let day_usecs: i64 = 8780 * USECS_PER_DAY;
    let time_usecs: i64 = (10 * 3600 + 30 * 60 + 45) * USECS_PER_SEC;
    let total_usecs = day_usecs + time_usecs;
    let bytes = total_usecs.to_be_bytes();
    let ts = DateTime::from_binary(oid::TIMESTAMP, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month(), 1);
    assert_eq!(ts.day(), 15);
    assert_eq!(ts.hour(), 10);
    assert_eq!(ts.minute(), 30);
    assert_eq!(ts.second(), 45);
}

#[test]
fn timestamp_binary_before_epoch() {
    assert_eq!(
        DateTime::from_binary(
            oid::TIMESTAMP,
            &(-1_i64).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        date(1999, 12, 31).at(23, 59, 59, 999_999_000)
    );
    assert_eq!(
        Timestamp::from_binary(
            oid::TIMESTAMPTZ,
            &(-1_i64).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        date(1999, 12, 31)
            .at(23, 59, 59, 999_999_000)
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap()
            .timestamp()
    );
}

#[test]
fn timestamp_binary_infinity() {
    DateTime::from_binary(
        oid::TIMESTAMP,
        &i64::MAX.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    DateTime::from_binary(
        oid::TIMESTAMP,
        &i64::MIN.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    Timestamp::from_binary(
        oid::TIMESTAMPTZ,
        &i64::MAX.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    Timestamp::from_binary(
        oid::TIMESTAMPTZ,
        &i64::MIN.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn timestamp_roundtrip() {
    let original = date(2024, 1, 15).at(10, 30, 45, 123_456_000);
    let mut buf = Vec::new();
    original
        .encode(
            DateTime::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded =
        DateTime::from_binary(oid::TIMESTAMP, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamp_roundtrip_before_epoch() {
    let original = date(1969, 7, 20).at(20, 17, 40, 123_456_000);
    let mut buf = Vec::new();
    original
        .encode(
            DateTime::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded =
        DateTime::from_binary(oid::TIMESTAMP, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamptz_text() {
    let expected = date(2024, 1, 15)
        .at(10, 30, 45, 0)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .timestamp();
    for text in [
        "2024-01-15 10:30:45+00",
        "2024-01-15 19:30:45+09",
        "2024-01-15 16:00:45+05:30",
        "2024-01-15 05:30:45-05",
    ] {
        assert_eq!(
            Timestamp::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &ConnContext::default())
                .unwrap(),
            expected,
            "{text}"
        );
    }
    assert_eq!(
        Timestamp::from_text(
            oid::TIMESTAMPTZ,
            b"2024-01-15 10:30:45.123456+00",
            &ConnContext::default()
        )
        .unwrap(),
        expected + SignedDuration::from_micros(123_456)
    );
    Timestamp::from_text(oid::TIMESTAMPTZ, b"infinity", &ConnContext::default()).unwrap_err();
}

#[test]
fn timestamptz_binary() {
    let day_usecs: i64 = 8780 * USECS_PER_DAY;
    let time_usecs: i64 = (10 * 3600 + 30 * 60 + 45) * USECS_PER_SEC;
    let total_usecs = day_usecs + time_usecs;
    let bytes = total_usecs.to_be_bytes();
    let ts = Timestamp::from_binary(oid::TIMESTAMPTZ, &bytes, &ConnContext::default())
        .unwrap()
        .to_zoned_datetime(TimeZone::UTC);
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month(), 1);
    assert_eq!(ts.day(), 15);
    assert_eq!(ts.hour(), 10);
    assert_eq!(ts.minute(), 30);
    assert_eq!(ts.second(), 45);
}

#[test]
fn timestamptz_roundtrip() {
    let original = Timestamp::from_microsecond(1_795_000_000_123_456).unwrap();
    let mut buf = Vec::new();
    original
        .encode(
            Timestamp::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    let decoded =
        Timestamp::from_binary(oid::TIMESTAMPTZ, &buf[4..], &ConnContext::default()).unwrap();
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
fn zoned_text() {
    let expected = date(2024, 1, 15)
        .at(10, 30, 45, 123_456_000)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap();
    let decoded = ZonedDateTime::from_text(
        oid::TIMESTAMPTZ,
        b"2024-01-15 19:30:45.123456+09",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(decoded, expected);
    assert_eq!(decoded.time_zone(), &TimeZone::UTC);
    assert_eq!(decoded.hour(), 10);
    ZonedDateTime::from_text(oid::TIMESTAMPTZ, b"infinity", &ConnContext::default()).unwrap_err();
    ZonedDateTime::from_text(
        oid::TIMESTAMP,
        b"2024-01-15 19:30:45+09",
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn zoned_binary() {
    let decoded = ZonedDateTime::from_binary(
        oid::TIMESTAMPTZ,
        &0x0002b1f8466f4180_u64.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(
        decoded,
        date(2024, 1, 15)
            .at(10, 30, 45, 123_456_000)
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap()
    );
    assert_eq!(decoded.time_zone(), &TimeZone::UTC);
    ZonedDateTime::from_binary(
        oid::TIMESTAMPTZ,
        &i64::MAX.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    ZonedDateTime::from_binary(
        oid::TIMESTAMPTZ,
        &i64::MIN.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    ZonedDateTime::from_binary(
        oid::TIMESTAMP,
        &0_i64.to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn zoned_roundtrip() {
    for original in [
        date(2024, 1, 15).at(10, 30, 45, 123_456_000),
        date(1969, 7, 20).at(20, 17, 40, 1_000),
    ] {
        let original = original.to_zoned_datetime(TimeZone::UTC).unwrap();
        let mut buf = Vec::new();
        original
            .encode(
                ZonedDateTime::natural_oid(&ConnContext::default()).unwrap(),
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        assert_eq!(buf[..4], 8_i32.to_be_bytes());
        assert_eq!(
            ZonedDateTime::from_binary(oid::TIMESTAMPTZ, &buf[4..], &ConnContext::default())
                .unwrap(),
            original
        );
    }
}

#[test]
fn zoned_encode_fixed_offset() {
    let zoned = date(2024, 1, 15)
        .at(19, 30, 45, 0)
        .to_zoned_datetime(TimeZone::fixed(jiff::tz::offset(9)))
        .unwrap();
    let mut buf = Vec::new();
    zoned
        .encode(oid::TIMESTAMPTZ, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf[4..], 0x0002b1f8466d5f40_u64.to_be_bytes());
}

#[test]
fn zoned_encode_errors() {
    let mut buf = Vec::new();
    date(2024, 1, 15)
        .at(10, 30, 45, 1)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .encode(oid::TIMESTAMPTZ, &mut buf, &ConnContext::default())
        .unwrap_err();
    date(2024, 1, 15)
        .at(10, 30, 45, 0)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .encode(oid::TIMESTAMP, &mut buf, &ConnContext::default())
        .unwrap_err();
}

#[test]
fn span_text_unsupported() {
    let error = Span::from_text(oid::INTERVAL, b"04:05:06", &ConnContext::default()).unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED)
        ),
        "{error}"
    );
    Span::from_text(oid::TIME, b"04:05:06", &ConnContext::default()).unwrap_err();
}

#[test]
fn span_binary() {
    assert_eq!(
        Span::from_binary(
            oid::INTERVAL,
            &0x000000036c97ca88000000030000000e_u128.to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap()
        .fieldwise(),
        Span::new()
            .months(14)
            .days(3)
            .microseconds(14_706_789_000_i64)
            .fieldwise()
    );
    Span::from_binary(oid::INTERVAL, &[0; 8], &ConnContext::default()).unwrap_err();
    Span::from_binary(oid::TIME, &interval_bytes(0, 0, 1), &ConnContext::default()).unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &ConnContext::default(),
    )
    .unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MIN, i32::MIN, i64::MIN),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn span_mixed_signs() {
    let error = Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(-1, 0, 1),
        &ConnContext::default(),
    )
    .unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::OutOfRange(
                "interval with mixed signs cannot be decoded as Span; decode as Interval instead"
            )
        ),
        "{error}"
    );
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, -1, -1),
        &ConnContext::default(),
    )
    .unwrap();
}

#[test]
fn span_out_of_range() {
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, 0, 0),
        &ConnContext::default(),
    )
    .unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, i32::MAX, 0),
        &ConnContext::default(),
    )
    .unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 0, i64::MAX),
        &ConnContext::default(),
    )
    .unwrap_err();
    let error = Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &ConnContext::default(),
    )
    .unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::OutOfRange(
                "interval out of range for Span; decode as Interval instead"
            )
        ),
        "{error}"
    );
}

#[test]
fn span_encode() {
    let mut buf = Vec::new();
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
        .nanoseconds(2_000)
        .encode(
            Span::natural_oid(&ConnContext::default()).unwrap(),
            &mut buf,
            &ConnContext::default(),
        )
        .unwrap();
    assert_eq!(buf[..4], 16_i32.to_be_bytes());
    assert_eq!(buf[4..], interval_bytes(14, 10, 14_706_789_012));

    buf.clear();
    Span::new()
        .months(-1)
        .days(-2)
        .seconds(-3)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf[4..], interval_bytes(-1, -2, -3_000_000));
}

#[test]
fn span_roundtrip() {
    let original = Span::new()
        .months(14)
        .days(3)
        .microseconds(14_706_789_000_i64);
    let mut buf = Vec::new();
    original
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(
        Span::from_binary(oid::INTERVAL, &buf[4..], &ConnContext::default())
            .unwrap()
            .fieldwise(),
        original.fieldwise()
    );
}

#[test]
fn span_encode_errors() {
    let mut buf = Vec::new();
    Span::new()
        .nanoseconds(1)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    Span::new()
        .microseconds(1)
        .nanoseconds(1_500)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    Span::new()
        .days(1)
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap_err();
}

#[test]
fn signed_duration_text_unsupported() {
    let error =
        SignedDuration::from_text(oid::INTERVAL, b"04:05:06", &ConnContext::default()).unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED)
        ),
        "{error}"
    );
    SignedDuration::from_text(oid::TIME, b"04:05:06", &ConnContext::default()).unwrap_err();
}

#[test]
fn signed_duration_binary() {
    assert_eq!(
        SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, -1),
            &ConnContext::default()
        )
        .unwrap(),
        SignedDuration::from_micros(-1)
    );
    assert_eq!(
        SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, i64::MAX),
            &ConnContext::default()
        )
        .unwrap(),
        SignedDuration::from_micros(i64::MAX)
    );
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(-1, 0, 0),
        &ConnContext::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 2, -1),
        &ConnContext::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &ConnContext::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MIN, i32::MIN, i64::MIN),
        &ConnContext::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(oid::INTERVAL, &[0; 8], &ConnContext::default()).unwrap_err();
    SignedDuration::from_binary(oid::TIME, &interval_bytes(0, 0, 1), &ConnContext::default())
        .unwrap_err();
    let error = SignedDuration::from_binary(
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
        SignedDuration::ZERO,
        SignedDuration::new(100 * 86_400 + 5, 123_456_000),
        SignedDuration::new(-100 * 86_400 - 5, -123_456_000),
        SignedDuration::from_micros(i64::MAX),
        SignedDuration::from_micros(i64::MIN),
    ] {
        let mut buf = Vec::new();
        original
            .encode(
                SignedDuration::natural_oid(&ConnContext::default()).unwrap(),
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        assert_eq!(buf.len(), 20);
        assert_eq!(buf[12..], [0; 8]);
        assert_eq!(
            SignedDuration::from_binary(oid::INTERVAL, &buf[4..], &ConnContext::default()).unwrap(),
            original
        );
    }
}

#[test]
fn signed_duration_encode_errors() {
    let mut buf = Vec::new();
    SignedDuration::from_nanos(1)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    SignedDuration::from_nanos(-1_001)
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    SignedDuration::MAX
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    SignedDuration::MIN
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    (SignedDuration::from_micros(i64::MAX) + SignedDuration::from_micros(1))
        .encode(oid::INTERVAL, &mut buf, &ConnContext::default())
        .unwrap_err();
    SignedDuration::from_secs(1)
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap_err();
}

#[test]
fn encode_sub_microsecond_errors() {
    let context = ConnContext::default();
    let mut buf = Vec::new();
    let assert_precision_loss = |result: Result<(), ValueEncodeError>| {
        let error = result.unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::PrecisionLoss(_)),
            "{error}"
        );
    };

    assert_precision_loss(time(10, 30, 45, 123_456_789).encode(oid::TIME, &mut buf, &context));
    time(10, 30, 45, 123_456_000)
        .encode(oid::TIME, &mut buf, &context)
        .unwrap();

    assert_precision_loss(date(2024, 1, 15).at(10, 30, 45, 1).encode(
        oid::TIMESTAMP,
        &mut buf,
        &context,
    ));
    assert_precision_loss(date(1969, 7, 20).at(20, 17, 40, 999_999_999).encode(
        oid::TIMESTAMP,
        &mut buf,
        &context,
    ));
    date(2024, 1, 15)
        .at(10, 30, 45, 1_000)
        .encode(oid::TIMESTAMP, &mut buf, &context)
        .unwrap();

    assert_precision_loss(Timestamp::new(1_700_000_000, 1).unwrap().encode(
        oid::TIMESTAMPTZ,
        &mut buf,
        &context,
    ));
    assert_precision_loss(Timestamp::new(-1_700_000_000, -999).unwrap().encode(
        oid::TIMESTAMPTZ,
        &mut buf,
        &context,
    ));
    Timestamp::new(-1_700_000_000, -1_000)
        .unwrap()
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

#[test]
fn datetime_encode_rejects_timestamptz() {
    for datetime in [
        date(2024, 1, 15).at(10, 30, 45, 0),
        date(2024, 1, 15).at(10, 30, 45, 123_456_000),
        date(1969, 7, 20).at(20, 17, 40, 0),
        PG_EPOCH_DT,
        DateTime::MIN,
        DateTime::MAX,
        date(2024, 1, 15).at(10, 30, 45, 1),
        date(2024, 1, 15).at(10, 30, 45, 999_999_999),
    ] {
        assert_encode_type_mismatch::<DateTime, _>(&datetime, oid::TIMESTAMPTZ);
        assert_encode_type_mismatch::<DateTime, _>(&Some(datetime), oid::TIMESTAMPTZ);
    }
    assert_eq!(
        encoded(
            &date(2024, 1, 15).at(10, 30, 45, 123_456_000),
            oid::TIMESTAMP
        ),
        [
            &8_i32.to_be_bytes()[..],
            &758_629_845_123_456_i64.to_be_bytes()
        ]
        .concat()
    );
}

#[test]
fn timestamp_encode_rejects_timestamp() {
    for timestamp in [
        Timestamp::from_microsecond(1_705_314_645_123_456).unwrap(),
        Timestamp::UNIX_EPOCH,
        PG_EPOCH_TS,
        Timestamp::new(-1_700_000_000, -1_000).unwrap(),
        Timestamp::MIN,
        Timestamp::MAX,
        Timestamp::new(1_700_000_000, 1).unwrap(),
        Timestamp::new(-1_700_000_000, -999).unwrap(),
    ] {
        assert_encode_type_mismatch::<Timestamp, _>(&timestamp, oid::TIMESTAMP);
        assert_encode_type_mismatch::<Timestamp, _>(&Some(timestamp), oid::TIMESTAMP);
    }
    assert_eq!(
        encoded(
            &Timestamp::from_microsecond(1_705_314_645_123_456).unwrap(),
            oid::TIMESTAMPTZ
        ),
        [
            &8_i32.to_be_bytes()[..],
            &758_629_845_123_456_i64.to_be_bytes()
        ]
        .concat()
    );
}

fn encoded<T: ToWireValue>(value: &T, target_oid: Oid) -> Vec<u8> {
    let mut buf = Vec::new();
    value
        .encode(target_oid, &mut buf, &ConnContext::default())
        .unwrap();
    buf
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

#[test]
fn timestamptz_text_matches_binary() {
    let context = ConnContext::default();
    for (text, binary) in SERVER_TIMESTAMPS {
        let binary = binary.to_be_bytes();
        assert_eq!(
            Timestamp::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &context)
                .map_err(|error| error.reason.to_string()),
            Timestamp::from_binary(oid::TIMESTAMPTZ, &binary, &context)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
        assert_eq!(
            ZonedDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &context)
                .map_err(|error| error.reason.to_string()),
            ZonedDateTime::from_binary(oid::TIMESTAMPTZ, &binary, &context)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
    }
}

#[test]
fn date_text_matches_binary() {
    let context = ConnContext::default();
    for (text, pg_days) in SERVER_DATES {
        assert_eq!(
            Date::from_text(oid::DATE, text.as_bytes(), &context).unwrap(),
            Date::from_binary(oid::DATE, &pg_days.to_be_bytes(), &context).unwrap(),
            "{text}"
        );
    }
}

#[test]
fn timestamp_text_matches_binary() {
    let context = ConnContext::default();
    for (text, usecs) in SERVER_PLAIN_TIMESTAMPS {
        assert_eq!(
            DateTime::from_text(oid::TIMESTAMP, text.as_bytes(), &context).unwrap(),
            DateTime::from_binary(oid::TIMESTAMP, &usecs.to_be_bytes(), &context).unwrap(),
            "{text}"
        );
    }
}

#[test]
fn date_and_timestamp_text_out_of_range() {
    let context = ConnContext::default();
    for text in ["infinity", "-infinity", "10000-01-01", "5874897-12-31"] {
        let error = Date::from_text(oid::DATE, text.as_bytes(), &context).unwrap_err();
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
        let error = DateTime::from_text(oid::TIMESTAMP, text.as_bytes(), &context).unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::OutOfRange(_)),
            "{text}: {error}"
        );
    }
}

#[test]
fn bc_text_through_array_and_range() {
    let context = ConnContext::default();
    let date = Date::from_text(oid::DATE, b"0044-03-15 BC", &context).unwrap();
    let datetime =
        DateTime::from_text(oid::TIMESTAMP, b"0044-03-15 12:00:00 BC", &context).unwrap();
    assert_eq!(
        PgArray::<Date>::from_text(oid::DATE_ARRAY, br#"{"0044-03-15 BC"}"#, &context)
            .unwrap()
            .into_elements(),
        [date]
    );
    assert_eq!(
        PgArray::<DateTime>::from_text(
            oid::TIMESTAMP_ARRAY,
            br#"{"0044-03-15 12:00:00 BC"}"#,
            &context
        )
        .unwrap()
        .into_elements(),
        [datetime]
    );
    assert_eq!(
        PgRange::<Date>::from_text(oid::DATERANGE, br#"["0044-03-15 BC",)"#, &context).unwrap(),
        PgRange::NonEmpty {
            lower: Bound::Included(date),
            upper: Bound::Unbounded,
        }
    );
}

#[test]
fn time_text_boundaries() {
    let context = ConnContext::default();
    for (text, usecs) in [
        ("00:00:00", 0),
        ("12:34:56.05", 45_296_050_000),
        ("23:59:59.999999", USECS_PER_DAY - 1),
    ] {
        assert_eq!(
            Time::from_text(oid::TIME, text.as_bytes(), &context).unwrap(),
            Time::from_binary(oid::TIME, &usecs.to_be_bytes(), &context).unwrap(),
            "{text}"
        );
    }
    for text in ["24:00:00", "24:00:01"] {
        let error = Time::from_text(oid::TIME, text.as_bytes(), &context).unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::OutOfRange(_)),
            "{text}: {error}"
        );
    }
    let error = Time::from_text(oid::TIME, b"12:34:56+00", &context).unwrap_err();
    assert!(
        matches!(error.reason, ConversionReason::Malformed(_)),
        "{error}"
    );
}
