use super::*;
use crate::conversion::numeric_util::tests::numeric_texts_up_to_40_integer_and_40_fraction_digits;
use crate::conversion::numeric_util::{
    NUMERIC_NAN, NUMERIC_NEG, NUMERIC_NINF, NUMERIC_PINF, NUMERIC_POS, encode_numeric_text,
    numeric_to_string,
};

const INTEGER_DIGITS_MAX: i64 = (i16::MAX as i64 + 1) * 4;
const DSCALE_MAX: i64 = 0x3FFF;

fn numeric(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&(digits.len() as u16).to_be_bytes());
    buf.extend_from_slice(&weight.to_be_bytes());
    buf.extend_from_slice(&sign.to_be_bytes());
    buf.extend_from_slice(&dscale.to_be_bytes());
    for digit in digits {
        buf.extend_from_slice(&digit.to_be_bytes());
    }
    buf
}

fn decoded(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> BigDecimal {
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(weight, sign, dscale, digits),
        &ConnContext::default(),
    )
    .unwrap()
}

fn unscaled_and_scale(decimal: &BigDecimal) -> (String, i64) {
    let (unscaled, scale) = decimal.as_bigint_and_exponent();
    (unscaled.to_string(), scale)
}

fn encoded(decimal: &BigDecimal) -> Vec<u8> {
    let mut buf = Vec::new();
    decimal
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf[..4], ((buf.len() - 4) as i32).to_be_bytes());
    buf.split_off(4)
}

fn encoded_numeric_string(decimal: &BigDecimal) -> String {
    let mut buf = Vec::new();
    decimal
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf[..4], ((buf.len() - 4) as i32).to_be_bytes());
    numeric_to_string(&buf[4..]).unwrap()
}

#[test]
fn text_decode() {
    let decimal =
        BigDecimal::from_text(oid::NUMERIC, b"-123.450", &ConnContext::default()).unwrap();
    assert_eq!(unscaled_and_scale(&decimal), ("-123450".to_string(), 3));
}

#[test]
fn text_decode_beyond_rust_decimal_range() {
    let text = "123456789012345678901234567890123456789012345678901234567890.0123456789";
    let decimal =
        BigDecimal::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()).unwrap();
    assert_eq!(decimal.to_plain_string(), text);
}

#[test]
fn text_decode_special_values() {
    for text in ["NaN", "Infinity", "-Infinity"] {
        BigDecimal::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()).unwrap_err();
    }
}

#[test]
fn text_decode_wrong_oid() {
    BigDecimal::from_text(oid::INT4, b"1", &ConnContext::default()).unwrap_err();
}

#[test]
fn binary_decode_zero() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 0, &[])),
        ("0".to_string(), 0)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 2, &[])),
        ("0".to_string(), 2)
    );
}

#[test]
fn binary_decode_integer() {
    assert_eq!(
        unscaled_and_scale(&decoded(1, NUMERIC_POS, 0, &[1, 2345])),
        ("12345".to_string(), 0)
    );
}

#[test]
fn binary_decode_integer_with_omitted_trailing_digits() {
    assert_eq!(
        unscaled_and_scale(&decoded(2, NUMERIC_POS, 0, &[1])),
        ("100000000".to_string(), 0)
    );
}

#[test]
fn binary_decode_fraction_matches_dscale() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_NEG, 2, &[123, 4500])),
        ("-12345".to_string(), 2)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 6, &[1, 5000])),
        ("1500000".to_string(), 6)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(-2, NUMERIC_POS, 8, &[1])),
        ("1".to_string(), 8)
    );
}

#[test]
fn binary_decode_keeps_digits_beyond_dscale() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 1, &[1, 2340])),
        ("1234".to_string(), 3)
    );
}

#[test]
fn binary_decode_matches_text_decode() {
    let binary = decoded(
        4,
        NUMERIC_POS,
        10,
        &[1234, 5678, 9012, 3456, 7890, 123, 4567, 8900],
    );
    let text = BigDecimal::from_text(
        oid::NUMERIC,
        b"12345678901234567890.0123456789",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(unscaled_and_scale(&binary), unscaled_and_scale(&text));
}

#[test]
fn binary_decode_special_values() {
    for sign in [NUMERIC_NAN, NUMERIC_PINF, NUMERIC_NINF, 0x8000] {
        BigDecimal::from_binary(
            oid::NUMERIC,
            &numeric(0, sign, 0, &[]),
            &ConnContext::default(),
        )
        .unwrap_err();
    }
}

#[test]
fn binary_decode_invalid_input() {
    BigDecimal::from_binary(oid::NUMERIC, &[0; 7], &ConnContext::default()).unwrap_err();
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(0, NUMERIC_POS, 0, &[1])[..9],
        &ConnContext::default(),
    )
    .unwrap_err();
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(0, NUMERIC_POS, 0, &[10000]),
        &ConnContext::default(),
    )
    .unwrap_err();
    BigDecimal::from_binary(
        oid::INT4,
        &numeric(0, NUMERIC_POS, 0, &[1]),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn encode() {
    assert_eq!(
        encoded_numeric_string(&"12345.6789".parse().unwrap()),
        "12345.6789"
    );
    assert_eq!(encoded_numeric_string(&"-0.50".parse().unwrap()), "-0.50");
    assert_eq!(encoded_numeric_string(&BigDecimal::from(0)), "0");
}

#[test]
fn encode_zero_keeps_scale() {
    let cases = [
        (0, "0"),
        (1, "0.0"),
        (2, "0.00"),
        (30, "0.000000000000000000000000000000"),
        (-3, "0"),
        (i64::MIN, "0"),
    ];
    for (scale, expected) in cases {
        let zero = BigDecimal::new(BigInt::from(0), scale);
        assert_eq!(encoded_numeric_string(&zero), expected);
    }

    for scale in [0, 1, 2, 30, 16383] {
        let zero = BigDecimal::new(BigInt::from(0), scale);
        let mut buf = Vec::new();
        zero.encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap();
        assert_eq!(buf[4..], numeric(0, NUMERIC_POS, scale as u16, &[]));
        let decoded =
            BigDecimal::from_binary(oid::NUMERIC, &buf[4..], &ConnContext::default()).unwrap();
        assert_eq!(unscaled_and_scale(&decoded), ("0".to_string(), scale));
    }

    for scale in [DSCALE_MAX + 1, i64::from(u16::MAX) + 1, i64::MAX] {
        let mut buf = vec![0xAA];
        let error = BigDecimal::new(BigInt::from(0), scale)
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap_err();
        assert!(matches!(
            error.reason,
            ConversionReason::OutOfRange("value overflows numeric format")
        ));
        assert_eq!(buf, [0xAA]);
    }
}

#[test]
fn encode_wrong_oid() {
    let mut buf = Vec::new();
    BigDecimal::from(1)
        .encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap_err();
}

#[test]
fn natural_oid() {
    assert_eq!(
        BigDecimal::natural_oid(&ConnContext::default()),
        Some(oid::NUMERIC)
    );
}

#[test]
fn text_decode_invalid_input() {
    for text in [&b""[..], b"-", b"abc", b"1.2.3", b" 1", b"1 ", b"\xFF"] {
        assert!(
            BigDecimal::from_text(oid::NUMERIC, text, &ConnContext::default()).is_err(),
            "accepted {:?}",
            text
        );
    }
}

#[test]
fn binary_decode_digit_group_boundaries() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 4, &[9999, 9999])),
        ("99999999".to_string(), 4)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(2, NUMERIC_POS, 0, &[1, 0, 1])),
        ("100000001".to_string(), 0)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(1, NUMERIC_POS, 2, &[1])),
        ("1000000".to_string(), 2)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(-1, NUMERIC_POS, 5, &[1, 2000])),
        ("12".to_string(), 5)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 4, &[0, 1])),
        ("1".to_string(), 4)
    );
}

#[test]
fn binary_decode_negative_zero() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_NEG, 2, &[])),
        ("0".to_string(), 2)
    );
}

#[test]
fn binary_decode_large_weight_matches_text_decode() {
    let large_text = format!("1{}", "0".repeat(400));
    assert_eq!(
        unscaled_and_scale(&decoded(100, NUMERIC_POS, 0, &[1])),
        unscaled_and_scale(
            &BigDecimal::from_text(oid::NUMERIC, large_text.as_bytes(), &ConnContext::default())
                .unwrap()
        )
    );

    let small_text = format!("-0.{}1", "0".repeat(3999));
    assert_eq!(
        unscaled_and_scale(&decoded(-1000, NUMERIC_NEG, 4000, &[1])),
        unscaled_and_scale(
            &BigDecimal::from_text(oid::NUMERIC, small_text.as_bytes(), &ConnContext::default())
                .unwrap()
        )
    );
}

#[test]
fn binary_decode_extreme_weight() {
    assert_eq!(
        decoded(i16::MAX, NUMERIC_POS, 0, &[1]),
        BigDecimal::new(BigInt::from(1), -4 * i64::from(i16::MAX))
    );
    assert_eq!(
        unscaled_and_scale(&decoded(i16::MIN, NUMERIC_POS, 0, &[1])),
        ("1".to_string(), -4 * i64::from(i16::MIN))
    );
}

#[test]
fn binary_decode_rejects_out_of_range_digit_anywhere() {
    for digits in [[10000, 1], [1, 10000], [u16::MAX, 0]] {
        BigDecimal::from_binary(
            oid::NUMERIC,
            &numeric(1, NUMERIC_POS, 0, &digits),
            &ConnContext::default(),
        )
        .unwrap_err();
    }
}

#[test]
fn binary_decode_truncated_input() {
    BigDecimal::from_binary(oid::NUMERIC, &[], &ConnContext::default()).unwrap_err();
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(1, NUMERIC_POS, 0, &[1, 2])[..10],
        &ConnContext::default(),
    )
    .unwrap_err();
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(1, NUMERIC_POS, 0, &[1, 2])[..11],
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn encode_round_trip_through_binary_decode() {
    for decimal in [
        BigDecimal::new(BigInt::from(1), -3),
        BigDecimal::new(BigInt::from(1), 10),
        BigDecimal::new(BigInt::from(150), 12),
        BigDecimal::new(BigInt::from(-15), 1),
        BigDecimal::new(BigInt::from(-1), 30),
        BigDecimal::new(BigInt::from(1), -30),
    ] {
        let text = encoded_numeric_string(&decimal);
        let decoded =
            BigDecimal::from_binary(oid::NUMERIC, &encoded(&decimal), &ConnContext::default())
                .unwrap();
        assert_eq!(decoded, decimal, "{}", text);
        if decimal.as_bigint_and_exponent().1 >= 0 {
            assert_eq!(
                unscaled_and_scale(&decoded),
                unscaled_and_scale(&decimal),
                "{}",
                text
            );
        }
    }
}

#[test]
fn encode_appends_and_wrong_oid_leaves_buffer_untouched() {
    let mut buf = vec![0xAA];
    for target_oid in [oid::INT8, oid::FLOAT8, oid::TEXT] {
        BigDecimal::from(1)
            .encode(target_oid, &mut buf, &ConnContext::default())
            .unwrap_err();
    }
    assert_eq!(buf, [0xAA]);
    BigDecimal::from(7)
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0xAA, 0, 0, 0, 10, 0, 1, 0, 0, 0, 0, 0, 0, 0, 7]);
}

#[test]
fn binary_decode_ndigits_exceeds_digit_bytes() {
    for ndigits in [0xFFFF_u16, 0x8000] {
        for digits in [&[][..], &[1], &[1; 0x7FFF]] {
            let mut bytes = numeric(0, NUMERIC_POS, 0, digits);
            bytes[..2].copy_from_slice(&ndigits.to_be_bytes());
            let error =
                BigDecimal::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap_err();
            assert!(matches!(
                error,
                ValueDecodeError {
                    oid: oid::NUMERIC,
                    reason: ConversionReason::Malformed(_),
                    ..
                }
            ));
        }
    }
}

#[test]
fn binary_decode_32768_digit_groups() {
    let nines = "9".repeat(0x8000 * 4);
    assert_eq!(
        unscaled_and_scale(&decoded(i16::MAX, NUMERIC_POS, 0, &[9999; 0x8000])),
        (nines.clone(), 0)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(i16::MAX, NUMERIC_NEG, 0, &[9999; 0x8000])),
        (format!("-{nines}"), 0)
    );
}

fn assert_encodes_like_text(decimal: &BigDecimal) {
    let value = encoded(decimal);
    let text = decimal.to_plain_string();
    let mut from_text = Vec::new();
    encode_numeric_text(text.as_bytes(), &mut from_text, None).unwrap();
    assert_eq!(value, from_text[4..], "{text}");
    let decoded = BigDecimal::from_binary(oid::NUMERIC, &value, &ConnContext::default()).unwrap();
    assert_eq!(&decoded, decimal, "{text}");
    let scale = decimal.as_bigint_and_exponent().1;
    if scale >= 0 {
        assert_eq!(decoded.as_bigint_and_exponent().1, scale, "{text}");
    }
}

struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

#[test]
fn encode_exact_bytes() {
    let cases: [(i64, i64, i16, u16, u16, &[u16]); 10] = [
        (123, -5, 1, NUMERIC_POS, 0, &[1230]),
        (-1, -4, 1, NUMERIC_NEG, 0, &[1]),
        (1, -3, 0, NUMERIC_POS, 0, &[1000]),
        (15, 1, 0, NUMERIC_POS, 1, &[1, 5000]),
        (-5, 1, -1, NUMERIC_NEG, 1, &[5000]),
        (1, 4, -1, NUMERIC_POS, 4, &[1]),
        (1, 5, -2, NUMERIC_POS, 5, &[1000]),
        (100, 2, 0, NUMERIC_POS, 2, &[1]),
        (123_456_789, 0, 2, NUMERIC_POS, 0, &[1, 2345, 6789]),
        (100_000_001, 0, 2, NUMERIC_POS, 0, &[1, 0, 1]),
    ];
    for (unscaled, scale, weight, sign, dscale, digits) in cases {
        assert_eq!(
            encoded(&BigDecimal::new(BigInt::from(unscaled), scale)),
            numeric(weight, sign, dscale, digits),
            "{unscaled} {scale}"
        );
    }
}

#[test]
fn encode_negative_scale() {
    for unscaled in [1, -1, 7, 12345, -99_999_999, 10_000] {
        for scale in -12..=0 {
            assert_encodes_like_text(&BigDecimal::new(BigInt::from(unscaled), scale));
        }
    }
    assert_eq!(
        encoded(&BigDecimal::new(BigInt::from(1), 1 - INTEGER_DIGITS_MAX)),
        numeric(i16::MAX, NUMERIC_POS, 0, &[1000])
    );
    assert_eq!(
        encoded(&BigDecimal::new(
            BigInt::from(-9999),
            4 - INTEGER_DIGITS_MAX
        )),
        numeric(i16::MAX, NUMERIC_NEG, 0, &[9999])
    );
}

#[test]
fn encode_long_values() {
    let mut random = Lcg(0xb16);
    for length in [19, 20, 21, 100, 999, 1000, 1001, 1003, 2500] {
        for _ in 0..3 {
            let mut digits: String =
                core::iter::repeat_with(|| char::from(b'0' + random.below(10) as u8))
                    .take(length)
                    .collect();
            digits.replace_range(..1, "7");
            let unscaled: BigInt = digits.parse().unwrap();
            for scale in [
                -50,
                -1,
                0,
                1,
                3,
                4,
                5,
                length as i64 - 1,
                length as i64,
                length as i64 + 7,
            ] {
                assert_encodes_like_text(&BigDecimal::new(unscaled.clone(), scale));
                assert_encodes_like_text(&BigDecimal::new(-unscaled.clone(), scale));
            }
        }
    }
    let with_trailing_zeros: BigInt = format!("1{}", "0".repeat(1200)).parse().unwrap();
    assert_eq!(
        encoded(&BigDecimal::new(with_trailing_zeros.clone(), 0)),
        numeric(300, NUMERIC_POS, 0, &[1])
    );
    assert_eq!(
        encoded(&BigDecimal::new(with_trailing_zeros, 1200)),
        numeric(0, NUMERIC_POS, 1200, &[1])
    );
}

#[test]
fn encode_overflow_leaves_buffer_untouched() {
    for (unscaled, scale) in [
        (1, -INTEGER_DIGITS_MAX),
        (-1, -INTEGER_DIGITS_MAX),
        (10, 1 - INTEGER_DIGITS_MAX),
        (1, i64::MIN),
        (1, i64::MIN + 1),
        (1, DSCALE_MAX + 1),
        (-1, DSCALE_MAX + 1),
        (1, i64::MAX),
    ] {
        let mut buf = vec![0xAA];
        let error = BigDecimal::new(BigInt::from(unscaled), scale)
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap_err();
        assert!(
            matches!(
                error.reason,
                ConversionReason::OutOfRange("value overflows numeric format")
            ),
            "{unscaled} {scale}"
        );
        assert_eq!(buf, [0xAA]);
    }
    assert_eq!(
        encoded(&BigDecimal::new(BigInt::from(1), 16_383)),
        numeric(-4096, NUMERIC_POS, 16_383, &[10])
    );
    assert_eq!(
        encoded(&BigDecimal::new(BigInt::from(0), -INTEGER_DIGITS_MAX)),
        numeric(0, NUMERIC_POS, 0, &[])
    );
}

#[test]
fn binary_decode_and_encode_match_text_at_every_length() {
    for text in numeric_texts_up_to_40_integer_and_40_fraction_digits() {
        let mut binary = Vec::new();
        encode_numeric_text(text.as_bytes(), &mut binary, None).unwrap();
        let from_text =
            BigDecimal::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()).unwrap();
        let from_binary =
            BigDecimal::from_binary(oid::NUMERIC, &binary[4..], &ConnContext::default()).unwrap();
        assert_eq!(
            unscaled_and_scale(&from_binary),
            unscaled_and_scale(&from_text),
            "{text}"
        );
        assert_eq!(encoded(&from_text), binary[4..], "{text}");
    }
}
