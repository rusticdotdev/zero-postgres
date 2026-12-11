use super::*;
use crate::conversion::timestamptz_text::tests::SERVER_TIMESTAMPS;
use jiff::civil::{date, time};

#[test]
fn date_text() {
    let date = Date::from_text(oid::DATE, b"2024-01-15", &TypeRegistry::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month(), 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary() {
    // 2024-01-15 is 8780 days since 2000-01-01
    let days: i32 = 8780;
    let bytes = days.to_be_bytes();
    let date = Date::from_binary(oid::DATE, &bytes, &TypeRegistry::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month(), 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary_before_epoch() {
    assert_eq!(
        Date::from_binary(oid::DATE, &(-1_i32).to_be_bytes(), &TypeRegistry::default()).unwrap(),
        date(1999, 12, 31)
    );
    assert_eq!(
        Date::from_binary(
            oid::DATE,
            &(-36_524_i32).to_be_bytes(),
            &TypeRegistry::default()
        )
        .unwrap(),
        date(1900, 1, 1)
    );
}

#[test]
fn date_binary_infinity() {
    Date::from_binary(oid::DATE, &i32::MAX.to_be_bytes(), &TypeRegistry::default()).unwrap_err();
    Date::from_binary(oid::DATE, &i32::MIN.to_be_bytes(), &TypeRegistry::default()).unwrap_err();
}

#[test]
fn date_roundtrip() {
    let original = date(2024, 1, 15);
    let mut buf = Vec::new();
    original
        .encode(
            Date::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded = Date::from_binary(oid::DATE, &buf[4..], &TypeRegistry::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn date_roundtrip_before_epoch() {
    let original = date(1900, 1, 1);
    let mut buf = Vec::new();
    original
        .encode(
            Date::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    assert_eq!(buf[4..], (-36_524_i32).to_be_bytes());
}

#[test]
fn time_text() {
    let time = Time::from_text(oid::TIME, b"10:30:45", &TypeRegistry::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
}

#[test]
fn time_text_with_micros() {
    let time = Time::from_text(oid::TIME, b"10:30:45.123456", &TypeRegistry::default()).unwrap();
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
    let time = Time::from_binary(oid::TIME, &bytes, &TypeRegistry::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
}

#[test]
fn time_binary_out_of_range() {
    Time::from_binary(
        oid::TIME,
        &USECS_PER_DAY.to_be_bytes(),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    Time::from_binary(oid::TIME, &(-1_i64).to_be_bytes(), &TypeRegistry::default()).unwrap_err();
}

#[test]
fn time_roundtrip() {
    let original = time(10, 30, 45, 123_456_000);
    let mut buf = Vec::new();
    original
        .encode(
            Time::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded = Time::from_binary(oid::TIME, &buf[4..], &TypeRegistry::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamp_text() {
    let ts = DateTime::from_text(
        oid::TIMESTAMP,
        b"2024-01-15 10:30:45",
        &TypeRegistry::default(),
    )
    .unwrap();
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month(), 1);
    assert_eq!(ts.day(), 15);
    assert_eq!(ts.hour(), 10);
    assert_eq!(ts.minute(), 30);
    assert_eq!(ts.second(), 45);
}

#[test]
fn timestamptz_text_is_utc() {
    assert_eq!(
        DateTime::from_text(
            oid::TIMESTAMPTZ,
            b"2024-01-15 10:30:45.123456+09",
            &TypeRegistry::default()
        )
        .unwrap(),
        date(2024, 1, 15).at(1, 30, 45, 123_456_000)
    );
    assert_eq!(
        DateTime::from_text(
            oid::TIMESTAMPTZ,
            b"2024-01-15 10:30:45-05:30",
            &TypeRegistry::default()
        )
        .unwrap(),
        date(2024, 1, 15).at(16, 0, 45, 0)
    );
    assert_eq!(
        DateTime::from_text(
            oid::TIMESTAMPTZ,
            b"2024-01-15 10:30:45-05:30",
            &TypeRegistry::default()
        )
        .unwrap(),
        DateTime::from_binary(
            oid::TIMESTAMPTZ,
            &758_649_645_000_000_i64.to_be_bytes(),
            &TypeRegistry::default()
        )
        .unwrap()
    );
}

#[test]
fn timestamp_binary() {
    // 2024-01-15 10:30:45 UTC
    // Days since 2000-01-01: 8780
    let day_usecs: i64 = 8780 * USECS_PER_DAY;
    let time_usecs: i64 = (10 * 3600 + 30 * 60 + 45) * USECS_PER_SEC;
    let total_usecs = day_usecs + time_usecs;
    let bytes = total_usecs.to_be_bytes();
    let ts = DateTime::from_binary(oid::TIMESTAMP, &bytes, &TypeRegistry::default()).unwrap();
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
            &TypeRegistry::default()
        )
        .unwrap(),
        date(1999, 12, 31).at(23, 59, 59, 999_999_000)
    );
    assert_eq!(
        Timestamp::from_binary(
            oid::TIMESTAMPTZ,
            &(-1_i64).to_be_bytes(),
            &TypeRegistry::default()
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
        &TypeRegistry::default(),
    )
    .unwrap_err();
    DateTime::from_binary(
        oid::TIMESTAMP,
        &i64::MIN.to_be_bytes(),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    Timestamp::from_binary(
        oid::TIMESTAMPTZ,
        &i64::MAX.to_be_bytes(),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    Timestamp::from_binary(
        oid::TIMESTAMPTZ,
        &i64::MIN.to_be_bytes(),
        &TypeRegistry::default(),
    )
    .unwrap_err();
}

#[test]
fn timestamp_roundtrip() {
    let original = date(2024, 1, 15).at(10, 30, 45, 123_456_000);
    let mut buf = Vec::new();
    original
        .encode(
            DateTime::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded =
        DateTime::from_binary(oid::TIMESTAMP, &buf[4..], &TypeRegistry::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamp_roundtrip_before_epoch() {
    let original = date(1969, 7, 20).at(20, 17, 40, 123_456_000);
    let mut buf = Vec::new();
    original
        .encode(
            DateTime::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded =
        DateTime::from_binary(oid::TIMESTAMP, &buf[4..], &TypeRegistry::default()).unwrap();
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
            Timestamp::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &TypeRegistry::default())
                .unwrap(),
            expected,
            "{text}"
        );
    }
    assert_eq!(
        Timestamp::from_text(
            oid::TIMESTAMPTZ,
            b"2024-01-15 10:30:45.123456+00",
            &TypeRegistry::default()
        )
        .unwrap(),
        expected + SignedDuration::from_micros(123_456)
    );
    Timestamp::from_text(oid::TIMESTAMPTZ, b"infinity", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn timestamptz_binary() {
    let day_usecs: i64 = 8780 * USECS_PER_DAY;
    let time_usecs: i64 = (10 * 3600 + 30 * 60 + 45) * USECS_PER_SEC;
    let total_usecs = day_usecs + time_usecs;
    let bytes = total_usecs.to_be_bytes();
    let ts = Timestamp::from_binary(oid::TIMESTAMPTZ, &bytes, &TypeRegistry::default())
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
            Timestamp::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded =
        Timestamp::from_binary(oid::TIMESTAMPTZ, &buf[4..], &TypeRegistry::default()).unwrap();
    assert_eq!(original, decoded);
}

fn interval_bytes(months: i32, days: i32, microseconds: i64) -> Vec<u8> {
    let mut buf = Vec::new();
    Interval {
        months,
        days,
        microseconds,
    }
    .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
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
        &TypeRegistry::default(),
    )
    .unwrap();
    assert_eq!(decoded, expected);
    assert_eq!(decoded.time_zone(), &TimeZone::UTC);
    assert_eq!(decoded.hour(), 10);
    ZonedDateTime::from_text(oid::TIMESTAMPTZ, b"infinity", &TypeRegistry::default()).unwrap_err();
    ZonedDateTime::from_text(
        oid::TIMESTAMP,
        b"2024-01-15 19:30:45+09",
        &TypeRegistry::default(),
    )
    .unwrap_err();
}

#[test]
fn zoned_binary() {
    let decoded = ZonedDateTime::from_binary(
        oid::TIMESTAMPTZ,
        &0x0002b1f8466f4180_u64.to_be_bytes(),
        &TypeRegistry::default(),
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
        &TypeRegistry::default(),
    )
    .unwrap_err();
    ZonedDateTime::from_binary(
        oid::TIMESTAMPTZ,
        &i64::MIN.to_be_bytes(),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    ZonedDateTime::from_binary(
        oid::TIMESTAMP,
        &0_i64.to_be_bytes(),
        &TypeRegistry::default(),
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
                ZonedDateTime::natural_oid(&TypeRegistry::default()).unwrap(),
                &mut buf,
                &TypeRegistry::default(),
            )
            .unwrap();
        assert_eq!(buf[..4], 8_i32.to_be_bytes());
        assert_eq!(
            ZonedDateTime::from_binary(oid::TIMESTAMPTZ, &buf[4..], &TypeRegistry::default())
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
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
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
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    date(2024, 1, 15)
        .at(10, 30, 45, 0)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .encode(oid::TIMESTAMP, &mut buf, &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn span_text_unsupported() {
    let error = Span::from_text(oid::INTERVAL, b"04:05:06", &TypeRegistry::default()).unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED)
        ),
        "{error}"
    );
    Span::from_text(oid::TIME, b"04:05:06", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn span_binary() {
    assert_eq!(
        Span::from_binary(
            oid::INTERVAL,
            &0x000000036c97ca88000000030000000e_u128.to_be_bytes(),
            &TypeRegistry::default()
        )
        .unwrap()
        .fieldwise(),
        Span::new()
            .months(14)
            .days(3)
            .microseconds(14_706_789_000_i64)
            .fieldwise()
    );
    Span::from_binary(oid::INTERVAL, &[0; 8], &TypeRegistry::default()).unwrap_err();
    Span::from_binary(
        oid::TIME,
        &interval_bytes(0, 0, 1),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MIN, i32::MIN, i64::MIN),
        &TypeRegistry::default(),
    )
    .unwrap_err();
}

#[test]
fn span_mixed_signs() {
    let error = Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(-1, 0, 1),
        &TypeRegistry::default(),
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
        &TypeRegistry::default(),
    )
    .unwrap();
}

#[test]
fn span_out_of_range() {
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, 0, 0),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, i32::MAX, 0),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 0, i64::MAX),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    let error = Span::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &TypeRegistry::default(),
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
            Span::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    assert_eq!(buf[..4], 16_i32.to_be_bytes());
    assert_eq!(buf[4..], interval_bytes(14, 10, 14_706_789_012));

    buf.clear();
    Span::new()
        .months(-1)
        .days(-2)
        .seconds(-3)
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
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
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(
        Span::from_binary(oid::INTERVAL, &buf[4..], &TypeRegistry::default())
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
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    Span::new()
        .microseconds(1)
        .nanoseconds(1_500)
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    Span::new()
        .days(1)
        .encode(oid::INT8, &mut buf, &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn signed_duration_text_unsupported() {
    let error = SignedDuration::from_text(oid::INTERVAL, b"04:05:06", &TypeRegistry::default())
        .unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED)
        ),
        "{error}"
    );
    SignedDuration::from_text(oid::TIME, b"04:05:06", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn signed_duration_binary() {
    assert_eq!(
        SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, -1),
            &TypeRegistry::default()
        )
        .unwrap(),
        SignedDuration::from_micros(-1)
    );
    assert_eq!(
        SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, i64::MAX),
            &TypeRegistry::default()
        )
        .unwrap(),
        SignedDuration::from_micros(i64::MAX)
    );
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(-1, 0, 0),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 2, -1),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MIN, i32::MIN, i64::MIN),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    SignedDuration::from_binary(oid::INTERVAL, &[0; 8], &TypeRegistry::default()).unwrap_err();
    SignedDuration::from_binary(
        oid::TIME,
        &interval_bytes(0, 0, 1),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    let error = SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 1, 0),
        &TypeRegistry::default(),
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
                SignedDuration::natural_oid(&TypeRegistry::default()).unwrap(),
                &mut buf,
                &TypeRegistry::default(),
            )
            .unwrap();
        assert_eq!(buf.len(), 20);
        assert_eq!(buf[12..], [0; 8]);
        assert_eq!(
            SignedDuration::from_binary(oid::INTERVAL, &buf[4..], &TypeRegistry::default())
                .unwrap(),
            original
        );
    }
}

#[test]
fn signed_duration_encode_errors() {
    let mut buf = Vec::new();
    SignedDuration::from_nanos(1)
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    SignedDuration::from_nanos(-1_001)
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    SignedDuration::MAX
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    SignedDuration::MIN
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (SignedDuration::from_micros(i64::MAX) + SignedDuration::from_micros(1))
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    SignedDuration::from_secs(1)
        .encode(oid::INT8, &mut buf, &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn encode_sub_microsecond_errors() {
    let mut buf = Vec::new();

    time(10, 30, 45, 123_456_789)
        .encode(oid::TIME, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    time(10, 30, 45, 123_456_000)
        .encode(oid::TIME, &mut buf, &TypeRegistry::default())
        .unwrap();

    date(2024, 1, 15)
        .at(10, 30, 45, 1)
        .encode(oid::TIMESTAMP, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    date(2024, 1, 15)
        .at(10, 30, 45, 1)
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    date(2024, 1, 15)
        .at(10, 30, 45, 1_000)
        .encode(oid::TIMESTAMP, &mut buf, &TypeRegistry::default())
        .unwrap();

    Timestamp::new(1_700_000_000, 1)
        .unwrap()
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    Timestamp::new(-1_700_000_000, -999)
        .unwrap()
        .encode(oid::TIMESTAMP, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    Timestamp::new(-1_700_000_000, -1_000)
        .unwrap()
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
        .unwrap();
}

#[test]
fn timestamptz_text_matches_binary() {
    let registry = TypeRegistry::default();
    for (text, binary) in SERVER_TIMESTAMPS {
        let binary = binary.to_be_bytes();
        assert_eq!(
            Timestamp::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &registry)
                .map_err(|error| error.reason.to_string()),
            Timestamp::from_binary(oid::TIMESTAMPTZ, &binary, &registry)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
        assert_eq!(
            DateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &registry)
                .map_err(|error| error.reason.to_string()),
            DateTime::from_binary(oid::TIMESTAMPTZ, &binary, &registry)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
        assert_eq!(
            ZonedDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &registry)
                .map_err(|error| error.reason.to_string()),
            ZonedDateTime::from_binary(oid::TIMESTAMPTZ, &binary, &registry)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
    }
}
