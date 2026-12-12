//! Decimal type implementation (rust_decimal crate).
//!
//! PostgreSQL NUMERIC uses text format for encoding parameters because:
//! 1. Binary format is complex (base-10000 encoding)
//! 2. Text format is equally efficient (server parses quickly)
//! 3. Preserves full precision through string representation
//!
//! Binary decoding is still supported for receiving results.

use rust_decimal::Decimal;

use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

const NUMERIC_POS: u16 = 0x0000;
const NUMERIC_NEG: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_PINF: u16 = 0xD000;
const NUMERIC_NINF: u16 = 0xF000;
const NBASE: i128 = 10000;
const DEC_DIGITS: i32 = 4;
const MAX_MANTISSA: i128 = Decimal::MAX.mantissa();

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
    fn from_text(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self, ValueDecodeError> {
        if oid != oid::NUMERIC {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let s = simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))?;

        // Handle special values
        if s == "NaN" {
            return Err(ValueDecodeError::out_of_range::<Self>(
                oid,
                "NaN cannot be represented as Decimal",
            ));
        }

        Decimal::from_str_exact(s)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid decimal"))
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _types: &TypeRegistry,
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

        let display_scale = u32::from(dscale).min(Decimal::MAX_SCALE);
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

        let trailing_zeros = match scale.saturating_sub(u32::from(dscale)) {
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

        if exponent > 0 {
            value = 10_i128
                .checked_pow(exponent.unsigned_abs())
                .and_then(|power| value.checked_mul(power))
                .ok_or_else(|| {
                    ValueDecodeError::precision_loss::<Self>(
                        oid,
                        "NUMERIC value cannot be represented as Decimal without precision loss",
                    )
                })?;
        }

        while scale < display_scale {
            let Some(scaled) = value
                .checked_mul(10)
                .filter(|scaled| *scaled <= MAX_MANTISSA)
            else {
                break;
            };
            value = scaled;
            scale += 1;
        }

        if negative {
            value = -value;
        }

        Decimal::try_from_i128_with_scale(value, scale).map_err(|_error| {
            ValueDecodeError::precision_loss::<Self>(
                oid,
                "NUMERIC value cannot be represented as Decimal without precision loss",
            )
        })
    }
}

impl ToWireValue for Decimal {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::NUMERIC)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _types: &TypeRegistry,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::NUMERIC => {
                let text = self.to_string();
                buf.extend_from_slice(&(text.len() as i32).to_be_bytes());
                buf.extend_from_slice(text.as_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ConversionReason;
    use std::str::FromStr;

    #[test]
    fn decimal_text_decode() {
        let dec = Decimal::from_text(oid::NUMERIC, b"123.45", &TypeRegistry::default()).unwrap();
        assert_eq!(dec, Decimal::from_str("123.45").unwrap());
    }

    #[test]
    fn decimal_text_negative() {
        let dec = Decimal::from_text(oid::NUMERIC, b"-999.999", &TypeRegistry::default()).unwrap();
        assert_eq!(dec, Decimal::from_str("-999.999").unwrap());
    }

    #[test]
    fn decimal_zero() {
        let dec = Decimal::from_text(oid::NUMERIC, b"0", &TypeRegistry::default()).unwrap();
        assert_eq!(dec, Decimal::ZERO);
    }

    #[test]
    fn decimal_encode_text_format() {
        // encode() now produces text format for NUMERIC
        let original = Decimal::from_str("12345.6789").unwrap();
        let mut buf = Vec::new();
        original
            .encode(
                Decimal::natural_oid(&TypeRegistry::default()).unwrap(),
                &mut buf,
                &TypeRegistry::default(),
            )
            .unwrap();
        // Skip 4-byte length prefix
        let text = std::str::from_utf8(&buf[4..]).unwrap();
        assert_eq!(text, "12345.6789");
    }

    #[test]
    fn decimal_encode_zero() {
        let original = Decimal::ZERO;
        let mut buf = Vec::new();
        original
            .encode(
                Decimal::natural_oid(&TypeRegistry::default()).unwrap(),
                &mut buf,
                &TypeRegistry::default(),
            )
            .unwrap();
        let text = std::str::from_utf8(&buf[4..]).unwrap();
        assert_eq!(text, "0");
    }

    #[test]
    fn decimal_encode_negative() {
        let original = Decimal::from_str("-123.456").unwrap();
        let mut buf = Vec::new();
        original
            .encode(
                Decimal::natural_oid(&TypeRegistry::default()).unwrap(),
                &mut buf,
                &TypeRegistry::default(),
            )
            .unwrap();
        let text = std::str::from_utf8(&buf[4..]).unwrap();
        assert_eq!(text, "-123.456");
    }

    #[test]
    fn decimal_nan_text() {
        let result = Decimal::from_text(oid::NUMERIC, b"NaN", &TypeRegistry::default());
        result.unwrap_err();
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

    fn decoded(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Decimal {
        Decimal::from_binary(
            oid::NUMERIC,
            &numeric(weight, sign, dscale, digits),
            &TypeRegistry::default(),
        )
        .unwrap()
    }

    fn encoded_text(decimal: &Decimal) -> String {
        let mut buf = Vec::new();
        decimal
            .encode(oid::NUMERIC, &mut buf, &TypeRegistry::default())
            .unwrap();
        assert_eq!(buf[..4], ((buf.len() - 4) as i32).to_be_bytes());
        String::from_utf8(buf[4..].to_vec()).unwrap()
    }

    #[test]
    fn decimal_binary_decode() {
        let cases: [(i16, u16, u16, &[u16], &str); 12] = [
            (0, NUMERIC_POS, 0, &[], "0"),
            (0, NUMERIC_NEG, 0, &[], "0"),
            (1, NUMERIC_POS, 0, &[1, 2345], "12345"),
            (1, NUMERIC_NEG, 0, &[1, 2345], "-12345"),
            (2, NUMERIC_POS, 0, &[1], "100000000"),
            (2, NUMERIC_POS, 0, &[1, 0, 1], "100000001"),
            (0, NUMERIC_NEG, 2, &[123, 4500], "-123.45"),
            (0, NUMERIC_POS, 3, &[1, 2340], "1.234"),
            (0, NUMERIC_POS, 4, &[9999, 9999], "9999.9999"),
            (-1, NUMERIC_POS, 4, &[1], "0.0001"),
            (-1, NUMERIC_POS, 5, &[1, 2000], "0.00012"),
            (-2, NUMERIC_POS, 8, &[1], "0.00000001"),
        ];
        for (weight, sign, dscale, digits, expected) in cases {
            assert_eq!(
                decoded(weight, sign, dscale, digits).to_string(),
                expected,
                "weight {} sign {:#06x} dscale {} digits {:?}",
                weight,
                sign,
                dscale,
                digits
            );
        }
    }

    #[test]
    fn decimal_binary_decode_boundaries() {
        assert_eq!(
            decoded(
                7,
                NUMERIC_POS,
                0,
                &[7, 9228, 1625, 1426, 4337, 5935, 4395, 335]
            ),
            Decimal::MAX
        );
        assert_eq!(
            decoded(
                7,
                NUMERIC_NEG,
                0,
                &[7, 9228, 1625, 1426, 4337, 5935, 4395, 335]
            ),
            Decimal::MIN
        );
        assert_eq!(
            decoded(-7, NUMERIC_POS, 28, &[1]).to_string(),
            "0.0000000000000000000000000001"
        );
        assert_eq!(
            decoded(
                0,
                NUMERIC_POS,
                28,
                &[7, 9228, 1625, 1426, 4337, 5935, 4395, 335]
            )
            .to_string(),
            "7.9228162514264337593543950335"
        );
    }

    #[test]
    fn decimal_binary_decode_out_of_range() {
        for bytes in [
            numeric(
                7,
                NUMERIC_POS,
                0,
                &[7, 9228, 1625, 1426, 4337, 5935, 4395, 336],
            ),
            numeric(
                7,
                NUMERIC_NEG,
                0,
                &[7, 9228, 1625, 1426, 4337, 5935, 4395, 336],
            ),
            numeric(7, NUMERIC_POS, 0, &[10]),
            numeric(-8, NUMERIC_POS, 29, &[1000]),
            numeric(-8, NUMERIC_POS, 32, &[1]),
            numeric(100, NUMERIC_POS, 0, &[1]),
            numeric(i16::MAX, NUMERIC_POS, 0, &[1]),
            numeric(i16::MIN, NUMERIC_POS, 0, &[1]),
            numeric(39, NUMERIC_POS, 0, &[9999; 40]),
        ] {
            Decimal::from_binary(oid::NUMERIC, &bytes, &TypeRegistry::default()).unwrap_err();
        }
    }

    #[test]
    fn decimal_binary_decode_rejects_out_of_range_digit_anywhere() {
        for digits in [[10000, 1], [1, 10000], [u16::MAX, 0], [0, 12345]] {
            let error = Decimal::from_binary(
                oid::NUMERIC,
                &numeric(1, NUMERIC_POS, 0, &digits),
                &TypeRegistry::default(),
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
            &TypeRegistry::default(),
        )
        .unwrap_err();
    }

    #[test]
    fn decimal_binary_decode_ndigits_exceeds_digit_bytes() {
        for ndigits in [0xFFFF_u16, 0x8000] {
            for digits in [&[][..], &[1], &[1; 0x7FFF]] {
                let mut bytes = numeric(0, NUMERIC_POS, 0, digits);
                bytes[..2].copy_from_slice(&ndigits.to_be_bytes());
                let error = Decimal::from_binary(oid::NUMERIC, &bytes, &TypeRegistry::default())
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
                &TypeRegistry::default(),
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
    fn decimal_binary_decode_special_values() {
        for sign in [NUMERIC_NAN, NUMERIC_PINF, NUMERIC_NINF, 0x8000, 0x0001] {
            Decimal::from_binary(
                oid::NUMERIC,
                &numeric(0, sign, 0, &[]),
                &TypeRegistry::default(),
            )
            .unwrap_err();
        }
    }

    #[test]
    fn decimal_binary_decode_invalid_input() {
        Decimal::from_binary(oid::NUMERIC, &[], &TypeRegistry::default()).unwrap_err();
        Decimal::from_binary(oid::NUMERIC, &[0; 7], &TypeRegistry::default()).unwrap_err();
        Decimal::from_binary(
            oid::NUMERIC,
            &numeric(0, NUMERIC_POS, 0, &[1])[..9],
            &TypeRegistry::default(),
        )
        .unwrap_err();
        Decimal::from_binary(
            oid::NUMERIC,
            &numeric(1, NUMERIC_POS, 0, &[1, 2])[..10],
            &TypeRegistry::default(),
        )
        .unwrap_err();
        Decimal::from_binary(
            oid::INT4,
            &numeric(0, NUMERIC_POS, 0, &[1]),
            &TypeRegistry::default(),
        )
        .unwrap_err();
    }

    #[test]
    fn decimal_binary_decode_matches_text_decode() {
        let cases: [(i16, u16, u16, &[u16], &str); 10] = [
            (0, NUMERIC_POS, 2, &[], "0.00"),
            (0, NUMERIC_POS, 28, &[], "0.0000000000000000000000000000"),
            (0, NUMERIC_POS, 2, &[100], "100.00"),
            (0, NUMERIC_POS, 6, &[1, 5000], "1.500000"),
            (0, NUMERIC_NEG, 6, &[1, 5000], "-1.500000"),
            (-1, NUMERIC_POS, 9, &[1], "0.000100000"),
            (1, NUMERIC_POS, 3, &[1, 0], "10000.000"),
            (0, NUMERIC_NEG, 2, &[123, 4500], "-123.45"),
            (-1, NUMERIC_POS, 5, &[1, 2000], "0.00012"),
            (
                4,
                NUMERIC_POS,
                8,
                &[1234, 5678, 9012, 3456, 7890, 1234, 5678],
                "12345678901234567890.12345678",
            ),
        ];
        for (weight, sign, dscale, digits, text) in cases {
            let binary = decoded(weight, sign, dscale, digits);
            let text_decoded =
                Decimal::from_text(oid::NUMERIC, text.as_bytes(), &TypeRegistry::default())
                    .unwrap();
            assert_eq!(binary, text_decoded);
            assert_eq!(binary.scale(), text_decoded.scale(), "{}", text);
            assert_eq!(binary.to_string(), text);
        }
    }

    #[test]
    fn decimal_binary_decode_keeps_as_much_of_dscale_as_fits() {
        let max_digits: &[u16] = &[7, 9228, 1625, 1426, 4337, 5935, 4395, 335];
        let cases: [(i16, u16, u16, &[u16], &str); 4] = [
            (
                7,
                NUMERIC_POS,
                2,
                max_digits,
                "79228162514264337593543950335",
            ),
            (0, NUMERIC_POS, 40, &[], "0.0000000000000000000000000000"),
            (0, NUMERIC_POS, 40, &[1], "1.0000000000000000000000000000"),
            (0, NUMERIC_POS, 40, &[8], "8.000000000000000000000000000"),
        ];
        for (weight, sign, dscale, digits, expected) in cases {
            let binary = decoded(weight, sign, dscale, digits);
            assert_eq!(binary.to_string(), expected);
        }
    }

    #[test]
    fn decimal_text_decode_invalid_input() {
        for text in [
            &b""[..],
            b"-",
            b"abc",
            b"1.2.3",
            b"Infinity",
            b"-Infinity",
            b"79228162514264337593543950336",
            b"-79228162514264337593543950336",
            b"0.00000000000000000000000000001",
            b"\xFF",
        ] {
            assert!(
                Decimal::from_text(oid::NUMERIC, text, &TypeRegistry::default()).is_err(),
                "accepted {:?}",
                text
            );
        }
        Decimal::from_text(oid::INT4, b"1", &TypeRegistry::default()).unwrap_err();
        Decimal::from_text(oid::FLOAT8, b"1", &TypeRegistry::default()).unwrap_err();
    }

    #[test]
    fn decimal_text_decode_boundaries() {
        assert_eq!(
            Decimal::from_text(
                oid::NUMERIC,
                b"79228162514264337593543950335",
                &TypeRegistry::default()
            )
            .unwrap(),
            Decimal::MAX
        );
        assert_eq!(
            Decimal::from_text(
                oid::NUMERIC,
                b"-79228162514264337593543950335",
                &TypeRegistry::default()
            )
            .unwrap(),
            Decimal::MIN
        );
        let tiny = Decimal::from_text(
            oid::NUMERIC,
            b"0.0000000000000000000000000001",
            &TypeRegistry::default(),
        )
        .unwrap();
        assert_eq!(tiny.scale(), 28);
        assert_eq!(tiny.mantissa(), 1);
        let scaled = Decimal::from_text(oid::NUMERIC, b"1.500", &TypeRegistry::default()).unwrap();
        assert_eq!(scaled.scale(), 3);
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
            assert_eq!(encoded_text(&decimal), text);
            assert_eq!(
                Decimal::from_text(
                    oid::NUMERIC,
                    encoded_text(&decimal).as_bytes(),
                    &TypeRegistry::default()
                )
                .unwrap()
                .scale(),
                decimal.scale()
            );
        }
    }

    #[test]
    fn decimal_encode_wrong_oid() {
        let mut buf = Vec::new();
        for target_oid in [oid::INT8, oid::FLOAT8, oid::TEXT] {
            Decimal::ONE
                .encode(target_oid, &mut buf, &TypeRegistry::default())
                .unwrap_err();
        }
        assert!(buf.is_empty());
    }

    #[test]
    fn decimal_natural_oid() {
        assert_eq!(
            Decimal::natural_oid(&TypeRegistry::default()),
            Some(oid::NUMERIC)
        );
    }
}
