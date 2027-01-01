#[cfg(test)]
#[path = "bigdecimal_tests.rs"]
mod tests;

use bigdecimal::BigDecimal;
use bigdecimal::num_bigint::{BigInt, Sign};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::numeric_util::{
    classify_numeric_text, decode_value_if_numeric_oid, encode_numeric_decimal_digits,
    parse_numeric_binary, split_digit_group_into_decimal_digits,
};
use super::{ConnContext, FromWireValue, ToWireValue};

fn numeric_text_to_big_decimal(bytes: &[u8]) -> Result<BigDecimal, ConversionReason> {
    classify_numeric_text(bytes)?
        .finite_or_out_of_range()?
        .parse()
        .map_err(|_error| ConversionReason::Malformed("invalid decimal"))
}

fn numeric_binary_to_big_decimal(bytes: &[u8]) -> Result<BigDecimal, ConversionReason> {
    let finite = parse_numeric_binary(bytes)?.finite_or_out_of_range()?;
    let display_scale = i64::from(finite.display_scale);
    let digit_groups = finite.decode_digit_groups();

    if digit_groups.len() == 0 {
        return Ok(BigDecimal::new(BigInt::from(0), display_scale));
    }

    let mut decimal_digits = Vec::with_capacity(digit_groups.len() * 4);
    for digit_group in digit_groups {
        decimal_digits.extend_from_slice(&split_digit_group_into_decimal_digits(digit_group?));
    }

    let mut scale = -i64::from(finite.decimal_exponent_of_last_digit_group());
    while scale > display_scale && decimal_digits.len() > 1 && decimal_digits.last() == Some(&0) {
        decimal_digits.pop();
        scale -= 1;
    }

    let sign = if finite.negative {
        Sign::Minus
    } else {
        Sign::Plus
    };
    let unscaled = BigInt::from_radix_be(sign, &decimal_digits, 10)
        .ok_or(ConversionReason::Malformed("invalid NUMERIC digits"))?;
    let decimal = BigDecimal::new(unscaled, scale);

    if scale < display_scale {
        Ok(decimal.with_scale(display_scale))
    } else {
        Ok(decimal)
    }
}

impl FromWireValue<'_> for BigDecimal {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        decode_value_if_numeric_oid(oid, bytes, numeric_text_to_big_decimal)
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
        decode_value_if_numeric_oid(oid, bytes, numeric_binary_to_big_decimal)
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
