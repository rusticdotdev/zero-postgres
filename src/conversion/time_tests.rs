use super::*;
use crate::conversion::timestamptz_text::tests::SERVER_TIMESTAMPS;

#[test]
fn date_text() {
    let date = time::Date::from_text(oid::DATE, b"2024-01-15", &TypeRegistry::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month() as u8, 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary() {
    // 2024-01-15 is 8780 days since 2000-01-01
    let days: i32 = 8780;
    let bytes = days.to_be_bytes();
    let date = time::Date::from_binary(oid::DATE, &bytes, &TypeRegistry::default()).unwrap();
    assert_eq!(date.year(), 2024);
    assert_eq!(date.month() as u8, 1);
    assert_eq!(date.day(), 15);
}

#[test]
fn date_binary_infinity() {
    time::Date::from_binary(oid::DATE, &i32::MAX.to_be_bytes(), &TypeRegistry::default())
        .unwrap_err();
    time::Date::from_binary(oid::DATE, &i32::MIN.to_be_bytes(), &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn date_roundtrip() {
    let original = time::Date::from_calendar_date(2024, time::Month::January, 15).unwrap();
    let mut buf = Vec::new();
    original
        .encode(
            time::Date::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded = time::Date::from_binary(oid::DATE, &buf[4..], &TypeRegistry::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn time_text() {
    let time = time::Time::from_text(oid::TIME, b"10:30:45", &TypeRegistry::default()).unwrap();
    assert_eq!(time.hour(), 10);
    assert_eq!(time.minute(), 30);
    assert_eq!(time.second(), 45);
}

#[test]
fn time_text_with_micros() {
    let time =
        time::Time::from_text(oid::TIME, b"10:30:45.123456", &TypeRegistry::default()).unwrap();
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
    let time = time::Time::from_binary(oid::TIME, &bytes, &TypeRegistry::default()).unwrap();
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
            time::Time::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded = time::Time::from_binary(oid::TIME, &buf[4..], &TypeRegistry::default()).unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn timestamp_text() {
    let ts = time::PrimitiveDateTime::from_text(
        oid::TIMESTAMP,
        b"2024-01-15 10:30:45",
        &TypeRegistry::default(),
    )
    .unwrap();
    assert_eq!(ts.year(), 2024);
    assert_eq!(ts.month() as u8, 1);
    assert_eq!(ts.day(), 15);
    assert_eq!(ts.hour(), 10);
    assert_eq!(ts.minute(), 30);
    assert_eq!(ts.second(), 45);
}

#[test]
fn timestamptz_text_is_utc() {
    let registry = TypeRegistry::default();
    let expected = time::macros::datetime!(2024-01-15 16:00:45.123456);
    for text in [
        "2024-01-15 16:00:45.123456+00",
        "2024-01-16 01:00:45.123456+09",
        "2024-01-15 10:30:45.123456-05:30",
    ] {
        assert_eq!(
            time::PrimitiveDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &registry)
                .unwrap(),
            expected,
            "{text}"
        );
        assert_eq!(
            time::OffsetDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &registry).unwrap(),
            expected.assume_utc(),
            "{text}"
        );
    }
    assert_eq!(
        time::PrimitiveDateTime::from_text(
            oid::TIMESTAMPTZ,
            b"2024-01-15 16:00:45.123456+00",
            &registry
        )
        .unwrap(),
        time::PrimitiveDateTime::from_binary(
            oid::TIMESTAMPTZ,
            &758_649_645_123_456_i64.to_be_bytes(),
            &registry
        )
        .unwrap()
    );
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
    let ts = time::PrimitiveDateTime::from_binary(oid::TIMESTAMP, &bytes, &TypeRegistry::default())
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
            time::PrimitiveDateTime::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded =
        time::PrimitiveDateTime::from_binary(oid::TIMESTAMP, &buf[4..], &TypeRegistry::default())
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
    let ts = time::OffsetDateTime::from_binary(oid::TIMESTAMPTZ, &bytes, &TypeRegistry::default())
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
            time::OffsetDateTime::natural_oid(&TypeRegistry::default()).unwrap(),
            &mut buf,
            &TypeRegistry::default(),
        )
        .unwrap();
    let decoded =
        time::OffsetDateTime::from_binary(oid::TIMESTAMPTZ, &buf[4..], &TypeRegistry::default())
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
    .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
    .unwrap();
    buf.split_off(4)
}

#[test]
fn signed_duration_text_unsupported() {
    let error =
        time::SignedDuration::from_text(oid::INTERVAL, b"04:05:06", &TypeRegistry::default())
            .unwrap_err();
    assert!(
        matches!(
            error.reason,
            ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED)
        ),
        "{error}"
    );
    time::SignedDuration::from_text(oid::TIME, b"04:05:06", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn signed_duration_binary() {
    assert_eq!(
        time::SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, -1),
            &TypeRegistry::default()
        )
        .unwrap(),
        time::SignedDuration::microseconds(-1)
    );
    assert_eq!(
        time::SignedDuration::from_binary(
            oid::INTERVAL,
            &interval_bytes(0, 0, i64::MAX),
            &TypeRegistry::default()
        )
        .unwrap(),
        time::SignedDuration::microseconds(i64::MAX)
    );
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(-1, 0, 0),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(0, 2, -1),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MAX, i32::MAX, i64::MAX),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(
        oid::INTERVAL,
        &interval_bytes(i32::MIN, i32::MIN, i64::MIN),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    time::SignedDuration::from_binary(oid::INTERVAL, &[0; 8], &TypeRegistry::default())
        .unwrap_err();
    time::SignedDuration::from_binary(
        oid::TIME,
        &interval_bytes(0, 0, 1),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    let error = time::SignedDuration::from_binary(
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
        time::SignedDuration::ZERO,
        time::SignedDuration::new(100 * 86_400 + 5, 123_456_000),
        time::SignedDuration::new(-100 * 86_400 - 5, -123_456_000),
        time::SignedDuration::microseconds(i64::MAX),
        time::SignedDuration::microseconds(i64::MIN),
    ] {
        let mut buf = Vec::new();
        original
            .encode(
                time::SignedDuration::natural_oid(&TypeRegistry::default()).unwrap(),
                &mut buf,
                &TypeRegistry::default(),
            )
            .unwrap();
        assert_eq!(buf.len(), 20);
        assert_eq!(buf[12..], [0; 8]);
        assert_eq!(
            time::SignedDuration::from_binary(oid::INTERVAL, &buf[4..], &TypeRegistry::default())
                .unwrap(),
            original
        );
    }
}

#[test]
fn signed_duration_encode_errors() {
    let mut buf = Vec::new();
    time::SignedDuration::nanoseconds(1)
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    time::SignedDuration::nanoseconds(-1_001)
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    time::SignedDuration::MAX
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    time::SignedDuration::MIN
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (time::SignedDuration::microseconds(i64::MAX) + time::SignedDuration::MICROSECOND)
        .encode(oid::INTERVAL, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    time::SignedDuration::SECOND
        .encode(oid::INT8, &mut buf, &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn encode_sub_microsecond_errors() {
    use time::macros::{datetime, time};

    let mut buf = Vec::new();

    time!(10:30:45.123456789)
        .encode(oid::TIME, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    time!(10:30:45.123456)
        .encode(oid::TIME, &mut buf, &TypeRegistry::default())
        .unwrap();

    datetime!(2024-01-15 10:30:45.000000001)
        .encode(oid::TIMESTAMP, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    datetime!(2024-01-15 10:30:45.000000001)
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    datetime!(2024-01-15 10:30:45.000001)
        .encode(oid::TIMESTAMP, &mut buf, &TypeRegistry::default())
        .unwrap();

    datetime!(2024-01-15 10:30:45.000000999 +09:00)
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    datetime!(1950-01-15 10:30:45.000000999 UTC)
        .encode(oid::TIMESTAMP, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    datetime!(1950-01-15 10:30:45.000001 UTC)
        .encode(oid::TIMESTAMPTZ, &mut buf, &TypeRegistry::default())
        .unwrap();
}

#[test]
fn timestamptz_text_matches_binary() {
    let registry = TypeRegistry::default();
    for (text, binary) in SERVER_TIMESTAMPS {
        let binary = binary.to_be_bytes();
        assert_eq!(
            time::OffsetDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &registry)
                .map_err(|error| error.reason.to_string()),
            time::OffsetDateTime::from_binary(oid::TIMESTAMPTZ, &binary, &registry)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
        assert_eq!(
            time::PrimitiveDateTime::from_text(oid::TIMESTAMPTZ, text.as_bytes(), &registry)
                .map_err(|error| error.reason.to_string()),
            time::PrimitiveDateTime::from_binary(oid::TIMESTAMPTZ, &binary, &registry)
                .map_err(|error| error.reason.to_string()),
            "{text}"
        );
    }
}

#[test]
fn time_text_valid() {
    let registry = TypeRegistry::default();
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
            time::Time::from_text(oid::TIME, text.as_bytes(), &registry).unwrap(),
            expected,
            "{text}"
        );
    }
}

#[test]
fn time_text_24_00_00() {
    let registry = TypeRegistry::default();
    for text in ["24:00:00", "24:00:00.0", "24:00:00.000000"] {
        let error = time::Time::from_text(oid::TIME, text.as_bytes(), &registry).unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::OutOfRange("24:00:00 cannot be represented as time::Time")
            ),
            "{text}: {error}"
        );
    }
}

#[test]
fn time_text_past_24_00_00() {
    let registry = TypeRegistry::default();
    for text in [
        "24:00:01",
        "24:01:00",
        "24:00:00.000001",
        "25:00:00",
        "99:59:59",
        "99:59:59.999999",
    ] {
        let error = time::Time::from_text(oid::TIME, text.as_bytes(), &registry).unwrap_err();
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
    let registry = TypeRegistry::default();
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
        let error = time::Time::from_text(oid::TIME, bytes, &registry).unwrap_err();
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
    let registry = TypeRegistry::default();
    for oid in [oid::TIMETZ, oid::TEXT, oid::TIMESTAMP, oid::INTERVAL] {
        let error = time::Time::from_text(oid, b"12:34:56", &registry).unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::TypeMismatch(_)),
            "{oid}: {error}"
        );
    }
}

#[test]
fn time_binary_valid() {
    let registry = TypeRegistry::default();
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
            time::Time::from_binary(oid::TIME, &usecs.to_be_bytes(), &registry).unwrap(),
            expected,
            "{usecs}"
        );
    }
}

#[test]
fn time_binary_out_of_range() {
    let registry = TypeRegistry::default();
    for (usecs, message) in [
        (
            86_400_000_000_i64,
            "24:00:00 cannot be represented as time::Time",
        ),
        (-1, "time is negative"),
        (i64::MIN, "time is negative"),
        (-256 * 3_600_000_000, "time is negative"),
        (86_400_000_001, "time is past 24:00:00"),
        (256 * 3_600_000_000, "time is past 24:00:00"),
        (i64::MAX, "time is past 24:00:00"),
    ] {
        let error =
            time::Time::from_binary(oid::TIME, &usecs.to_be_bytes(), &registry).unwrap_err();
        assert!(
            matches!(error.reason, ConversionReason::OutOfRange(reason) if reason == message),
            "{usecs}: {error}"
        );
    }
}

#[test]
fn time_binary_wrong_length() {
    let registry = TypeRegistry::default();
    for bytes in [&[][..], &[0; 4], &[0; 7], &[0; 9], &[0; 12]] {
        let error = time::Time::from_binary(oid::TIME, bytes, &registry).unwrap_err();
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
    let registry = TypeRegistry::default();
    for text in [
        "00:00:00",
        "00:00:00.000001",
        "01:02:03.04",
        "12:34:56.5",
        "12:34:56.123456",
        "23:59:59",
        "23:59:59.999999",
    ] {
        let from_text = time::Time::from_text(oid::TIME, text.as_bytes(), &registry).unwrap();
        let usecs = i64::from(from_text.hour()) * 3_600_000_000
            + i64::from(from_text.minute()) * 60_000_000
            + i64::from(from_text.second()) * 1_000_000
            + i64::from(from_text.microsecond());
        assert_eq!(
            time::Time::from_binary(oid::TIME, &usecs.to_be_bytes(), &registry).unwrap(),
            from_text,
            "{text}"
        );
    }
}
