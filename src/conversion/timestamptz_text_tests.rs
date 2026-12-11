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
        "2024567-01-15 10:30:45+00",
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
                Err(reason) if reason.to_string() == "timestamptz text is not in the DateStyle ISO format"
            ),
            "{text}"
        );
    }
}

#[test]
fn out_of_range() {
    for text in ["infinity", "-infinity", "999999-01-01 00:00:00+00"] {
        assert!(
            matches!(
                parse_timestamptz_usecs(text.as_bytes()),
                Err(ConversionReason::OutOfRange(_))
            ),
            "{text}"
        );
    }
}
