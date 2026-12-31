use core::any::type_name;
use core::fmt::Debug;
use core::ops::RangeInclusive;

use super::*;
use crate::conversion::std_time::{INTERVAL_TEXT_UNSUPPORTED, Interval};
use crate::conversion::time_of_day_util::{TIME_IS_24, TIME_PAST_24, parse_time};
use crate::conversion::{ConnContext, FromWireValue, ToWireValue};
use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

// ─── Server Text Grammar ────────────────────────────────────────────────────

pub(in crate::conversion) const USECS_PER_DAY: i64 = SECS_PER_DAY * USECS_PER_SEC;

const DATES: [(&str, &str, i32); 11] = [
    ("4714-11-24", " BC", -2_451_545),
    ("0044-03-15", " BC", -746_117),
    ("0005-02-29", " BC", -731_887),
    ("0001-12-31", " BC", -730_120),
    ("0001-01-01", "", -730_119),
    ("1999-12-31", "", -1),
    ("2000-01-01", "", 0),
    ("2000-02-29", "", 59),
    ("9999-12-31", "", 2_921_939),
    ("10000-01-01", "", 2_921_940),
    ("294276-12-31", "", 106_751_982),
];

const DATES_PAST_TIMESTAMP_RANGE: [(&str, i32); 3] = [
    ("999999-12-31", 364_512_014),
    ("1000000-01-01", 364_512_015),
    ("5874897-12-31", 2_145_031_948),
];

const TIMES: [(&str, i64); 10] = [
    ("00:00:00", 0),
    ("00:00:00.000001", 1),
    ("12:34:56", 45_296_000_000),
    ("12:34:56.1", 45_296_100_000),
    ("12:34:56.12", 45_296_120_000),
    ("12:34:56.123", 45_296_123_000),
    ("12:34:56.1234", 45_296_123_400),
    ("12:34:56.12345", 45_296_123_450),
    ("12:34:56.123456", 45_296_123_456),
    ("23:59:59.999999", USECS_PER_DAY - 1),
];

const UTC_OFFSETS: [(&str, i64); 10] = [
    ("+00", 0),
    ("+09", 32_400),
    ("-05", -18_000),
    ("+05:30", 19_800),
    ("-03:30", -12_600),
    ("+08:27:52", 30_472),
    ("-04:56:02", -17_762),
    ("+15:59:59", 57_599),
    ("+167", 601_200),
    ("-100:30", -361_800),
];

const INFINITIES: [&str; 2] = ["infinity", "-infinity"];

pub(in crate::conversion) fn server_dates() -> impl Iterator<Item = (String, i32)> {
    DATES
        .into_iter()
        .map(|(date, era, pg_days)| (format!("{date}{era}"), pg_days))
        .chain(DATES_PAST_TIMESTAMP_RANGE.map(|(date, pg_days)| (date.to_owned(), pg_days)))
}

pub(in crate::conversion) fn server_times() -> impl Iterator<Item = (String, i64)> {
    TIMES
        .into_iter()
        .map(|(time, usecs)| (time.to_owned(), usecs))
}

pub(in crate::conversion) fn server_timestamps() -> impl Iterator<Item = (String, i64)> {
    DATES.into_iter().flat_map(|(date, era, pg_days)| {
        TIMES.into_iter().map(move |(time, usecs)| {
            (
                format!("{date} {time}{era}"),
                i64::from(pg_days) * USECS_PER_DAY + usecs,
            )
        })
    })
}

pub(in crate::conversion) fn server_timestamptzs() -> impl Iterator<Item = (String, i64)> {
    DATES.into_iter().flat_map(|(date, era, pg_days)| {
        TIMES.into_iter().flat_map(move |(time, usecs)| {
            UTC_OFFSETS.into_iter().map(move |(utc_offset, seconds)| {
                (
                    format!("{date} {time}{utc_offset}{era}"),
                    i64::from(pg_days) * USECS_PER_DAY + usecs - seconds * USECS_PER_SEC,
                )
            })
        })
    })
}

// ─── Type Conversions ───────────────────────────────────────────────────────

pub(in crate::conversion) trait WireValue:
    for<'a> FromWireValue<'a> + ToWireValue + Debug
{
}

impl<T: for<'a> FromWireValue<'a> + ToWireValue + Debug> WireValue for T {}

fn server_values(oid: Oid) -> Vec<(String, i64)> {
    match oid {
        oid::DATE => server_dates()
            .map(|(text, pg_days)| (text, i64::from(pg_days)))
            .collect(),
        oid::TIME => server_times()
            .chain([("24:00:00".to_owned(), USECS_PER_DAY)])
            .collect(),
        oid::TIMESTAMP => server_timestamps().collect(),
        _ => server_timestamptzs().collect(),
    }
}

fn binary(oid: Oid, pg_value: i64) -> Vec<u8> {
    match oid {
        oid::DATE => i32::try_from(pg_value).unwrap().to_be_bytes().to_vec(),
        _ => pg_value.to_be_bytes().to_vec(),
    }
}

fn length_prefixed(binary: &[u8]) -> Vec<u8> {
    [&(binary.len() as i32).to_be_bytes()[..], binary].concat()
}

pub(in crate::conversion) fn encoded<T: ToWireValue>(value: &T, target_oid: Oid) -> Vec<u8> {
    let mut buf = Vec::new();
    value
        .encode(target_oid, &mut buf, &ConnContext::default())
        .unwrap();
    buf
}

fn encode_error<T: ToWireValue>(value: &T, target_oid: Oid) -> ValueEncodeError {
    let mut buf = vec![0xAA];
    let error = value
        .encode(target_oid, &mut buf, &ConnContext::default())
        .unwrap_err();
    assert_eq!(buf, [0xAA]);
    error
}

fn assert_out_of_range<T: Debug>(result: Result<T, ValueDecodeError>, input: &dyn Debug) {
    assert!(
        matches!(
            &result,
            Err(ValueDecodeError { reason: ConversionReason::OutOfRange(message), .. })
                if !message.starts_with("infinite")
        ),
        "{input:?}: {result:?}"
    );
}

pub(in crate::conversion) fn assert_converts_server_values<T: WireValue + PartialEq>(
    oid: Oid,
    representable: RangeInclusive<i64>,
) {
    let context = ConnContext::default();
    for (text, pg_value) in server_values(oid) {
        let binary = binary(oid, pg_value);
        let from_text = T::from_text(oid, text.as_bytes(), &context);
        let from_unescaped_text = T::from_unescaped_text(oid, text.as_bytes(), &context);
        let from_binary = T::from_binary(oid, &binary, &context);
        if representable.contains(&pg_value) {
            let value = from_binary.unwrap();
            assert_eq!(from_text.unwrap(), value, "{text}");
            assert_eq!(from_unescaped_text.unwrap(), value, "{text}");
            assert_eq!(encoded(&value, oid), length_prefixed(&binary), "{text}");
        } else {
            for result in [from_text, from_unescaped_text, from_binary] {
                assert_out_of_range(result, &text);
            }
        }
    }
}

pub(in crate::conversion) fn assert_converts_binary_up_to_the_limits<T: WireValue>(
    oid: Oid,
    representable: RangeInclusive<i64>,
) {
    let context = ConnContext::default();
    let (min, max) = representable.into_inner();
    for pg_value in [min, max] {
        let binary = binary(oid, pg_value);
        let value = T::from_binary(oid, &binary, &context).unwrap();
        assert_eq!(encoded(&value, oid), length_prefixed(&binary), "{value:?}");
    }
    for pg_value in [min - 1, max + 1] {
        let result = T::from_binary(oid, &binary(oid, pg_value), &context);
        assert!(
            matches!(
                &result,
                Err(ValueDecodeError {
                    reason: ConversionReason::OutOfRange(_),
                    ..
                })
            ),
            "{pg_value}: {result:?}"
        );
    }
}

pub(in crate::conversion) fn assert_rejects_infinity<T: WireValue>(oid: Oid) {
    let context = ConnContext::default();
    let (min, max) = match oid {
        oid::DATE => (i64::from(i32::MIN), i64::from(i32::MAX)),
        _ => (i64::MIN, i64::MAX),
    };
    for (text, pg_value) in [("infinity", max), ("-infinity", min)] {
        for result in [
            T::from_text(oid, text.as_bytes(), &context),
            T::from_binary(oid, &binary(oid, pg_value), &context),
        ] {
            assert!(
                matches!(
                    &result,
                    Err(ValueDecodeError { reason: ConversionReason::OutOfRange(message), .. })
                        if message.starts_with("infinite")
                ),
                "{text}: {result:?}"
            );
        }
    }
}

pub(in crate::conversion) fn assert_encodes_out_of_range<T: ToWireValue + Debug>(
    value: &T,
    oid: Oid,
) {
    let error = encode_error(value, oid);
    assert!(
        matches!(error.reason, ConversionReason::OutOfRange(_)),
        "{value:?}: {error}"
    );
}

pub(in crate::conversion) fn assert_encodes_unless_out_of_range<T: ToWireValue + Debug>(
    value: &T,
    oid: Oid,
    pg_usecs: i128,
) {
    match i64::try_from(pg_usecs) {
        Ok(pg_usecs) if !matches!(pg_usecs, i64::MIN | i64::MAX) => assert_eq!(
            encoded(value, oid),
            length_prefixed(&pg_usecs.to_be_bytes()),
            "{value:?}"
        ),
        _ => assert_encodes_out_of_range(value, oid),
    }
}

pub(in crate::conversion) fn assert_precision_loss<T: ToWireValue + Debug>(oid: Oid, values: &[T]) {
    for value in values {
        let error = encode_error(value, oid);
        assert!(
            matches!(error.reason, ConversionReason::PrecisionLoss(_)),
            "{value:?}: {error}"
        );
    }
}

pub(in crate::conversion) fn assert_rejects_other_types_and_lengths<T: WireValue + Clone>(
    oid: Oid,
    values: &[T],
) {
    let context = ConnContext::default();
    assert_eq!(T::natural_oid(&context), Some(oid));
    let binary_length = encoded(&values[0], oid).len() - 4;
    for length in (0..=17).filter(|&length| length != binary_length) {
        let result = T::from_binary(oid, &vec![0; length], &context);
        assert!(
            matches!(
                &result,
                Err(ValueDecodeError {
                    reason: ConversionReason::Malformed(_),
                    ..
                })
            ),
            "{length}: {result:?}"
        );
    }
    for other_oid in [
        oid::DATE,
        oid::TIME,
        oid::TIMETZ,
        oid::TIMESTAMP,
        oid::TIMESTAMPTZ,
        oid::INTERVAL,
        oid::INT8,
        oid::TEXT,
    ]
    .into_iter()
    .filter(|&other_oid| other_oid != oid)
    {
        for input in [
            &b""[..],
            b"\xff\xfe",
            b"infinity",
            b"12:34:56",
            b"2024-01-15",
            b"2024-01-15 10:30:45",
            b"2024-01-15 10:30:45+00",
            &[0; 4],
            &[0; 8],
            &[0; 16],
        ] {
            for result in [
                T::from_text(other_oid, input, &context),
                T::from_unescaped_text(other_oid, input, &context),
                T::from_binary(other_oid, input, &context),
            ] {
                let error = result.unwrap_err();
                assert!(
                    matches!(
                        error.reason,
                        ConversionReason::TypeMismatch("type mismatch")
                    ),
                    "{other_oid} {input:?}: {error}"
                );
                assert_eq!((error.oid, error.rust_type), (other_oid, type_name::<T>()));
            }
        }
        for value in values {
            for error in [
                encode_error(value, other_oid),
                encode_error(&Some(value.clone()), other_oid),
            ] {
                assert!(
                    matches!(
                        error.reason,
                        ConversionReason::TypeMismatch("type mismatch")
                    ),
                    "{other_oid} {value:?}: {error}"
                );
                assert_eq!(
                    (error.target_oid, error.rust_type),
                    (other_oid, type_name::<T>())
                );
            }
        }
    }
}

// ─── Interval Conversions ───────────────────────────────────────────────────

pub(in crate::conversion) const JIFF_SPAN_LIMITS: Interval = Interval {
    months: 239_976,
    days: 7_304_484,
    microseconds: 631_107_417_600_000_000,
};

const INTERVAL_LIMITS: [Interval; 4] = [
    Interval {
        months: 1,
        days: 1,
        microseconds: 1,
    },
    JIFF_SPAN_LIMITS,
    Interval {
        months: JIFF_SPAN_LIMITS.months + 1,
        days: JIFF_SPAN_LIMITS.days + 1,
        microseconds: JIFF_SPAN_LIMITS.microseconds + 1,
    },
    Interval {
        months: i32::MAX,
        days: i32::MAX,
        microseconds: i64::MAX,
    },
];

fn intervals() -> impl Iterator<Item = Interval> {
    let with_negative = |limits: [i64; 4]| {
        limits
            .into_iter()
            .flat_map(|limit| [limit, -limit])
            .chain([0])
    };
    let months = INTERVAL_LIMITS.map(|limit| i64::from(limit.months));
    let days = INTERVAL_LIMITS.map(|limit| i64::from(limit.days));
    let microseconds = INTERVAL_LIMITS.map(|limit| limit.microseconds);
    with_negative(months)
        .chain([i64::from(i32::MIN)])
        .flat_map(move |months| {
            with_negative(days)
                .chain([i64::from(i32::MIN)])
                .flat_map(move |days| {
                    with_negative(microseconds)
                        .chain([i64::MIN])
                        .map(move |microseconds| Interval {
                            months: months as i32,
                            days: days as i32,
                            microseconds,
                        })
                })
        })
}

pub(in crate::conversion) fn assert_converts_intervals<T: WireValue, Key: PartialEq + Debug>(
    key: impl Fn(T) -> Key,
    expected: impl Fn(Interval) -> Option<T>,
) {
    let context = ConnContext::default();
    for interval in intervals() {
        let binary = [
            &interval.microseconds.to_be_bytes()[..],
            &interval.days.to_be_bytes(),
            &interval.months.to_be_bytes(),
        ]
        .concat();
        let result = T::from_binary(oid::INTERVAL, &binary, &context);
        match expected(interval) {
            Some(expected) => {
                assert_eq!(
                    encoded(&expected, oid::INTERVAL),
                    length_prefixed(&binary),
                    "{interval:?}"
                );
                assert_eq!(key(result.unwrap()), key(expected), "{interval:?}");
            }
            None => assert_out_of_range(result, &interval),
        }
    }
    for text in ["00:00:00", "1 year 2 mons 3 days 04:05:06.789", "infinity"] {
        for result in [
            T::from_text(oid::INTERVAL, text.as_bytes(), &context),
            T::from_unescaped_text(oid::INTERVAL, text.as_bytes(), &context),
        ] {
            assert!(
                matches!(
                    &result,
                    Err(ValueDecodeError {
                        reason: ConversionReason::TypeMismatch(INTERVAL_TEXT_UNSUPPORTED),
                        ..
                    })
                ),
                "{text}: {result:?}"
            );
        }
    }
}

// ─── Accepted Text ──────────────────────────────────────────────────────────

fn pg_days(date: &CalendarDate) -> i64 {
    unix_days(date) - PG_EPOCH_UNIX_DAYS
}

fn usecs_of_day(time_of_day: &TimeOfDay) -> i64 {
    (i64::from(time_of_day.hour) * 3600
        + i64::from(time_of_day.minute) * 60
        + i64::from(time_of_day.second))
        * USECS_PER_SEC
        + i64::from(time_of_day.microsecond)
}

#[test]
fn accepts_every_date_form() {
    for (text, expected) in server_dates() {
        let date = parse_date(text.as_bytes()).unwrap();
        assert_eq!(pg_days(&date), i64::from(expected), "{text}");
    }
}

#[test]
fn accepts_every_time_form() {
    for (text, expected) in server_times() {
        let time_of_day = parse_time(text.as_bytes()).unwrap();
        assert_eq!(usecs_of_day(&time_of_day), expected, "{text}");
    }
}

#[test]
fn accepts_every_timestamp_form() {
    for (text, expected) in server_timestamps() {
        let (date, time_of_day) = parse_timestamp(text.as_bytes()).unwrap();
        assert_eq!(
            pg_days(&date) * USECS_PER_DAY + usecs_of_day(&time_of_day),
            expected,
            "{text}"
        );
    }
}

#[test]
fn accepts_every_timestamptz_form() {
    for (text, expected) in server_timestamptzs() {
        assert_eq!(
            parse_timestamptz_usecs(text.as_bytes()).unwrap(),
            expected,
            "{text}"
        );
    }
}

// ─── Field Ranges ───────────────────────────────────────────────────────────

#[test]
fn accepts_exactly_the_days_of_the_calendar() {
    for (years, first_pg_day, last_pg_day) in
        [(-7..=8, -733_041, -727_198), (1896..=2104, -37_985, 38_350)]
    {
        let mut next_pg_day = first_pg_day;
        for year in years {
            let (era_year, era) = if year > 0 {
                (year, "")
            } else {
                (1 - year, " BC")
            };
            for month in 0..=99 {
                for day in 0..=99 {
                    let text = format!("{era_year:04}-{month:02}-{day:02}{era}");
                    if let Ok(date) = parse_date(text.as_bytes()) {
                        assert_eq!(
                            (date.year, date.month, date.day, pg_days(&date)),
                            (year, month, day, next_pg_day),
                            "{text}"
                        );
                        next_pg_day += 1;
                    }
                }
            }
        }
        assert_eq!(next_pg_day - 1, last_pg_day);
    }
}

#[test]
fn accepts_exactly_the_hours_minutes_and_seconds_in_range() {
    for value in 0..=99 {
        let hour = format!("{value:02}:00:00");
        assert_eq!(
            parse_time(hour.as_bytes())
                .map(|time_of_day| time_of_day.hour)
                .map_err(|reason| reason.to_string()),
            match value {
                0..24 => Ok(value),
                24 => Err(TIME_IS_24.to_owned()),
                _ => Err(TIME_PAST_24.to_owned()),
            },
            "{hour}"
        );
        assert_eq!(
            parse_timestamp(format!("2000-01-01 {hour}").as_bytes()).is_ok(),
            value < 24,
            "{hour}"
        );
        for text in [
            format!("2000-01-01 00:{value:02}:00+00"),
            format!("2000-01-01 00:00:{value:02}+00"),
            format!("2000-01-01 00:00:00+00:{value:02}:01"),
        ] {
            assert_eq!(
                parse_timestamptz_usecs(text.as_bytes()).is_ok(),
                value < 60,
                "{text}"
            );
        }
    }
}

#[test]
fn accepts_utc_offsets_only_without_redundant_zeros() {
    let is_accepted = |utc_offset: &str| {
        parse_timestamptz_usecs(format!("2000-01-01 00:00:00{utc_offset}").as_bytes()).is_ok()
    };
    for value in 0..=999 {
        for (utc_offset, expected) in [
            (format!("+{value:02}"), true),
            (format!("-{value:02}"), value != 0),
            (format!("+{value:03}"), value >= 100),
            (format!("+00:{value:02}"), (1..60).contains(&value)),
            (format!("-00:{value:02}"), (1..60).contains(&value)),
            (format!("+00:00:{value:02}"), (1..60).contains(&value)),
            (format!("-00:00:{value:02}"), (1..60).contains(&value)),
        ] {
            assert_eq!(is_accepted(&utc_offset), expected, "{utc_offset}");
        }
    }
    for utc_offset in ["", "+", "+9", "+1000", "+0900", "+08:27:00", "+100:00"] {
        assert!(!is_accepted(utc_offset), "{utc_offset}");
    }
}

#[test]
fn rejects_fractions_with_trailing_zeros() {
    for fraction in ["0", "10", "120", "1230", "12340", "123450", "000000"] {
        let time = format!("12:34:56.{fraction}");
        assert_malformed(GRAMMARS[1].parse_error, time.as_bytes());
        let timestamp = format!("2000-01-01 {time}");
        assert_malformed(GRAMMARS[2].parse_error, timestamp.as_bytes());
    }
}

#[test]
fn rejects_times_past_24_00_00() {
    for text in ["24:00:00.000001", "24:00:01", "24:01:00"] {
        assert!(
            matches!(
                parse_time(text.as_bytes()),
                Err(ConversionReason::OutOfRange(TIME_PAST_24))
            ),
            "{text}"
        );
    }
}

#[test]
fn rejects_years_outside_the_grammar() {
    for text in [
        "", "0", "044", "0000", "0000000", "00044", "02024", "0010000", "20000000",
    ] {
        for era in ["", " BC"] {
            let text = format!("{text}-01-01{era}");
            assert!(parse_date(text.as_bytes()).is_err(), "{text}");
        }
    }
}

#[test]
fn rejects_timestamptz_past_i64_microseconds() {
    for text in ["294277-01-10 00:00:00+00", "5874897-12-31 00:00:00+00"] {
        assert!(
            matches!(
                parse_timestamptz_usecs(text.as_bytes()),
                Err(ConversionReason::OutOfRange("timestamp overflow"))
            ),
            "{text}"
        );
    }
}

// ─── Corrupted Text ─────────────────────────────────────────────────────────

type ParseError = fn(&[u8]) -> Option<ConversionReason>;

struct Grammar {
    parse_error: ParseError,
    longest: &'static str,
    accepted_prefixes: &'static [&'static str],
}

const GRAMMARS: [Grammar; 4] = [
    Grammar {
        parse_error: |bytes| parse_date(bytes).err(),
        longest: "0044-03-15 BC",
        accepted_prefixes: &["0044-03-15"],
    },
    Grammar {
        parse_error: |bytes| parse_time(bytes).err(),
        longest: "12:34:56.123456",
        accepted_prefixes: &[
            "12:34:56",
            "12:34:56.1",
            "12:34:56.12",
            "12:34:56.123",
            "12:34:56.1234",
            "12:34:56.12345",
        ],
    },
    Grammar {
        parse_error: |bytes| parse_timestamp(bytes).err(),
        longest: "0044-03-15 12:34:56.123456 BC",
        accepted_prefixes: &[
            "0044-03-15 12:34:56",
            "0044-03-15 12:34:56.1",
            "0044-03-15 12:34:56.12",
            "0044-03-15 12:34:56.123",
            "0044-03-15 12:34:56.1234",
            "0044-03-15 12:34:56.12345",
            "0044-03-15 12:34:56.123456",
        ],
    },
    Grammar {
        parse_error: |bytes| parse_timestamptz_usecs(bytes).err(),
        longest: "0044-03-15 12:34:56.123456+08:27:52 BC",
        accepted_prefixes: &[
            "0044-03-15 12:34:56.123456+08",
            "0044-03-15 12:34:56.123456+08:27",
            "0044-03-15 12:34:56.123456+08:27:52",
        ],
    },
];

fn assert_malformed(parse_error: ParseError, bytes: &[u8]) {
    let error = parse_error(bytes);
    assert!(
        matches!(error, Some(ConversionReason::Malformed(_))),
        "{}: {error:?}",
        bytes.escape_ascii()
    );
}

#[test]
fn rejects_truncated_text() {
    for grammar in GRAMMARS {
        let accepted: Vec<&str> = (0..grammar.longest.len())
            .map(|len| &grammar.longest[..len])
            .filter(|prefix| (grammar.parse_error)(prefix.as_bytes()).is_none())
            .collect();
        assert_eq!(accepted, grammar.accepted_prefixes);
        for start in 1..grammar.longest.len() {
            assert_malformed(grammar.parse_error, &grammar.longest.as_bytes()[start..]);
        }
    }
}

#[test]
fn rejects_a_wrong_byte_at_any_position() {
    for grammar in GRAMMARS {
        for position in 0..grammar.longest.len() {
            for byte in *b"\0 /:x\xff" {
                let mut bytes = grammar.longest.as_bytes().to_vec();
                if core::mem::replace(&mut bytes[position], byte) != byte {
                    assert_malformed(grammar.parse_error, &bytes);
                }
            }
        }
    }
}

#[test]
fn rejects_an_extra_byte_at_any_position() {
    for grammar in GRAMMARS {
        for text in grammar.accepted_prefixes.iter().chain([&grammar.longest]) {
            for position in 0..=text.len() {
                for byte in *b"\0 -x\xff" {
                    let mut bytes = text.as_bytes().to_vec();
                    bytes.insert(position, byte);
                    assert_malformed(grammar.parse_error, &bytes);
                }
            }
        }
        for position in 0..=grammar.longest.len() {
            let mut bytes = grammar.longest.as_bytes().to_vec();
            bytes.insert(position, b'0');
            assert_malformed(grammar.parse_error, &bytes);
        }
    }
}

#[test]
fn rejects_other_date_styles() {
    for (parse_error, texts) in [
        (
            GRAMMARS[0].parse_error,
            ["03/15/2024", "15.03.2024", "03-15-2024"],
        ),
        (
            GRAMMARS[2].parse_error,
            [
                "03/15/2024 12:34:56",
                "15.03.2024 12:34:56",
                "Fri Mar 15 12:34:56 2024",
            ],
        ),
        (
            GRAMMARS[3].parse_error,
            [
                "03/15/2024 12:34:56 KST",
                "15.03.2024 12:34:56 KST",
                "Fri Mar 15 12:34:56 2024 KST",
            ],
        ),
    ] {
        for text in texts {
            assert_malformed(parse_error, text.as_bytes());
        }
    }
}

#[test]
fn infinity_is_out_of_range() {
    for infinity in INFINITIES {
        for grammar in [&GRAMMARS[0], &GRAMMARS[2], &GRAMMARS[3]] {
            let error = (grammar.parse_error)(infinity.as_bytes());
            assert!(
                matches!(error, Some(ConversionReason::OutOfRange(_))),
                "{infinity}: {error:?}"
            );
            assert_malformed(grammar.parse_error, format!("{infinity} BC").as_bytes());
        }
        assert_malformed(GRAMMARS[1].parse_error, infinity.as_bytes());
    }
}
