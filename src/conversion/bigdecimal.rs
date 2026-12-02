#[cfg(test)]
#[path = "bigdecimal_tests.rs"]
mod tests;

use bigdecimal::BigDecimal;
use bigdecimal::num_bigint::{BigInt, Sign};

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

const NUMERIC_POS: u16 = 0x0000;
const NUMERIC_NEG: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_PINF: u16 = 0xD000;
const NUMERIC_NINF: u16 = 0xF000;
const NBASE: u16 = 10000;
const DEC_DIGITS: i64 = 4;

fn not_representable(value: &str) -> Error {
    Error::Decode(format!("{} cannot be represented as BigDecimal", value))
}

impl FromWireValue<'_> for BigDecimal {
    fn from_text(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        if oid != oid::NUMERIC {
            return Err(Error::Decode(format!(
                "cannot decode oid {} as BigDecimal",
                oid
            )));
        }
        let text = simdutf8::compat::from_utf8(bytes)
            .map_err(|e| Error::Decode(format!("invalid UTF-8: {}", e)))?;

        if matches!(text, "NaN" | "Infinity" | "-Infinity") {
            return Err(not_representable(text));
        }

        text.parse()
            .map_err(|e| Error::Decode(format!("invalid decimal: {}", e)))
    }

    fn from_binary(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        if oid != oid::NUMERIC {
            return Err(Error::Decode(format!(
                "cannot decode oid {} as BigDecimal",
                oid
            )));
        }

        let (header, digit_bytes) = bytes
            .split_first_chunk::<8>()
            .ok_or_else(|| Error::Decode(format!("invalid NUMERIC length: {}", bytes.len())))?;

        let ndigits = u16::from_be_bytes([header[0], header[1]]) as usize;
        let weight = i16::from_be_bytes([header[2], header[3]]);
        let sign = u16::from_be_bytes([header[4], header[5]]);
        let dscale = i64::from(u16::from_be_bytes([header[6], header[7]]));

        let sign = match sign {
            NUMERIC_POS => Sign::Plus,
            NUMERIC_NEG => Sign::Minus,
            NUMERIC_NAN => return Err(not_representable("NaN")),
            NUMERIC_PINF => return Err(not_representable("Infinity")),
            NUMERIC_NINF => return Err(not_representable("-Infinity")),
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

        if digits.is_empty() {
            return Ok(BigDecimal::new(BigInt::from(0), dscale));
        }

        let mut decimal_digits = Vec::with_capacity(ndigits * 4);
        for digit in digits {
            let digit = u16::from_be_bytes(*digit);
            if digit >= NBASE {
                return Err(Error::Decode(format!("invalid NUMERIC digit: {}", digit)));
            }
            decimal_digits.extend_from_slice(&[
                (digit / 1000) as u8,
                (digit / 100 % 10) as u8,
                (digit / 10 % 10) as u8,
                (digit % 10) as u8,
            ]);
        }

        let mut scale = (ndigits as i64 - 1 - i64::from(weight)) * DEC_DIGITS;
        while scale > dscale && decimal_digits.len() > 1 && decimal_digits.last() == Some(&0) {
            decimal_digits.pop();
            scale -= 1;
        }

        let unscaled = BigInt::from_radix_be(sign, &decimal_digits, 10)
            .ok_or_else(|| Error::Decode("invalid NUMERIC digits".into()))?;
        let decimal = BigDecimal::new(unscaled, scale);

        if scale < dscale {
            Ok(decimal.with_scale(dscale))
        } else {
            Ok(decimal)
        }
    }
}

impl ToWireValue for BigDecimal {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::NUMERIC)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, _types: &TypeRegistry) -> Result<()> {
        match target_oid {
            oid::NUMERIC => {
                let scale = self.fractional_digit_count();
                let text = if self.sign() == Sign::NoSign && scale > 0 {
                    format!("0e-{}", scale)
                } else {
                    self.to_string()
                };
                buf.extend_from_slice(&(text.len() as i32).to_be_bytes());
                buf.extend_from_slice(text.as_bytes());
                Ok(())
            }
            _ => Err(Error::type_mismatch(oid::NUMERIC, target_oid)),
        }
    }
}
