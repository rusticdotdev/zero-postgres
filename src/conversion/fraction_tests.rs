use super::*;
use crate::conversion::numeric_util::tests::numeric_texts_up_to_40_integer_and_40_fraction_digits;
use crate::conversion::numeric_util::{
    NUMERIC_NEG, NUMERIC_POS, encode_numeric_text, numeric_to_string,
};

use fraction::{BigFraction, DynaFraction, Fraction};

const INTEGER_DIGITS_MAX: u32 = (i16::MAX as u32 + 1) * 4;
const DSCALE_MAX: u32 = 0x3FFF;

const HUGE: &str = "123456789012345678901234567890123456789012345678901234567890";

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

fn from_binary(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Fraction {
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(weight, sign, dscale, digits),
        &ConnContext::default(),
    )
    .unwrap()
}

fn from_text(text: &str) -> Fraction {
    Fraction::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()).unwrap()
}

fn encoded_numeric_string<V: ToWireValue>(value: &V) -> String {
    let mut buf = Vec::new();
    value
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf[..4], ((buf.len() - 4) as i32).to_be_bytes());
    numeric_to_string(&buf[4..]).unwrap()
}

fn huge() -> BigUint {
    BigUint::parse_bytes(HUGE.as_bytes(), 10).unwrap()
}

#[test]
fn text_decode() {
    assert_eq!(from_text("0"), Fraction::new(0_u64, 1_u64));
    assert_eq!(from_text("0.00"), Fraction::new(0_u64, 1_u64));
    assert_eq!(from_text("12345"), Fraction::new(12345_u64, 1_u64));
    assert_eq!(from_text("1.50"), Fraction::new(3_u64, 2_u64));
    assert_eq!(from_text("-0.125"), Fraction::new_neg(1_u64, 8_u64));
}

#[test]
fn text_decode_is_reduced() {
    let fraction = from_text("2.50");
    assert_eq!(fraction.numer(), Some(&5));
    assert_eq!(fraction.denom(), Some(&2));
}

#[test]
fn text_decode_special_values() {
    assert!(from_text("NaN").is_nan());
    assert_eq!(from_text("Infinity"), Fraction::infinity());
    assert_eq!(from_text("-Infinity"), Fraction::neg_infinity());
}

#[test]
fn text_decode_invalid_input() {
    for text in ["", "-", ".", "1e5", "1_0", "+1", "1.2.3", "abc"] {
        Fraction::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()).unwrap_err();
    }
    Fraction::from_text(oid::INT4, b"1", &ConnContext::default()).unwrap_err();
}

#[test]
fn text_decode_overflow() {
    Fraction::from_text(oid::NUMERIC, HUGE.as_bytes(), &ConnContext::default()).unwrap_err();
    Fraction::from_text(
        oid::NUMERIC,
        b"0.000000000000000000000000000001",
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn text_decode_fits_after_reduction() {
    assert_eq!(
        from_text("0.50000000000000000000000000000000000000"),
        Fraction::new(1_u64, 2_u64)
    );
}

#[test]
fn text_decode_big_fraction() {
    let text = format!("-{}.5", HUGE);
    let fraction =
        BigFraction::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()).unwrap();
    assert_eq!(
        fraction,
        BigFraction::new_neg(huge() * 2_u8 + 1_u8, BigUint::from(2_u8))
    );
}

#[test]
fn text_decode_dyna_fraction() {
    let small =
        DynaFraction::<u32>::from_text(oid::NUMERIC, b"0.75", &ConnContext::default()).unwrap();
    assert_eq!(small, DynaFraction::<u32>::new(3_u8, 4_u8));

    let big =
        DynaFraction::<u32>::from_text(oid::NUMERIC, HUGE.as_bytes(), &ConnContext::default())
            .unwrap();
    assert_eq!(encoded_numeric_string(&big), HUGE);
}

#[test]
fn binary_decode() {
    assert_eq!(
        from_binary(0, NUMERIC_POS, 0, &[]),
        Fraction::new(0_u64, 1_u64)
    );
    assert_eq!(
        from_binary(0, NUMERIC_POS, 2, &[]),
        Fraction::new(0_u64, 1_u64)
    );
    assert_eq!(
        from_binary(1, NUMERIC_POS, 0, &[1, 2345]),
        Fraction::new(12345_u64, 1_u64)
    );
    assert_eq!(
        from_binary(2, NUMERIC_POS, 0, &[1]),
        Fraction::new(100_000_000_u64, 1_u64)
    );
    assert_eq!(
        from_binary(0, NUMERIC_NEG, 2, &[123, 4500]),
        Fraction::new_neg(12345_u64, 100_u64)
    );
    assert_eq!(
        from_binary(-2, NUMERIC_POS, 8, &[1]),
        Fraction::new(1_u64, 100_000_000_u64)
    );
}

#[test]
fn binary_decode_matches_text_decode() {
    let binary = BigFraction::from_binary(
        oid::NUMERIC,
        &numeric(
            4,
            NUMERIC_POS,
            10,
            &[1234, 5678, 9012, 3456, 7890, 123, 4567, 8900],
        ),
        &ConnContext::default(),
    )
    .unwrap();
    let text = BigFraction::from_text(
        oid::NUMERIC,
        b"12345678901234567890.0123456789",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(binary, text);
}

#[test]
fn binary_decode_special_values() {
    assert!(from_binary(0, NUMERIC_NAN, 0, &[]).is_nan());
    assert_eq!(from_binary(0, NUMERIC_PINF, 0, &[]), Fraction::infinity());
    assert_eq!(
        from_binary(0, NUMERIC_NINF, 0, &[]),
        Fraction::neg_infinity()
    );
}

#[test]
fn binary_decode_invalid_input() {
    Fraction::from_binary(oid::NUMERIC, &[0; 7], &ConnContext::default()).unwrap_err();
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(0, NUMERIC_POS, 0, &[1])[..9],
        &ConnContext::default(),
    )
    .unwrap_err();
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(0, NUMERIC_POS, 0, &[10000]),
        &ConnContext::default(),
    )
    .unwrap_err();
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(0, 0x8000, 0, &[]),
        &ConnContext::default(),
    )
    .unwrap_err();
    Fraction::from_binary(
        oid::INT4,
        &numeric(0, NUMERIC_POS, 0, &[1]),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn binary_decode_overflow() {
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(5, NUMERIC_POS, 0, &[1]),
        &ConnContext::default(),
    )
    .unwrap_err();
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(-6, NUMERIC_POS, 24, &[1]),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn encode() {
    assert_eq!(encoded_numeric_string(&Fraction::new(0_u64, 1_u64)), "0");
    assert_eq!(encoded_numeric_string(&Fraction::neg_zero()), "0");
    assert_eq!(
        encoded_numeric_string(&Fraction::new(12345_u64, 1_u64)),
        "12345"
    );
    assert_eq!(encoded_numeric_string(&Fraction::new(3_u64, 2_u64)), "1.5");
    assert_eq!(
        encoded_numeric_string(&Fraction::new_neg(1_u64, 8_u64)),
        "-0.125"
    );
    assert_eq!(
        encoded_numeric_string(&Fraction::new(1_u64, 400_u64)),
        "0.0025"
    );
    assert_eq!(encoded_numeric_string(&Fraction::new(7_u64, 5_u64)), "1.4");
}

#[test]
fn encode_special_values() {
    assert_eq!(encoded_numeric_string(&Fraction::nan()), "NaN");
    assert_eq!(encoded_numeric_string(&Fraction::infinity()), "Infinity");
    assert_eq!(
        encoded_numeric_string(&Fraction::neg_infinity()),
        "-Infinity"
    );
}

#[test]
fn encode_without_finite_decimal_representation() {
    let mut buf = Vec::new();
    for denominator in [3_u64, 6, 7, 30] {
        Fraction::new(1_u64, denominator)
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap_err();
    }
}

#[test]
fn encode_wrong_oid() {
    let mut buf = Vec::new();
    Fraction::new(1_u64, 2_u64)
        .encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap_err();
}

#[test]
fn encode_big_fraction() {
    let fraction = BigFraction::new_neg(huge() * 2_u8 + 1_u8, BigUint::from(2_u8));
    assert_eq!(encoded_numeric_string(&fraction), format!("-{}.5", HUGE));
}

#[test]
fn encode_dyna_fraction() {
    assert_eq!(
        encoded_numeric_string(&DynaFraction::<u32>::new(3_u8, 4_u8)),
        "0.75"
    );
}

#[test]
fn round_trip() {
    for text in ["0", "1", "-1", "0.1", "-123.456", "99999999.99999999"] {
        assert_eq!(encoded_numeric_string(&from_text(text)), text);
    }
}

#[test]
fn natural_oid() {
    assert_eq!(
        Fraction::natural_oid(&ConnContext::default()),
        Some(oid::NUMERIC)
    );
    assert_eq!(
        BigFraction::natural_oid(&ConnContext::default()),
        Some(oid::NUMERIC)
    );
    assert_eq!(
        DynaFraction::<u64>::natural_oid(&ConnContext::default()),
        Some(oid::NUMERIC)
    );
}

#[test]
fn text_decode_malformed() {
    for text in [
        &b" 1"[..],
        b"1 ",
        b"-.",
        b"--1",
        b"1.-5",
        b"-NaN",
        b"nan",
        b"infinity",
        b"0x10",
        b"\xFF",
        b"1\x002",
    ] {
        assert!(
            Fraction::from_text(oid::NUMERIC, text, &ConnContext::default()).is_err(),
            "accepted {:?}",
            text
        );
    }
}

#[test]
fn text_decode_integer_type_boundaries() {
    assert_eq!(
        from_text("18446744073709551615"),
        Fraction::new(u64::MAX, 1_u64)
    );
    assert_eq!(
        from_text("-18446744073709551615"),
        Fraction::new_neg(u64::MAX, 1_u64)
    );
    Fraction::from_text(
        oid::NUMERIC,
        b"18446744073709551616",
        &ConnContext::default(),
    )
    .unwrap_err();
    assert_eq!(
        from_text("0.0000000000000000001"),
        Fraction::new(1_u64, 10_000_000_000_000_000_000_u64)
    );

    let decode_u8 = |text: &str| {
        GenericFraction::<u8>::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default())
    };
    assert_eq!(
        decode_u8("255").unwrap(),
        GenericFraction::<u8>::new(255_u8, 1_u8)
    );
    assert_eq!(
        decode_u8("0.125").unwrap(),
        GenericFraction::<u8>::new(1_u8, 8_u8)
    );
    assert_eq!(
        decode_u8("-2.5").unwrap(),
        GenericFraction::<u8>::new_neg(5_u8, 2_u8)
    );
    decode_u8("256").unwrap_err();
    decode_u8("0.001").unwrap_err();
    decode_u8("0.003").unwrap_err();
}

#[test]
fn binary_decode_integer_type_boundaries() {
    assert_eq!(
        from_binary(4, NUMERIC_POS, 0, &[1844, 6744, 737, 955, 1615]),
        Fraction::new(u64::MAX, 1_u64)
    );
    assert_eq!(
        from_binary(4, NUMERIC_NEG, 0, &[1844, 6744, 737, 955, 1615]),
        Fraction::new_neg(u64::MAX, 1_u64)
    );
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(4, NUMERIC_POS, 0, &[1844, 6744, 737, 955, 1616]),
        &ConnContext::default(),
    )
    .unwrap_err();
    assert_eq!(
        from_binary(-5, NUMERIC_POS, 19, &[10]),
        Fraction::new(1_u64, 10_000_000_000_000_000_000_u64)
    );
}

#[test]
fn binary_decode_is_reduced() {
    let half = from_binary(-1, NUMERIC_POS, 1, &[5000]);
    assert_eq!(half.numer(), Some(&1));
    assert_eq!(half.denom(), Some(&2));

    let negative = from_binary(0, NUMERIC_NEG, 4, &[2, 5000]);
    assert_eq!(negative.numer(), Some(&5));
    assert_eq!(negative.denom(), Some(&2));
    assert_eq!(negative, Fraction::new_neg(5_u64, 2_u64));
}

#[test]
fn binary_decode_negative_zero() {
    assert_eq!(
        from_binary(0, NUMERIC_NEG, 2, &[]),
        Fraction::new(0_u64, 1_u64)
    );
    assert_eq!(
        encoded_numeric_string(&from_binary(0, NUMERIC_NEG, 2, &[])),
        "0"
    );
}

#[test]
fn binary_decode_digit_group_boundaries() {
    assert_eq!(
        from_binary(0, NUMERIC_POS, 4, &[9999, 9999]),
        Fraction::new(99_999_999_u64, 10_000_u64)
    );
    assert_eq!(
        from_binary(2, NUMERIC_POS, 0, &[1, 0, 1]),
        Fraction::new(100_000_001_u64, 1_u64)
    );
    assert_eq!(
        from_binary(0, NUMERIC_POS, 4, &[0, 1]),
        Fraction::new(1_u64, 10_000_u64)
    );
}

#[test]
fn binary_decode_large_weight() {
    for weight in [1000, -1000] {
        Fraction::from_binary(
            oid::NUMERIC,
            &numeric(weight, NUMERIC_POS, 0, &[1]),
            &ConnContext::default(),
        )
        .unwrap_err();
    }
    assert_eq!(
        BigFraction::from_binary(
            oid::NUMERIC,
            &numeric(1000, NUMERIC_NEG, 0, &[1]),
            &ConnContext::default(),
        )
        .unwrap(),
        BigFraction::new_neg(BigUint::from(10_u8).pow(4000), BigUint::from(1_u8))
    );
    assert_eq!(
        BigFraction::from_binary(
            oid::NUMERIC,
            &numeric(-1000, NUMERIC_POS, 4000, &[1]),
            &ConnContext::default(),
        )
        .unwrap(),
        BigFraction::new(BigUint::from(1_u8), BigUint::from(10_u8).pow(4000))
    );
}

#[test]
fn binary_decode_rejects_out_of_range_digit_anywhere() {
    for digits in [[10000, 1], [1, 10000], [u16::MAX, 0]] {
        Fraction::from_binary(
            oid::NUMERIC,
            &numeric(1, NUMERIC_POS, 0, &digits),
            &ConnContext::default(),
        )
        .unwrap_err();
    }
}

#[test]
fn binary_decode_truncated_input() {
    Fraction::from_binary(oid::NUMERIC, &[], &ConnContext::default()).unwrap_err();
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(1, NUMERIC_POS, 0, &[1, 2])[..10],
        &ConnContext::default(),
    )
    .unwrap_err();
    Fraction::from_binary(
        oid::NUMERIC,
        &numeric(1, NUMERIC_POS, 0, &[1, 2])[..11],
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn encode_terminating_denominators() {
    assert_eq!(
        encoded_numeric_string(&Fraction::new_neg(7_u64, 4_u64)),
        "-1.75"
    );
    assert_eq!(
        encoded_numeric_string(&Fraction::new(3_u64, 40_u64)),
        "0.075"
    );
    assert_eq!(
        encoded_numeric_string(&Fraction::new(1_u64, 250_u64)),
        "0.004"
    );
    assert_eq!(
        encoded_numeric_string(&Fraction::new(1_u64, 1024_u64)),
        "0.0009765625"
    );
    assert_eq!(
        encoded_numeric_string(&Fraction::new(1_u64, 10_000_000_000_000_000_000_u64)),
        "0.0000000000000000001"
    );
    assert_eq!(
        encoded_numeric_string(&Fraction::new(u64::MAX, 1_u64)),
        "18446744073709551615"
    );
    assert_eq!(
        encoded_numeric_string(&Fraction::new(1_u64, 1_u64 << 63)),
        "0.000000000000000000108420217248550443400745280086994171142578125"
    );
    assert_eq!(
        encoded_numeric_string(&GenericFraction::<u8>::new(255_u8, 128_u8)),
        "1.9921875"
    );
}

#[test]
fn encode_failure_leaves_buffer_untouched() {
    let mut buf = vec![0xAA];
    Fraction::new(1_u64, 3_u64)
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap_err();
    for target_oid in [oid::INT8, oid::FLOAT8, oid::TEXT] {
        Fraction::nan()
            .encode(target_oid, &mut buf, &ConnContext::default())
            .unwrap_err();
        Fraction::new(1_u64, 2_u64)
            .encode(target_oid, &mut buf, &ConnContext::default())
            .unwrap_err();
    }
    assert_eq!(buf, [0xAA]);
    Fraction::new(1_u64, 2_u64)
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(
        buf,
        [0xAA, 0, 0, 0, 10, 0, 1, 0xFF, 0xFF, 0, 0, 0, 1, 0x13, 0x88]
    );
}

#[test]
fn binary_round_trip_through_encode() {
    let cases: [(i16, u16, u16, &[u16], &str); 5] = [
        (0, NUMERIC_NEG, 2, &[123, 4500], "-123.45"),
        (-1, NUMERIC_POS, 5, &[1, 2000], "0.00012"),
        (1, NUMERIC_POS, 0, &[1], "10000"),
        (0, NUMERIC_POS, 8, &[9999, 9999, 9999], "9999.99999999"),
        (-2, NUMERIC_NEG, 8, &[1], "-0.00000001"),
    ];
    for (weight, sign, dscale, digits, text) in cases {
        assert_eq!(
            encoded_numeric_string(&from_binary(weight, sign, dscale, digits)),
            text
        );
    }
}

#[test]
fn binary_decode_ndigits_exceeds_digit_bytes() {
    for ndigits in [0xFFFF_u16, 0x8000] {
        for digits in [&[][..], &[1], &[1; 0x7FFF]] {
            let mut bytes = numeric(0, NUMERIC_POS, 0, digits);
            bytes[..2].copy_from_slice(&ndigits.to_be_bytes());
            assert!(matches!(
                Fraction::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap_err(),
                ValueDecodeError {
                    oid: oid::NUMERIC,
                    reason: ConversionReason::Malformed(_),
                    ..
                }
            ));
            assert!(matches!(
                BigFraction::from_binary(oid::NUMERIC, &bytes, &ConnContext::default())
                    .unwrap_err(),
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
    let bytes = numeric(i16::MAX, NUMERIC_NEG, 0, &[9999; 0x8000]);
    assert_eq!(
        BigFraction::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap(),
        BigFraction::new_neg(
            BigUint::parse_bytes("9".repeat(0x8000 * 4).as_bytes(), 10).unwrap(),
            BigUint::from(1_u8)
        )
    );
    Fraction::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap_err();
}

fn assert_big_fraction_encodes_like_text(text: &str) {
    let fraction =
        BigFraction::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()).unwrap();
    let mut buf = Vec::new();
    fraction
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf[..4], ((buf.len() - 4) as i32).to_be_bytes());
    let mut from_text = Vec::new();
    encode_numeric_text(text.as_bytes(), &mut from_text, None).unwrap();
    assert_eq!(buf, from_text, "{text}");
    let decoded =
        BigFraction::from_binary(oid::NUMERIC, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(decoded, fraction, "{text}");
}

#[test]
fn encode_long_values() {
    let mut state = 0x0f7a_u64;
    let mut random_digit = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        char::from(b'0' + ((state >> 33) % 10) as u8)
    };
    for (integer_length, fraction_length) in [
        (1, 0),
        (20, 0),
        (1000, 0),
        (1001, 0),
        (0, 1000),
        (1, 1001),
        (999, 3),
        (1200, 1200),
        (5, 4000),
    ] {
        let integer: String = core::iter::repeat_with(&mut random_digit)
            .take(integer_length)
            .collect();
        let mut fraction: String = core::iter::repeat_with(&mut random_digit)
            .take(fraction_length)
            .collect();
        if fraction_length > 0 {
            fraction.replace_range(fraction_length - 1.., "3");
        }
        let integer = match integer.trim_start_matches('0') {
            "" => "0".to_string(),
            trimmed => format!("9{trimmed}"),
        };
        let text = match fraction_length {
            0 => integer,
            _ => format!("{integer}.{fraction}"),
        };
        assert_big_fraction_encodes_like_text(&text);
        assert_big_fraction_encodes_like_text(&format!("-{text}"));
    }
    assert_big_fraction_encodes_like_text(&format!("1{}", "0".repeat(1500)));
    assert_big_fraction_encodes_like_text(&format!("0.{}1", "0".repeat(1500)));
}

#[test]
fn encode_scale_and_weight_boundaries() {
    let two = BigUint::from(2_u8);
    let ten = BigUint::from(10_u8);
    let mut smallest = Vec::new();
    BigFraction::new(BigUint::one(), two.pow(DSCALE_MAX))
        .encode(oid::NUMERIC, &mut smallest, &ConnContext::default())
        .unwrap();
    assert_eq!(smallest[10..12], 0x3FFF_u16.to_be_bytes());
    assert_eq!(
        BigFraction::from_binary(oid::NUMERIC, &smallest[4..], &ConnContext::default()).unwrap(),
        BigFraction::new(BigUint::one(), two.pow(DSCALE_MAX))
    );

    let mut largest = Vec::new();
    BigFraction::new(ten.pow(INTEGER_DIGITS_MAX - 1), BigUint::one())
        .encode(oid::NUMERIC, &mut largest, &ConnContext::default())
        .unwrap();
    assert_eq!(largest[4..], numeric(i16::MAX, NUMERIC_POS, 0, &[1000]));

    for fraction in [
        BigFraction::new(BigUint::one(), two.pow(DSCALE_MAX + 1)),
        BigFraction::new_neg(BigUint::one(), ten.pow(DSCALE_MAX + 1)),
        BigFraction::new(ten.pow(INTEGER_DIGITS_MAX), BigUint::one()),
        BigFraction::new_neg(ten.pow(INTEGER_DIGITS_MAX), BigUint::one()),
    ] {
        let mut buf = vec![0xAA];
        let error = fraction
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
fn encode_exact_bytes_and_appends() {
    let mut buf = vec![0xAA];
    for fraction in [
        Fraction::new(10_000_u64, 1_u64),
        Fraction::new_neg(1_u64, 10_000_u64),
        Fraction::new(1_u64, 100_000_u64),
        Fraction::neg_zero(),
        Fraction::nan(),
        Fraction::infinity(),
        Fraction::neg_infinity(),
        Fraction::new(u64::MAX, 1_u64),
    ] {
        fraction
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap();
    }
    let mut expected = vec![0xAA];
    for value in [
        numeric(1, NUMERIC_POS, 0, &[1]),
        numeric(-1, NUMERIC_NEG, 4, &[1]),
        numeric(-2, NUMERIC_POS, 5, &[1000]),
        numeric(0, NUMERIC_POS, 0, &[]),
        numeric(0, NUMERIC_NAN, 0, &[]),
        numeric(0, NUMERIC_PINF, 0, &[]),
        numeric(0, NUMERIC_NINF, 0, &[]),
        numeric(4, NUMERIC_POS, 0, &[1844, 6744, 737, 955, 1615]),
    ] {
        expected.extend_from_slice(&(value.len() as i32).to_be_bytes());
        expected.extend_from_slice(&value);
    }
    assert_eq!(buf, expected);
}

#[test]
fn decode_is_reduced_at_every_length() {
    for text in numeric_texts_up_to_40_integer_and_40_fraction_digits() {
        let mut binary = Vec::new();
        encode_numeric_text(text.as_bytes(), &mut binary, None).unwrap();
        let scale = text
            .split_once('.')
            .map_or(0, |(_, fraction)| fraction.len()) as u32;
        let integer = text.replace(['-', '.'], "").parse::<BigUint>().unwrap();
        let expected = match text.starts_with('-') {
            true => BigFraction::new_neg(integer, BigUint::from(10_u8).pow(scale)),
            false => BigFraction::new(integer, BigUint::from(10_u8).pow(scale)),
        };
        for decoded in [
            BigFraction::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()),
            BigFraction::from_binary(oid::NUMERIC, &binary[4..], &ConnContext::default()),
        ] {
            let decoded = decoded.unwrap();
            assert_eq!(decoded.numer(), expected.numer(), "{text}");
            assert_eq!(decoded.denom(), expected.denom(), "{text}");
            assert_eq!(decoded.sign(), expected.sign(), "{text}");
        }
    }
}
