#[cfg(test)]
#[path = "fraction_tests.rs"]
mod tests;

use fraction::{BigUint, GenericFraction, Integer, One, Sign, Zero};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::numeric_util::{
    NUMERIC_NAN, NUMERIC_NINF, NUMERIC_PINF, NumericValue, classify_numeric_text,
    decode_value_if_numeric_oid, encode_numeric_decimal_digits, encode_numeric_special,
    parse_numeric_binary,
};
use super::{ConnContext, FromWireValue, ToWireValue};

// Optimization: divide by a large power of 5 first, so that a long number needs fewer divisions.
fn divide_out_factors_of_five(mut value: BigUint, max_factors: u64) -> (BigUint, u64) {
    let mut factors = 0;
    for factors_per_division in [27, 1] {
        let divisor = 5_u64.pow(factors_per_division);
        let factors_per_division = u64::from(factors_per_division);
        while factors_per_division <= max_factors - factors && (&value % divisor).is_zero() {
            value /= divisor;
            factors += factors_per_division;
        }
    }
    (value, factors)
}

// Optimization: cancel out the prime factors 2 and 5 from the numerator and denominator before
// passing them to `fraction` crate types.
fn reduced_fraction_from_integer_and_scale<T>(
    sign: Sign,
    integer: BigUint,
    scale: u32,
) -> Result<GenericFraction<T>, ConversionReason>
where
    T: Clone + Integer + TryFrom<BigUint>,
{
    let (numerator, denominator) = match integer.trailing_zeros() {
        None => (integer, BigUint::one()),
        Some(_) if scale == 0 => (integer, BigUint::one()),
        Some(trailing_zero_bits) => {
            let twos = trailing_zero_bits.min(u64::from(scale)) as u32;
            let (numerator, fives) = divide_out_factors_of_five(integer >> twos, scale.into());
            let denominator = BigUint::from(5_u8).pow(scale - fives as u32) << (scale - twos);
            (numerator, denominator)
        }
    };
    let narrowed = |value: BigUint| {
        T::try_from(value).map_err(|_error| {
            ConversionReason::OutOfRange(
                "NUMERIC value does not fit in the integer type of the fraction",
            )
        })
    };
    Ok(GenericFraction::new_raw_signed(
        sign,
        narrowed(numerator)?,
        narrowed(denominator)?,
    ))
}

fn numeric_text_to_fraction<T>(bytes: &[u8]) -> Result<GenericFraction<T>, ConversionReason>
where
    T: Clone + Integer + TryFrom<BigUint>,
{
    let text = match classify_numeric_text(bytes)? {
        NumericValue::Finite(text) => text,
        NumericValue::NaN => return Ok(GenericFraction::NaN),
        NumericValue::PositiveInfinity => return Ok(GenericFraction::Infinity(Sign::Plus)),
        NumericValue::NegativeInfinity => return Ok(GenericFraction::Infinity(Sign::Minus)),
    };

    let (sign, magnitude) = match text.strip_prefix('-') {
        Some(magnitude) => (Sign::Minus, magnitude),
        None => (Sign::Plus, text),
    };
    let (integer_digits, fraction_digits) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    let digits = [integer_digits, fraction_digits].concat();
    let invalid = || ConversionReason::Malformed("invalid NUMERIC text");

    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let numerator = BigUint::parse_bytes(digits.as_bytes(), 10).ok_or_else(invalid)?;
    let scale = u32::try_from(fraction_digits.len()).map_err(|_error| invalid())?;

    reduced_fraction_from_integer_and_scale(sign, numerator, scale)
}

// Optimization: compute a short number in `u128` instead of a buffer of digits.
fn numeric_binary_to_fraction<T>(bytes: &[u8]) -> Result<GenericFraction<T>, ConversionReason>
where
    T: Clone + Integer + TryFrom<BigUint>,
{
    let finite = match parse_numeric_binary(bytes)? {
        NumericValue::Finite(finite) => finite,
        NumericValue::NaN => return Ok(GenericFraction::NaN),
        NumericValue::PositiveInfinity => return Ok(GenericFraction::Infinity(Sign::Plus)),
        NumericValue::NegativeInfinity => return Ok(GenericFraction::Infinity(Sign::Minus)),
    };

    let sign = if finite.negative {
        Sign::Minus
    } else {
        Sign::Plus
    };
    let (integer, scale) = match finite.to_u128_integer_and_scale(0)? {
        Some((integer, scale)) => (BigUint::from(integer), scale),
        None => (
            BigUint::from_radix_be(&finite.to_decimal_digits()?, 10)
                .ok_or(ConversionReason::Malformed("invalid NUMERIC digits"))?,
            -finite.decimal_exponent_of_last_digit_group(),
        ),
    };
    match u32::try_from(scale) {
        Ok(scale) => reduced_fraction_from_integer_and_scale(sign, integer, scale),
        Err(_) => {
            let omitted_zeros = BigUint::from(10_u8).pow(scale.unsigned_abs());
            reduced_fraction_from_integer_and_scale(sign, integer * omitted_zeros, 0)
        }
    }
}

impl<T> FromWireValue<'_> for GenericFraction<T>
where
    T: Clone + Integer + TryFrom<BigUint>,
{
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        decode_value_if_numeric_oid(oid, bytes, numeric_text_to_fraction)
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
        decode_value_if_numeric_oid(oid, bytes, numeric_binary_to_fraction)
    }
}

impl<T> ToWireValue for GenericFraction<T>
where
    T: Clone + Integer + Into<BigUint>,
{
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::NUMERIC)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        if target_oid != oid::NUMERIC {
            return Err(ValueEncodeError::type_mismatch::<Self>(target_oid));
        }

        match self {
            GenericFraction::NaN => encode_numeric_special(NUMERIC_NAN, buf),
            GenericFraction::Infinity(Sign::Plus) => encode_numeric_special(NUMERIC_PINF, buf),
            GenericFraction::Infinity(Sign::Minus) => encode_numeric_special(NUMERIC_NINF, buf),
            GenericFraction::Rational(sign, ratio) => {
                let numerator: BigUint = ratio.numer().clone().into();
                let denominator: BigUint = ratio.denom().clone().into();

                let twos = denominator.trailing_zeros().unwrap_or(0);
                let (odd_factor, fives) = divide_out_factors_of_five(denominator >> twos, u64::MAX);
                if !odd_factor.is_one() {
                    return Err(ValueEncodeError::precision_loss::<Self>(
                        target_oid,
                        "fraction has no finite decimal representation",
                    ));
                }

                let scale = twos.max(fives);
                let too_large = |_error| {
                    ValueEncodeError::out_of_range::<Self>(
                        target_oid,
                        "fraction scale is too large",
                    )
                };
                let unscaled = numerator
                    * BigUint::from(2_u8).pow(u32::try_from(scale - twos).map_err(too_large)?)
                    * BigUint::from(5_u8).pow(u32::try_from(scale - fives).map_err(too_large)?);
                let scale = i64::try_from(scale).map_err(too_large)?;

                let decimal_digits = unscaled.to_radix_le(10);
                encode_numeric_decimal_digits(
                    *sign == Sign::Minus,
                    decimal_digits.iter().rev().copied(),
                    decimal_digits.len() as i64 - 1 - scale,
                    scale,
                    buf,
                )
                .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))?;
            }
        }
        Ok(())
    }
}
