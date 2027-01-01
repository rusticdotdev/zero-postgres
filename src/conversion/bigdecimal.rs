#[cfg(test)]
#[path = "bigdecimal_tests.rs"]
mod tests;

use bigdecimal::BigDecimal;
use bigdecimal::num_bigint::{BigInt, BigUint, Sign};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::numeric_util::{
    ENCODE_NUMERIC_UNSCALED_LIMIT, NUMERIC_DSCALE_MAX, classify_numeric_text,
    decode_value_if_numeric_oid, encode_numeric_decimal_digits, encode_numeric_unscaled,
    parse_numeric_binary,
};
use super::{ConnContext, FromWireValue, ToWireValue};

const MAX_SCALE: i64 = NUMERIC_DSCALE_MAX as i64;

fn numeric_text_to_big_decimal(bytes: &[u8]) -> Result<BigDecimal, ConversionReason> {
    classify_numeric_text(bytes)?
        .finite_or_out_of_range()?
        .parse()
        .map_err(|_error| ConversionReason::Malformed("invalid decimal"))
}

// Optimization: compute a short number in `u128` instead of a buffer of digits.
fn numeric_binary_to_big_decimal(bytes: &[u8]) -> Result<BigDecimal, ConversionReason> {
    let finite = parse_numeric_binary(bytes)?.finite_or_out_of_range()?;
    let sign = if finite.negative {
        Sign::Minus
    } else {
        Sign::Plus
    };
    if let Some((integer, scale)) = finite.to_u128_integer_padded_to_display_scale()? {
        let integer = BigInt::from_biguint(sign, BigUint::from(integer));
        return Ok(BigDecimal::new(integer, i64::from(scale)));
    }

    let display_scale = i64::from(finite.display_scale);
    let mut decimal_digits = finite.to_decimal_digits()?;
    let mut scale = -i64::from(finite.decimal_exponent_of_last_digit_group());
    while scale > display_scale && decimal_digits.len() > 1 && decimal_digits.last() == Some(&0) {
        decimal_digits.pop();
        scale -= 1;
    }

    let integer = BigInt::from_radix_be(sign, &decimal_digits, 10)
        .ok_or(ConversionReason::Malformed("invalid NUMERIC digits"))?;
    let decimal = BigDecimal::new(integer, scale);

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

    // Optimization: encode a short number from `u128` instead of a buffer of digits.
    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::NUMERIC => {
                let (unscaled, scale) = self.as_bigint_and_scale();
                let negative = unscaled.sign() == Sign::Minus;
                if let (Ok(unscaled @ 0..ENCODE_NUMERIC_UNSCALED_LIMIT), 0..=MAX_SCALE) =
                    (u128::try_from(unscaled.magnitude()), scale)
                {
                    encode_numeric_unscaled(negative, unscaled, -(scale as i32), scale as u16, buf);
                    return Ok(());
                }
                let decimal_digits = unscaled.magnitude().to_radix_le(10);
                encode_numeric_decimal_digits(
                    negative,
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
