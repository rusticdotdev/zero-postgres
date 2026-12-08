#[cfg(test)]
#[path = "fraction_tests.rs"]
mod tests;

use fraction::{BigUint, GenericFraction, Integer, One, Sign, Zero};

use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

const NUMERIC_POS: u16 = 0x0000;
const NUMERIC_NEG: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_PINF: u16 = 0xD000;
const NUMERIC_NINF: u16 = 0xF000;
const NBASE: u16 = 10000;
const DEC_DIGITS: i32 = 4;

fn power_of_ten(exponent: u32) -> BigUint {
    BigUint::from(10_u8).pow(exponent)
}

fn reduced_fraction<T>(
    oid: Oid,
    sign: Sign,
    numerator: BigUint,
    denominator: BigUint,
) -> Result<GenericFraction<T>, ValueDecodeError>
where
    T: Clone + Integer + TryFrom<BigUint>,
{
    let divisor = numerator.gcd(&denominator);
    let narrowed = |value: BigUint| {
        T::try_from(value / &divisor).map_err(|_error| {
            ValueDecodeError::out_of_range::<GenericFraction<T>>(
                oid,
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

impl<T> FromWireValue<'_> for GenericFraction<T>
where
    T: Clone + Integer + TryFrom<BigUint>,
{
    fn from_text(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self, ValueDecodeError> {
        if oid != oid::NUMERIC {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let text = simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))?;

        match text {
            "NaN" => return Ok(GenericFraction::NaN),
            "Infinity" => return Ok(GenericFraction::Infinity(Sign::Plus)),
            "-Infinity" => return Ok(GenericFraction::Infinity(Sign::Minus)),
            _ => {}
        }

        let (sign, magnitude) = match text.strip_prefix('-') {
            Some(magnitude) => (Sign::Minus, magnitude),
            None => (Sign::Plus, text),
        };
        let (integer_digits, fraction_digits) =
            magnitude.split_once('.').unwrap_or((magnitude, ""));
        let digits = [integer_digits, fraction_digits].concat();
        let invalid = || ValueDecodeError::malformed::<Self>(oid, "invalid NUMERIC text");

        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(invalid());
        }
        let numerator = BigUint::parse_bytes(digits.as_bytes(), 10).ok_or_else(invalid)?;
        let scale = u32::try_from(fraction_digits.len()).map_err(|_error| invalid())?;

        reduced_fraction(oid, sign, numerator, power_of_ten(scale))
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

        let sign = match sign {
            NUMERIC_POS => Sign::Plus,
            NUMERIC_NEG => Sign::Minus,
            NUMERIC_NAN => return Ok(GenericFraction::NaN),
            NUMERIC_PINF => return Ok(GenericFraction::Infinity(Sign::Plus)),
            NUMERIC_NINF => return Ok(GenericFraction::Infinity(Sign::Minus)),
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

        let mut numerator = BigUint::zero();
        for digit in digits {
            let digit = u16::from_be_bytes(*digit);
            if digit >= NBASE {
                return Err(ValueDecodeError::malformed::<Self>(
                    oid,
                    "invalid NUMERIC digit",
                ));
            }
            numerator = numerator * NBASE + digit;
        }

        let exponent = (i32::from(weight) - (ndigits as i32 - 1)) * DEC_DIGITS;
        let power = power_of_ten(exponent.unsigned_abs());
        if exponent >= 0 {
            reduced_fraction(oid, sign, numerator * power, BigUint::one())
        } else {
            reduced_fraction(oid, sign, numerator, power)
        }
    }
}

impl<T> ToWireValue for GenericFraction<T>
where
    T: Clone + Integer + Into<BigUint>,
{
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::NUMERIC)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _types: &TypeRegistry,
    ) -> Result<(), ValueEncodeError> {
        if target_oid != oid::NUMERIC {
            return Err(ValueEncodeError::type_mismatch::<Self>(target_oid));
        }

        let text = match self {
            GenericFraction::NaN => "NaN".to_string(),
            GenericFraction::Infinity(Sign::Plus) => "Infinity".to_string(),
            GenericFraction::Infinity(Sign::Minus) => "-Infinity".to_string(),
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
                let scale = usize::try_from(scale).map_err(too_large)?;

                let digits = unscaled.to_string();
                let mut text = String::with_capacity(digits.len().max(scale) + 3);
                if *sign == Sign::Minus && !unscaled.is_zero() {
                    text.push('-');
                }
                if scale == 0 {
                    text.push_str(&digits);
                } else {
                    let padded = format!("{:0>width$}", digits, width = scale + 1);
                    let (integer_digits, fraction_digits) = padded.split_at(padded.len() - scale);
                    text.push_str(integer_digits);
                    text.push('.');
                    text.push_str(fraction_digits);
                }
                text
            }
        };

        buf.extend_from_slice(&(text.len() as i32).to_be_bytes());
        buf.extend_from_slice(text.as_bytes());
        Ok(())
    }
}
