#[cfg(test)]
#[path = "bigdecimal_tests.rs"]
mod tests;

use bigdecimal::BigDecimal;
use bigdecimal::num_bigint::{BigInt, Sign};

use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::numeric_util::encode_numeric_decimal_digits;
use super::{ConnContext, FromWireValue, ToWireValue};

const NUMERIC_POS: u16 = 0x0000;
const NUMERIC_NEG: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_PINF: u16 = 0xD000;
const NUMERIC_NINF: u16 = 0xF000;
const NBASE: u16 = 10000;
const DEC_DIGITS: i64 = 4;

impl FromWireValue<'_> for BigDecimal {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::NUMERIC {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let text = simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))?;

        match text {
            "NaN" => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "NaN cannot be represented as BigDecimal",
                ));
            }
            "Infinity" => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "Infinity cannot be represented as BigDecimal",
                ));
            }
            "-Infinity" => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "-Infinity cannot be represented as BigDecimal",
                ));
            }
            _ => {}
        }

        text.parse()
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid decimal"))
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
        let dscale = i64::from(u16::from_be_bytes([header[6], header[7]]));

        let sign = match sign {
            NUMERIC_POS => Sign::Plus,
            NUMERIC_NEG => Sign::Minus,
            NUMERIC_NAN => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "NaN cannot be represented as BigDecimal",
                ));
            }
            NUMERIC_PINF => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "Infinity cannot be represented as BigDecimal",
                ));
            }
            NUMERIC_NINF => {
                return Err(ValueDecodeError::out_of_range::<Self>(
                    oid,
                    "-Infinity cannot be represented as BigDecimal",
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

        if digits.is_empty() {
            return Ok(BigDecimal::new(BigInt::from(0), dscale));
        }

        let mut decimal_digits = Vec::with_capacity(ndigits * 4);
        for digit in digits {
            let digit = u16::from_be_bytes(*digit);
            if digit >= NBASE {
                return Err(ValueDecodeError::malformed::<Self>(
                    oid,
                    "invalid NUMERIC digit",
                ));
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
            .ok_or_else(|| ValueDecodeError::malformed::<Self>(oid, "invalid NUMERIC digits"))?;
        let decimal = BigDecimal::new(unscaled, scale);

        if scale < dscale {
            Ok(decimal.with_scale(dscale))
        } else {
            Ok(decimal)
        }
    }
}

impl ToWireValue for BigDecimal {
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
                let (unscaled, scale) = self.as_bigint_and_scale();
                let decimal_digits = unscaled.magnitude().to_radix_le(10);
                encode_numeric_decimal_digits(
                    unscaled.sign() == Sign::Minus,
                    decimal_digits.iter().rev().copied(),
                    (decimal_digits.len() as i64 - 1).saturating_sub(scale),
                    scale.max(0),
                    buf,
                )
                .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}
