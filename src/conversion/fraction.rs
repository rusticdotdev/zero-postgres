#[cfg(test)]
#[path = "fraction_tests.rs"]
mod tests;

use fraction::{BigUint, GenericFraction, Integer, One, Sign, Zero};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::numeric_util::{
    NUMERIC_DIGIT_GROUP_BASE, NUMERIC_NAN, NUMERIC_NINF, NUMERIC_PINF, NumericValue,
    classify_numeric_text, decode_value_if_numeric_oid, encode_numeric_decimal_digits,
    encode_numeric_special, parse_numeric_binary,
};
use super::{ConnContext, FromWireValue, ToWireValue};

fn power_of_ten(exponent: u32) -> BigUint {
    BigUint::from(10_u8).pow(exponent)
}

fn reduced_fraction<T>(
    sign: Sign,
    numerator: BigUint,
    denominator: BigUint,
) -> Result<GenericFraction<T>, ConversionReason>
where
    T: Clone + Integer + TryFrom<BigUint>,
{
    let divisor = numerator.gcd(&denominator);
    let narrowed = |value: BigUint| {
        T::try_from(value / &divisor).map_err(|_error| {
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

    reduced_fraction(sign, numerator, power_of_ten(scale))
}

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

    let mut numerator = BigUint::zero();
    for digit_group in finite.decode_digit_groups() {
        numerator = numerator * NUMERIC_DIGIT_GROUP_BASE + digit_group?;
    }

    let sign = if finite.negative {
        Sign::Minus
    } else {
        Sign::Plus
    };
    let exponent = finite.decimal_exponent_of_last_digit_group();
    let power = power_of_ten(exponent.unsigned_abs());
    if exponent >= 0 {
        reduced_fraction(sign, numerator * power, BigUint::one())
    } else {
        reduced_fraction(sign, numerator, power)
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
                let mut odd_factor = denominator >> twos;
                let mut fives = 0_u64;
                let five = BigUint::from(5_u8);
                loop {
                    let (quotient, remainder) = odd_factor.div_rem(&five);
                    if !remainder.is_zero() {
                        break;
                    }
                    odd_factor = quotient;
                    fives += 1;
                }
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
                    * five.pow(u32::try_from(scale - fives).map_err(too_large)?);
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
