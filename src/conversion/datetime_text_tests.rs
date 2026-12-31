use super::*;

pub(in crate::conversion) const SERVER_TIMESTAMPS: [(&str, u64); 14] = [
    ("2024-01-15 19:30:45+09", 0x0002b1f8466d5f40),
    ("2024-01-15 16:00:45+05:30", 0x0002b1f8466d5f40),
    ("2024-01-15 05:30:45-05", 0x0002b1f8466d5f40),
    ("2024-01-15 19:30:45.123456+09", 0x0002b1f8466f4180),
    ("2024-01-15 19:30:45.1+09", 0x0002b1f8466ee5e0),
    ("1969-07-21 05:17:40+09", 0xfffc96188bae6100),
    ("0001-01-01 08:27:52+08:27:52", 0xff1fe2ffc59c6000),
    ("0044-03-15 20:27:52+08:27:52 BC", 0xff1af9e8fb46d000),
    ("0044-03-15 07:03:58-04:56:02 BC", 0xff1af9e8fb46d000),
    ("4713-11-24 08:27:52+08:27:52 BC", 0xfd0f9983eb0ae000),
    ("294277-01-01 08:59:59.999999+09", 0x7fffff5bb3b29fff),
    ("10000-01-01 09:00:00+09", 0x0380e70b913b8000),
    ("2000-03-01 08:59:59+09", 0x000004b6fe6b3dc0),
    ("1900-01-01 08:27:52+08:27:52", 0xfff4c9ee7c0b8000),
];

#[test]
fn server_timestamps() {
    for (text, binary) in SERVER_TIMESTAMPS {
        assert_eq!(
            parse_timestamptz_usecs(text.as_bytes()).unwrap(),
            binary.cast_signed(),
            "{text}"
        );
    }
}

#[test]
fn optional_fields() {
    for (text, usecs) in [
        ("2000-01-01 00:00:00+00", 0),
        ("2000-01-01 00:00:00.5+00", 500_000),
        ("2000-01-01 00:00:00.000001+00", 1),
        ("2000-01-01 09:00:00+09", 0),
        ("2000-01-01 05:30:00+05:30", 0),
        ("2000-01-01 08:27:52+08:27:52", 0),
        ("1999-12-31 18:30:00-05:30", 0),
        ("0001-01-01 00:00:00+00 BC", -63_113_904_000_000_000),
        ("0001-12-31 23:59:59.999999+00 BC", -63_082_281_600_000_001),
    ] {
        assert_eq!(
            parse_timestamptz_usecs(text.as_bytes()).unwrap(),
            usecs,
            "{text}"
        );
    }
}

#[test]
fn rejects_malformed_optional_fields() {
    for text in [
        "2024-01-15 10:30:45.+00",
        "2024-01-15 10:30:45.1234567+00",
        "2024-01-15 10:30:45.12a+00",
        "2024-01-15 10:30:45+0",
        "2024-01-15 10:30:45+05:3",
        "2024-01-15 10:30:45+05:30:1",
        "2024-01-15 10:30:45+05:30:1x",
        "2024-01-15 10:30:45+05:60",
        "2024-01-15 10:30:45+05:30:60",
        "2024-01-15 10:30:45+00 BCX",
        "2024-01-15 10:30:45+00BC",
        "2024-01-15 10:30:45 BC",
        "20245678-01-15 10:30:45+00",
        "2024-01-15",
        "2024-01-15 24:00:00+00",
    ] {
        assert!(
            matches!(
                parse_timestamptz_usecs(text.as_bytes()),
                Err(ConversionReason::Malformed(_))
            ),
            "{text}"
        );
    }
}

#[test]
fn rejects_other_datestyles() {
    for text in [
        "01/15/2024 19:30:45 KST",
        "15/01/2024 19:30:45 KST",
        "15.01.2024 19:30:45 KST",
        "Mon Jan 15 19:30:45 2024 KST",
        "Mon 15 Jan 19:30:45 2024 KST",
        "2024-01-15T19:30:45+09:00",
    ] {
        assert!(
            matches!(
                parse_timestamptz_usecs(text.as_bytes()),
                Err(reason) if reason.to_string() == "invalid timestamptz"
            ),
            "{text}"
        );
    }
}

#[test]
fn out_of_range() {
    for text in [
        "infinity",
        "-infinity",
        "999999-01-01 00:00:00+00",
        "5874897-12-31 00:00:00+00",
    ] {
        assert!(
            matches!(
                parse_timestamptz_usecs(text.as_bytes()),
                Err(ConversionReason::OutOfRange(_))
            ),
            "{text}"
        );
    }
}

pub(in crate::conversion) const SERVER_DATES: [(&str, i32); 9] = [
    ("2024-01-15", 8_780),
    ("2000-01-01", 0),
    ("2000-02-29", 59),
    ("1999-12-31", -1),
    ("9999-12-31", 2_921_939),
    ("0001-01-01", -730_119),
    ("0001-12-31 BC", -730_120),
    ("0044-03-15 BC", -746_117),
    ("4714-11-24 BC", -2_451_545),
];

pub(in crate::conversion) const SERVER_PLAIN_TIMESTAMPS: [(&str, i64); 7] = [
    ("2000-01-01 00:00:00", 0),
    ("2000-01-01 00:00:00.5", 500_000),
    ("1999-12-31 23:59:59.999999", -1),
    ("2024-01-15 10:30:45", 758_629_845_000_000),
    ("2024-01-15 10:30:45.123456", 758_629_845_123_456),
    ("0001-12-31 23:59:59.999999 BC", -63_082_281_600_000_001),
    ("4714-11-24 00:00:00 BC", -211_813_488_000_000_000),
];

fn pg_days(date: &CalendarDate) -> i64 {
    unix_days(date) - PG_EPOCH_UNIX_DAYS
}

#[test]
fn date_server_text() {
    for (text, expected) in SERVER_DATES
        .into_iter()
        .chain([("10000-01-01", 2_921_940), ("5874897-12-31", 2_145_031_948)])
    {
        assert_eq!(
            pg_days(&parse_date(text.as_bytes()).unwrap()),
            i64::from(expected),
            "{text}"
        );
    }
}

#[test]
fn date_leap_days() {
    for text in ["2024-02-29", "2000-02-29", "0001-02-29 BC", "0005-02-29 BC"] {
        parse_date(text.as_bytes()).unwrap();
    }
    for text in ["2023-02-29", "1900-02-29", "0004-02-29 BC", "0101-02-29 BC"] {
        assert!(
            matches!(
                parse_date(text.as_bytes()),
                Err(ConversionReason::Malformed("invalid date"))
            ),
            "{text}"
        );
    }
}

#[test]
fn date_malformed() {
    for bytes in [
        &b""[..],
        b" BC",
        b"BC",
        b"024-01-15",
        b"20245678-01-15",
        b"0000-01-01",
        b"0000-01-01 BC",
        b"2024-00-15",
        b"2024-13-15",
        b"2024-01-00",
        b"2024-01-32",
        b"2024-04-31",
        b"2024-1-15",
        b"2024-01-1",
        b"2024-01-155",
        b"2024/01/15",
        b"01/15/2024",
        b"15.01.2024",
        b"-2024-01-15",
        b"2024-01-15 ",
        b"2024-01-15BC",
        b"2024-01-15 bc",
        b"2024-01-15 AD",
        b"2024-01-15 BC BC",
        b"2024-01-15 00:00:00",
        b"2024-01-15\xff",
        b"\xff024-01-15",
        b"Infinity",
    ] {
        assert!(
            matches!(
                parse_date(bytes),
                Err(ConversionReason::Malformed("invalid date"))
            ),
            "{}",
            bytes.escape_ascii()
        );
    }
}

#[test]
fn timestamp_server_text() {
    for (text, usecs) in SERVER_PLAIN_TIMESTAMPS {
        let (date, time_of_day) = parse_timestamp(text.as_bytes()).unwrap();
        let seconds = pg_days(&date) * SECS_PER_DAY
            + i64::from(time_of_day.hour) * 3600
            + i64::from(time_of_day.minute) * 60
            + i64::from(time_of_day.second);
        assert_eq!(
            seconds * USECS_PER_SEC + i64::from(time_of_day.microsecond),
            usecs,
            "{text}"
        );
    }
}

#[test]
fn timestamp_malformed() {
    for text in [
        "",
        "2024-01-15",
        "2024-01-15 BC",
        "2024-01-15 ",
        "2024-01-15T10:30:45",
        "2024-01-15  10:30:45",
        "2024-01-15 10:30",
        "2024-01-15 10:30:45.",
        "2024-01-15 10:30:45.1234567",
        "2024-01-15 10:30:45+00",
        "2024-01-15 10:30:45+00 BC",
        "2024-01-15 10:30:45BC",
        "2024-01-15 BC 10:30:45",
        "2024-01-15 24:00:00",
        "2024-01-15 10:60:00",
        "2024-01-15 10:30:60",
        "2023-02-29 10:30:45",
        "Mon Jan 15 10:30:45 2024",
    ] {
        assert!(
            matches!(
                parse_timestamp(text.as_bytes()),
                Err(ConversionReason::Malformed("invalid timestamp"))
            ),
            "{text}"
        );
    }
}

#[test]
fn date_and_timestamp_infinity() {
    for bytes in [&b"infinity"[..], b"-infinity"] {
        assert!(matches!(
            parse_date(bytes),
            Err(ConversionReason::OutOfRange("infinite date"))
        ));
        assert!(matches!(
            parse_timestamp(bytes),
            Err(ConversionReason::OutOfRange("infinite timestamp"))
        ));
    }
}
