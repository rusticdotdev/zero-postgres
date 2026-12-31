//! Decimal type implementation (rust_decimal crate).

use rust_decimal::Decimal;

use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::numeric_util::encode_numeric_unscaled;
use super::{ConnContext, FromWireValue, ToWireValue};

const NUMERIC_POS: u16 = 0x0000;
const NUMERIC_NEG: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_PINF: u16 = 0xD000;
const NUMERIC_NINF: u16 = 0xF000;
const NBASE: i128 = 10000;
const DEC_DIGITS: i32 = 4;
const MAX_MANTISSA_DIGITS: usize = 29;

fn decode_digit(oid: Oid, bytes: [u8; 2]) -> Result<i128, ValueDecodeError> {
    let digit = i128::from(u16::from_be_bytes(bytes));
    if digit >= NBASE {
        return Err(ValueDecodeError::malformed::<Decimal>(
            oid,
            "invalid NUMERIC digit",
        ));
    }
    Ok(digit)
}

impl FromWireValue<'_> for Decimal {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::NUMERIC {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let s = simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))?;

        match s {
            "NaN" => Err(ValueDecodeError::out_of_range::<Self>(
                oid,
                "NaN cannot be represented as Decimal",
            )),
            "Infinity" => Err(ValueDecodeError::out_of_range::<Self>(
                oid,
                "Infinity cannot be represented as Decimal",
            )),
            "-Infinity" => Err(ValueDecodeError::out_of_range::<Self>(
                oid,
                "-Infinity cannot be represented as Decimal",
            )),
            _ => Decimal::from_str_exact(s).map_err(|error| {
                let integer_digits = s
                    .trim_start_matches('-')
                    .bytes()
                    .take_while(u8::is_ascii_digit)
                    .count();
                if error == rust_decimal::Error::Underflow || integer_digits >= MAX_MANTISSA_DIGITS
                {
                    ValueDecodeError::precision_loss::<Self>(
                        oid,
                        "NUMERIC value cannot be represented as Decimal without precision loss",
                    )
                } else {
                    ValueDecodeError::malformed::<Self>(oid, "invalid decimal")
                }
            }),
        }
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Self::from_text(oid, bytes, context)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::NUMERIC {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }

        let (header, digit_bytes) = bytes
            .split_first_chunk::<8>()
            .ok_or_else(|| ValueDecodeError::malformed::<Self>(oid, "invalid NUMERIC length"))?;

        let ndigits = u16::from_be_bytes([header[0], header[1]]) as usize;
        let weight = i16::from_be_bytes([header[2], header[3]]);
        let sign = u16::from_be_bytes([header[4], header[5]]);
        let dscale = u16::from_be_bytes([header[6], header[7]]);

        let negative = match sign {
            NUMERIC_POS => false,
            NUMERIC_NEG => true,
            NUMERIC_NAN => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "NaN cannot be represented as Decimal",
                ));
            }
            NUMERIC_PINF => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "Infinity cannot be represented as Decimal",
                ));
            }
            NUMERIC_NINF => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "-Infinity cannot be represented as Decimal",
                ));
            }
            _ => {
                return Err(ValueDecodeError::malformed::<Self>(
                    oid,
                    "invalid NUMERIC sign",
                ));
            }
        };

        let (digits, _) = digit_bytes
            .get(..ndigits * 2)
            .ok_or_else(|| ValueDecodeError::malformed::<Self>(oid, "invalid NUMERIC length"))?
            .as_chunks::<2>();

        let display_scale = u32::from(dscale);
        if display_scale > Decimal::MAX_SCALE {
            return Err(ValueDecodeError::precision_loss::<Self>(
                oid,
                "NUMERIC value cannot be represented as Decimal without precision loss",
            ));
        }
        let Some((last_digit, leading_digits)) = digits.split_last() else {
            return Ok(Decimal::new(0, display_scale));
        };

        let mut value: i128 = 0;
        for digit in leading_digits {
            let digit = decode_digit(oid, *digit)?;
            value = value
                .checked_mul(NBASE)
                .and_then(|value| value.checked_add(digit))
                .ok_or_else(|| {
                    ValueDecodeError::precision_loss::<Self>(
                        oid,
                        "NUMERIC value cannot be represented as Decimal without precision loss",
                    )
                })?;
        }

        let exponent = (i32::from(weight) - (ndigits as i32 - 1)) * DEC_DIGITS;
        let mut scale = exponent.min(0).unsigned_abs();
        let mut last_digit = decode_digit(oid, *last_digit)?;
        let mut last_digit_base = NBASE;

        let trailing_zeros = match scale.saturating_sub(display_scale) {
            0 => 1,
            1 => 10,
            2 => 100,
            _ => 1000,
        };
        if last_digit % trailing_zeros == 0 {
            last_digit /= trailing_zeros;
            last_digit_base /= trailing_zeros;
            scale -= trailing_zeros.ilog10();
        }

        value = value
            .checked_mul(last_digit_base)
            .and_then(|value| value.checked_add(last_digit))
            .ok_or_else(|| {
                ValueDecodeError::precision_loss::<Self>(
                    oid,
                    "NUMERIC value cannot be represented as Decimal without precision loss",
                )
            })?;

        let omitted_zeros = exponent.max(0).unsigned_abs() + display_scale.saturating_sub(scale);
        if omitted_zeros > 0 {
            value = 10_i128
                .checked_pow(omitted_zeros)
                .and_then(|power| value.checked_mul(power))
                .ok_or_else(|| {
                    ValueDecodeError::precision_loss::<Self>(
                        oid,
                        "NUMERIC value cannot be represented as Decimal without precision loss",
                    )
                })?;
        }

        if negative {
            value = -value;
        }

        Decimal::try_from_i128_with_scale(value, scale.max(display_scale)).map_err(|_error| {
            ValueDecodeError::precision_loss::<Self>(
                oid,
                "NUMERIC value cannot be represented as Decimal without precision loss",
            )
        })
    }
}

impl ToWireValue for Decimal {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::NUMERIC)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::NUMERIC => {
                let scale = self.scale();
                encode_numeric_unscaled(
                    self.is_sign_negative(),
                    self.mantissa().unsigned_abs(),
                    -(scale as i32),
                    scale as u16,
                    buf,
                );
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversion::numeric_util::{encode_numeric_text, numeric_to_string};
    use crate::error::ConversionReason;
    use std::str::FromStr;

    const MAX_MANTISSA: i128 = Decimal::MAX.mantissa();

    #[test]
    fn decimal_zero() {
        let dec = Decimal::from_text(oid::NUMERIC, b"0", &ConnContext::default()).unwrap();
        assert_eq!(dec, Decimal::ZERO);
    }

    #[test]
    fn decimal_encode_binary_format() {
        let original = Decimal::from_str("12345.6789").unwrap();
        let mut buf = Vec::new();
        original
            .encode(
                Decimal::natural_oid(&ConnContext::default()).unwrap(),
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        assert_eq!(buf[..4], 14_i32.to_be_bytes());
        assert_eq!(buf[4..], numeric(1, NUMERIC_POS, 4, &[1, 2345, 6789]));
    }

    #[test]
    fn decimal_encode_zero() {
        let original = Decimal::ZERO;
        let mut buf = Vec::new();
        original
            .encode(
                Decimal::natural_oid(&ConnContext::default()).unwrap(),
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        assert_eq!(buf, [0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn decimal_encode_negative() {
        let original = Decimal::from_str("-123.456").unwrap();
        let mut buf = Vec::new();
        original
            .encode(
                Decimal::natural_oid(&ConnContext::default()).unwrap(),
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        assert_eq!(buf[4..], numeric(0, NUMERIC_NEG, 3, &[123, 4560]));
    }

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

    fn decode_text_and_binary(text: &str) -> [Result<Decimal, ValueDecodeError>; 2] {
        let mut binary = Vec::new();
        encode_numeric_text(text.as_bytes(), &mut binary, None).unwrap();
        [
            Decimal::from_text(oid::NUMERIC, text.as_bytes(), &ConnContext::default()),
            Decimal::from_binary(oid::NUMERIC, &binary[4..], &ConnContext::default()),
        ]
    }

    fn numeric_digit_patterns(integer_length: usize, scale: usize) -> Vec<String> {
        let length = integer_length + scale;
        let mut patterns = vec![
            "1234567890".repeat(7)[..length].to_string(),
            "9".repeat(length),
        ];
        if length >= 1 {
            patterns.push(format!("1{}", "0".repeat(length - 1)));
        }
        if length >= 2 {
            patterns.push(format!("1{}1", "0".repeat(length - 2)));
        }
        if integer_length == 0 {
            patterns.push("0".repeat(length));
            patterns.extend(
                (1..length)
                    .map(|zeros| format!("{}{}", "0".repeat(zeros), "9".repeat(length - zeros))),
            );
        }
        if length == 29 {
            patterns.push(MAX_MANTISSA.to_string());
            patterns.push((MAX_MANTISSA + 1).to_string());
        }
        patterns
    }

    #[test]
    fn decimal_decode_every_integer_length_and_scale() {
        for integer_length in 0..=30 {
            for scale in 0..=30 {
                for digits in numeric_digit_patterns(integer_length, scale) {
                    let (integer, fraction) = digits.split_at(integer_length);
                    let integer = if integer.is_empty() { "0" } else { integer };
                    let point = if fraction.is_empty() { "" } else { "." };
                    let magnitude = format!("{integer}{point}{fraction}");
                    let mantissa = format!("0{digits}")
                        .parse::<i128>()
                        .ok()
                        .filter(|value| *value <= MAX_MANTISSA && scale <= 28);

                    let mut cases = vec![(magnitude.clone(), mantissa)];
                    if digits.bytes().any(|digit| digit != b'0') {
                        cases.push((format!("-{magnitude}"), mantissa.map(|value| -value)));
                    }
                    for (text, expected_mantissa) in cases {
                        for result in decode_text_and_binary(&text) {
                            let decoded = match result {
                                Ok(decimal) => Some((decimal.mantissa(), decimal.scale() as usize)),
                                Err(error) => {
                                    assert!(
                                        matches!(error.reason, ConversionReason::PrecisionLoss(_)),
                                        "{text}: {error:?}"
                                    );
                                    None
                                }
                            };
                            assert_eq!(
                                decoded,
                                expected_mantissa.map(|value| (value, scale)),
                                "{text}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn decimal_decode_largest_server_formats() {
        const INTEGER_DIGITS_MAX: usize = 1 << 17;
        const DSCALE_MAX: usize = (1 << 14) - 1;
        let integer = "9".repeat(INTEGER_DIGITS_MAX);
        for magnitude in [
            integer.clone(),
            format!("1{}", "0".repeat(INTEGER_DIGITS_MAX - 1)),
            format!("0.{}1", "0".repeat(DSCALE_MAX - 1)),
            format!("{integer}.{}", "9".repeat(DSCALE_MAX)),
        ] {
            for sign in ["", "-"] {
                for result in decode_text_and_binary(&format!("{sign}{magnitude}")) {
                    assert!(matches!(
                        result.unwrap_err().reason,
                        ConversionReason::PrecisionLoss(_)
                    ));
                }
            }
        }
    }

    #[test]
    fn decimal_decode_special_values() {
        for text in ["NaN", "Infinity", "-Infinity"] {
            for result in decode_text_and_binary(text) {
                let error = result.unwrap_err();
                assert!(
                    matches!(error.reason, ConversionReason::OutOfRange(_)),
                    "{text}: {error:?}"
                );
            }
        }
    }

    #[test]
    fn decimal_text_decode_malformed() {
        for text in [
            &b""[..],
            b"-",
            b".",
            b"abc",
            b"1x",
            b"1.x",
            b"--1",
            b"1.2.3",
            b"1e5",
            b"1234567890123456789012345678x",
            b" 1",
            b"-NaN",
            b"\xFF",
        ] {
            let error =
                Decimal::from_text(oid::NUMERIC, text, &ConnContext::default()).unwrap_err();
            assert!(
                matches!(error.reason, ConversionReason::Malformed(_)),
                "{text:?}: {error:?}"
            );
        }
    }

    #[test]
    fn decimal_binary_decode_invalid_sign() {
        for sign in [0x0001, 0x8000, 0xE000, 0xFFFF] {
            let error = Decimal::from_binary(
                oid::NUMERIC,
                &numeric(0, sign, 0, &[1]),
                &ConnContext::default(),
            )
            .unwrap_err();
            assert!(matches!(
                error.reason,
                ConversionReason::Malformed("invalid NUMERIC sign")
            ));
        }
    }

    #[test]
    fn decimal_decode_wrong_oid() {
        for source_oid in [oid::INT4, oid::FLOAT8, oid::TEXT] {
            for error in [
                Decimal::from_text(source_oid, b"1", &ConnContext::default()).unwrap_err(),
                Decimal::from_binary(
                    source_oid,
                    &numeric(0, NUMERIC_POS, 0, &[1]),
                    &ConnContext::default(),
                )
                .unwrap_err(),
            ] {
                assert!(matches!(error.reason, ConversionReason::TypeMismatch(_)));
            }
        }
    }

    fn encoded(decimal: &Decimal) -> Vec<u8> {
        let mut buf = Vec::new();
        decimal
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap();
        assert_eq!(buf[..4], ((buf.len() - 4) as i32).to_be_bytes());
        buf.split_off(4)
    }

    fn encoded_numeric_string(decimal: &Decimal) -> String {
        numeric_to_string(&encoded(decimal)).unwrap()
    }

    #[test]
    fn decimal_binary_decode_rejects_out_of_range_digit_anywhere() {
        for digits in [[10000, 1], [1, 10000], [u16::MAX, 0], [0, 12345]] {
            let error = Decimal::from_binary(
                oid::NUMERIC,
                &numeric(1, NUMERIC_POS, 0, &digits),
                &ConnContext::default(),
            )
            .unwrap_err();
            assert!(
                matches!(
                    &error.reason,
                    ConversionReason::Malformed("invalid NUMERIC digit")
                ),
                "digits {:?}",
                digits
            );
        }
        Decimal::from_binary(
            oid::NUMERIC,
            &numeric(0, NUMERIC_POS, 0, &[10000]),
            &ConnContext::default(),
        )
        .unwrap_err();
    }

    #[test]
    fn decimal_binary_decode_ndigits_exceeds_digit_bytes() {
        for ndigits in [0xFFFF_u16, 0x8000] {
            for digits in [&[][..], &[1], &[1; 0x7FFF]] {
                let mut bytes = numeric(0, NUMERIC_POS, 0, digits);
                bytes[..2].copy_from_slice(&ndigits.to_be_bytes());
                let error = Decimal::from_binary(oid::NUMERIC, &bytes, &ConnContext::default())
                    .unwrap_err();
                assert!(matches!(
                    &error.reason,
                    ConversionReason::Malformed("invalid NUMERIC length")
                ));
            }
        }
    }

    #[test]
    fn decimal_binary_decode_32768_digit_groups() {
        for sign in [NUMERIC_POS, NUMERIC_NEG] {
            let error = Decimal::from_binary(
                oid::NUMERIC,
                &numeric(i16::MAX, sign, 0, &[9999; 0x8000]),
                &ConnContext::default(),
            )
            .unwrap_err();
            assert!(matches!(
                error,
                ValueDecodeError {
                    oid: oid::NUMERIC,
                    reason: ConversionReason::PrecisionLoss(
                        "NUMERIC value cannot be represented as Decimal without precision loss"
                    ),
                    ..
                }
            ));
        }
    }

    #[test]
    fn decimal_binary_decode_invalid_input() {
        Decimal::from_binary(oid::NUMERIC, &[], &ConnContext::default()).unwrap_err();
        Decimal::from_binary(oid::NUMERIC, &[0; 7], &ConnContext::default()).unwrap_err();
        Decimal::from_binary(
            oid::NUMERIC,
            &numeric(0, NUMERIC_POS, 0, &[1])[..9],
            &ConnContext::default(),
        )
        .unwrap_err();
        Decimal::from_binary(
            oid::NUMERIC,
            &numeric(1, NUMERIC_POS, 0, &[1, 2])[..10],
            &ConnContext::default(),
        )
        .unwrap_err();
        Decimal::from_binary(
            oid::INT4,
            &numeric(0, NUMERIC_POS, 0, &[1]),
            &ConnContext::default(),
        )
        .unwrap_err();
    }

    #[test]
    fn decimal_encode_preserves_scale_and_boundaries() {
        for text in [
            "1.500",
            "0.00",
            "-0.5",
            "79228162514264337593543950335",
            "-79228162514264337593543950335",
            "0.0000000000000000000000000001",
            "7.9228162514264337593543950335",
        ] {
            let decimal = Decimal::from_str(text).unwrap();
            assert_eq!(encoded_numeric_string(&decimal), text);
            let decoded =
                Decimal::from_binary(oid::NUMERIC, &encoded(&decimal), &ConnContext::default())
                    .unwrap();
            assert_eq!(decoded, decimal);
            assert_eq!(decoded.scale(), decimal.scale());
        }
    }

    #[test]
    fn decimal_encode_wrong_oid() {
        let mut buf = Vec::new();
        for target_oid in [oid::INT8, oid::FLOAT8, oid::TEXT] {
            Decimal::ONE
                .encode(target_oid, &mut buf, &ConnContext::default())
                .unwrap_err();
        }
        assert!(buf.is_empty());
    }

    #[test]
    fn decimal_natural_oid() {
        assert_eq!(
            Decimal::natural_oid(&ConnContext::default()),
            Some(oid::NUMERIC)
        );
    }

    fn assert_encodes_like_text(decimal: Decimal) {
        let value = encoded(&decimal);
        let text = decimal.to_string();
        let mut from_text = Vec::new();
        encode_numeric_text(text.as_bytes(), &mut from_text, None).unwrap();
        assert_eq!(value, from_text[4..], "{text}");
        let expected_text = match decimal.is_zero() {
            true => text.trim_start_matches('-'),
            false => text.as_str(),
        };
        assert_eq!(numeric_to_string(&value).unwrap(), expected_text);
        let decoded = Decimal::from_binary(oid::NUMERIC, &value, &ConnContext::default()).unwrap();
        assert_eq!(decoded, decimal, "{text}");
        assert_eq!(decoded.scale(), decimal.scale(), "{text}");
    }

    #[test]
    fn decimal_encode_zero_every_scale() {
        for scale in 0..=28 {
            for negative in [false, true] {
                let zero = Decimal::from_i128_with_scale(0, scale);
                let zero = match negative {
                    true => -zero,
                    false => zero,
                };
                let value = encoded(&zero);
                assert_eq!(value, numeric(0, NUMERIC_POS, scale as u16, &[]));
                let decoded =
                    Decimal::from_binary(oid::NUMERIC, &value, &ConnContext::default()).unwrap();
                assert!(decoded.is_zero());
                assert_eq!(decoded.scale(), scale);
            }
        }
        assert_eq!(
            encoded(&(Decimal::NEGATIVE_ONE * Decimal::ZERO)),
            numeric(0, NUMERIC_POS, 0, &[])
        );
    }

    #[test]
    fn decimal_encode_extremes_exact_bytes() {
        let max_digits = [7, 9228, 1625, 1426, 4337, 5935, 4395, 335];
        assert_eq!(
            encoded(&Decimal::MAX),
            numeric(7, NUMERIC_POS, 0, &max_digits)
        );
        assert_eq!(
            encoded(&Decimal::MIN),
            numeric(7, NUMERIC_NEG, 0, &max_digits)
        );
        assert_eq!(
            encoded(&Decimal::from_i128_with_scale(1, 28)),
            numeric(-7, NUMERIC_POS, 28, &[1])
        );
        assert_eq!(
            encoded(&Decimal::from_i128_with_scale(-1, 28)),
            numeric(-7, NUMERIC_NEG, 28, &[1])
        );
        assert_eq!(
            encoded(&Decimal::from_i128_with_scale(MAX_MANTISSA, 28)),
            numeric(
                0,
                NUMERIC_POS,
                28,
                &[7, 9228, 1625, 1426, 4337, 5935, 4395, 335]
            )
        );
        assert_eq!(
            encoded(&Decimal::from_i128_with_scale(MAX_MANTISSA, 1)),
            numeric(
                6,
                NUMERIC_POS,
                1,
                &[7922, 8162, 5142, 6433, 7593, 5439, 5033, 5000]
            )
        );
        assert_eq!(
            encoded(&Decimal::from_i128_with_scale(10_000, 0)),
            numeric(1, NUMERIC_POS, 0, &[1])
        );
        assert_eq!(
            encoded(&Decimal::from_i128_with_scale(10_000, 4)),
            numeric(0, NUMERIC_POS, 4, &[1])
        );
        assert_eq!(
            encoded(&Decimal::from_i128_with_scale(1, 5)),
            numeric(-2, NUMERIC_POS, 5, &[1000])
        );
        for decimal in [
            Decimal::MAX,
            Decimal::MIN,
            Decimal::from_i128_with_scale(1, 28),
            Decimal::from_i128_with_scale(-1, 28),
            Decimal::from_i128_with_scale(MAX_MANTISSA, 28),
            Decimal::from_i128_with_scale(-MAX_MANTISSA, 13),
        ] {
            assert_encodes_like_text(decimal);
        }
    }

    #[test]
    fn decimal_encode_every_scale_and_length() {
        let digits = "12345678901234567890123456789";
        for scale in 0..=28 {
            for length in 1..=29 {
                let mantissa: i128 = digits[..length].parse().unwrap();
                assert_encodes_like_text(Decimal::from_i128_with_scale(mantissa, scale));
                assert_encodes_like_text(Decimal::from_i128_with_scale(-mantissa, scale));
                let nines: i128 = "9".repeat(length.min(28)).parse().unwrap();
                assert_encodes_like_text(Decimal::from_i128_with_scale(nines, scale));
                let power = 10_i128.pow(length as u32 - 1);
                assert_encodes_like_text(Decimal::from_i128_with_scale(power, scale));
                assert_encodes_like_text(Decimal::from_i128_with_scale(-power, scale));
            }
        }
    }

    #[test]
    fn decimal_encode_around_u64_mantissa() {
        let u64_max = i128::from(u64::MAX);
        let mut mantissas = vec![u64_max - 1, u64_max, u64_max + 1, u64_max * 2, MAX_MANTISSA];
        for power in 15..=28 {
            let power_of_ten = 10_i128.pow(power);
            mantissas.extend([power_of_ten - 1, power_of_ten, power_of_ten + 1]);
        }
        for divisor in [10, 100, 1000] {
            mantissas.extend([
                u64_max / divisor - 1,
                u64_max / divisor,
                u64_max / divisor + 1,
            ]);
        }
        for mantissa in mantissas {
            for scale in 0..=28 {
                assert_encodes_like_text(Decimal::from_i128_with_scale(mantissa, scale));
                assert_encodes_like_text(Decimal::from_i128_with_scale(-mantissa, scale));
            }
        }
    }

    #[test]
    fn decimal_encode_appends() {
        let mut buf = vec![0xAA];
        for target_oid in [oid::INT8, oid::FLOAT8, oid::TEXT] {
            Decimal::MAX
                .encode(target_oid, &mut buf, &ConnContext::default())
                .unwrap_err();
        }
        assert_eq!(buf, [0xAA]);
        Decimal::from_str("-1.5")
            .unwrap()
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap();
        Decimal::MAX
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap();
        Decimal::ZERO
            .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
            .unwrap();
        let mut expected = vec![0xAA];
        for value in [
            numeric(0, NUMERIC_NEG, 1, &[1, 5000]),
            numeric(
                7,
                NUMERIC_POS,
                0,
                &[7, 9228, 1625, 1426, 4337, 5935, 4395, 335],
            ),
            numeric(0, NUMERIC_POS, 0, &[]),
        ] {
            expected.extend_from_slice(&(value.len() as i32).to_be_bytes());
            expected.extend_from_slice(&value);
        }
        assert_eq!(buf, expected);
    }
}
