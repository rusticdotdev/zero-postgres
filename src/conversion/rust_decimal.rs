//! Decimal type implementation (rust_decimal crate).
//!
//! PostgreSQL NUMERIC uses text format for encoding parameters because:
//! 1. Binary format is complex (base-10000 encoding)
//! 2. Text format is equally efficient (server parses quickly)
//! 3. Preserves full precision through string representation
//!
//! Binary decoding is still supported for receiving results.

use rust_decimal::Decimal;

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

const NUMERIC_POS: u16 = 0x0000;
const NUMERIC_NEG: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_PINF: u16 = 0xD000;
const NUMERIC_NINF: u16 = 0xF000;
const NBASE: i128 = 10000;
const DEC_DIGITS: i32 = 4;

fn out_of_range() -> Error {
    Error::Decode("NUMERIC value cannot be represented as Decimal without precision loss".into())
}

impl FromWireValue<'_> for Decimal {
    fn from_text(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        if oid != oid::NUMERIC {
            return Err(Error::Decode(format!(
                "cannot decode oid {} as Decimal",
                oid
            )));
        }
        let s = simdutf8::compat::from_utf8(bytes)
            .map_err(|e| Error::Decode(format!("invalid UTF-8: {}", e)))?;

        // Handle special values
        if s == "NaN" {
            return Err(Error::Decode("NaN cannot be represented as Decimal".into()));
        }

        Decimal::from_str_exact(s).map_err(|e| Error::Decode(format!("invalid decimal: {}", e)))
    }

    fn from_binary(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        if oid != oid::NUMERIC {
            return Err(Error::Decode(format!(
                "cannot decode oid {} as Decimal",
                oid
            )));
        }

        let (header, digit_bytes) = bytes
            .split_first_chunk::<8>()
            .ok_or_else(|| Error::Decode(format!("invalid NUMERIC length: {}", bytes.len())))?;

        let ndigits = u16::from_be_bytes([header[0], header[1]]) as usize;
        let weight = i16::from_be_bytes([header[2], header[3]]);
        let sign = u16::from_be_bytes([header[4], header[5]]);
        let dscale = u16::from_be_bytes([header[6], header[7]]);

        let negative = match sign {
            NUMERIC_POS => false,
            NUMERIC_NEG => true,
            NUMERIC_NAN => {
                return Err(Error::Decode("NaN cannot be represented as Decimal".into()));
            }
            NUMERIC_PINF => {
                return Err(Error::Decode(
                    "Infinity cannot be represented as Decimal".into(),
                ));
            }
            NUMERIC_NINF => {
                return Err(Error::Decode(
                    "-Infinity cannot be represented as Decimal".into(),
                ));
            }
            _ => {
                return Err(Error::Decode(format!(
                    "invalid NUMERIC sign: {:#06x}",
                    sign
                )));
            }
        };

        let (digits, _) = digit_bytes
            .get(..ndigits * 2)
            .ok_or_else(|| {
                Error::Decode(format!(
                    "invalid NUMERIC length: {} (expected {})",
                    bytes.len(),
                    8 + ndigits * 2
                ))
            })?
            .as_chunks::<2>();

        let Some((last_digit, leading_digits)) = digits.split_last() else {
            return Ok(Decimal::ZERO);
        };

        let mut value: i128 = 0;
        for digit in leading_digits {
            value = value
                .checked_mul(NBASE)
                .and_then(|value| value.checked_add(i128::from(u16::from_be_bytes(*digit))))
                .ok_or_else(out_of_range)?;
        }

        let exponent = (i32::from(weight) - (ndigits as i32 - 1)) * DEC_DIGITS;
        let mut scale = exponent.min(0).unsigned_abs();
        let mut last_digit = i128::from(u16::from_be_bytes(*last_digit));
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
            .ok_or_else(out_of_range)?;

        if exponent > 0 {
            value = 10_i128
                .checked_pow(exponent.unsigned_abs())
                .and_then(|power| value.checked_mul(power))
                .ok_or_else(out_of_range)?;
        }

        if negative {
            value = -value;
        }

        Decimal::try_from_i128_with_scale(value, scale).map_err(|_error| out_of_range())
    }
}

impl ToWireValue for Decimal {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::NUMERIC)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, _types: &TypeRegistry) -> Result<()> {
        match target_oid {
            oid::NUMERIC => {
                let text = self.to_string();
                buf.extend_from_slice(&(text.len() as i32).to_be_bytes());
                buf.extend_from_slice(text.as_bytes());
                Ok(())
            }
            _ => Err(Error::type_mismatch(oid::NUMERIC, target_oid)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
