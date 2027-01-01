use core::fmt::Write;
use core::num::IntErrorKind;
use core::str::FromStr;

use arrayvec::ArrayString;

use crate::error::{ConversionReason, ValueDecodeError};
use crate::protocol::types::{Oid, oid};

// NUMERIC sign constants
pub(super) const NUMERIC_POS: u16 = 0x0000;
pub(super) const NUMERIC_NEG: u16 = 0x4000;
pub(super) const NUMERIC_NAN: u16 = 0xC000;
pub(super) const NUMERIC_PINF: u16 = 0xD000;
pub(super) const NUMERIC_NINF: u16 = 0xF000;

pub(super) const NUMERIC_DSCALE_MAX: u16 = 0x3FFF;
const NUMERIC_HEADER_SIZE: usize = 12;
const NUMERIC_INVALID_SYNTAX: &str = "invalid input syntax for type numeric";
const NUMERIC_VALUE_OVERFLOW: &str = "value overflows numeric format";

const F64_MIDPOINT_MAX_SIGNIFICANT_DIGITS: usize = 768;
const NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS: usize = 4;
const NUMERIC_DIGIT_GROUP_BASE: u16 = 10000;
const NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS: usize =
    (F64_MIDPOINT_MAX_SIGNIFICANT_DIGITS + NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS - 1)
        .div_ceil(NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS);
const NUMERIC_SCIENTIFIC_TEXT_CAPACITY: usize = 1
    + 2
    + NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS * NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS
    + 1
    + 1
    + 1
    + 6;

const POWERS_OF_TEN_U128: [u128; 39] = {
    let mut powers = [1; 39];
    let mut exponent = 1;
    while exponent < powers.len() {
        powers[exponent] = powers[exponent - 1] * 10;
        exponent += 1;
    }
    powers
};
const POWERS_OF_TEN_F64: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];
const F64_MAX_EXACT_INTEGER: u128 = 1 << f64::MANTISSA_DIGITS;

pub(super) enum NumericValue<T> {
    Finite(T),
    NaN,
    PositiveInfinity,
    NegativeInfinity,
}

impl<T> NumericValue<T> {
    pub(super) fn finite_or_out_of_range(self) -> Result<T, ConversionReason> {
        match self {
            NumericValue::Finite(finite) => Ok(finite),
            NumericValue::NaN => Err(ConversionReason::OutOfRange(
                "NaN cannot be represented in the target type",
            )),
            NumericValue::PositiveInfinity => Err(ConversionReason::OutOfRange(
                "Infinity cannot be represented in the target type",
            )),
            NumericValue::NegativeInfinity => Err(ConversionReason::OutOfRange(
                "-Infinity cannot be represented in the target type",
            )),
        }
    }
}

pub(super) struct FiniteNumericBinary<'a> {
    pub(super) negative: bool,
    weight: i16,
    pub(super) display_scale: u16,
    undecoded_digit_groups: &'a [[u8; 2]],
}

impl FiniteNumericBinary<'_> {
    fn decode_digit_groups(&self) -> impl Iterator<Item = Result<u16, ConversionReason>> {
        self.undecoded_digit_groups
            .iter()
            .copied()
            .map(decode_numeric_digit_group)
    }

    pub(super) fn to_decimal_digits(&self) -> Result<Vec<u8>, ConversionReason> {
        let mut decimal_digits = Vec::with_capacity(
            self.undecoded_digit_groups.len() * NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS,
        );
        for digit_group in self.decode_digit_groups() {
            decimal_digits.extend_from_slice(&split_digit_group_into_decimal_digits(digit_group?));
        }
        Ok(decimal_digits)
    }

    #[inline]
    pub(super) fn to_u128_integer_and_scale(
        &self,
        minimum_scale: i32,
    ) -> Result<Option<(u128, i32)>, ConversionReason> {
        const U64_DIGIT_GROUPS: usize = 4;
        let digit_groups = self.undecoded_digit_groups;
        if digit_groups.is_empty() {
            return Ok(Some((0, minimum_scale)));
        }
        if digit_groups.len() > 2 * U64_DIGIT_GROUPS {
            return Ok(None);
        }

        let (high_groups, low_groups) =
            digit_groups.split_at(digit_groups.len().saturating_sub(U64_DIGIT_GROUPS));
        let high = join_digit_groups_into_u64(high_groups)?;
        let mut low = join_digit_groups_into_u64(low_groups)?;
        let mut low_decimal_digits = low_groups.len() * NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS;
        let mut scale = -self.decimal_exponent_of_last_digit_group();
        while scale > minimum_scale && low_decimal_digits > 0 && low.is_multiple_of(10) {
            low /= 10;
            low_decimal_digits -= 1;
            scale -= 1;
        }

        let integer = match high {
            0 => u128::from(low),
            _ => u128::from(high) * POWERS_OF_TEN_U128[low_decimal_digits] + u128::from(low),
        };
        Ok(Some((integer, scale)))
    }

    #[inline]
    pub(super) fn to_u128_integer_padded_to_display_scale(
        &self,
    ) -> Result<Option<(u128, u32)>, ConversionReason> {
        let display_scale = i32::from(self.display_scale);
        let Some((integer, scale)) = self.to_u128_integer_and_scale(display_scale)? else {
            return Ok(None);
        };
        let padded_scale = scale.max(display_scale);
        let padded = match padded_scale - scale {
            0 => Some(integer),
            omitted_zeros => POWERS_OF_TEN_U128
                .get(omitted_zeros as usize)
                .and_then(|&power| integer.checked_mul(power)),
        };
        Ok(padded.map(|padded_integer| (padded_integer, padded_scale as u32)))
    }

    #[inline]
    fn to_correctly_rounded_f64_if_short(&self) -> Result<Option<f64>, ConversionReason> {
        let Some((integer @ 0..=F64_MAX_EXACT_INTEGER, scale)) =
            self.to_u128_integer_and_scale(i32::from(self.display_scale))?
        else {
            return Ok(None);
        };
        let Some(&power) = POWERS_OF_TEN_F64.get(scale.unsigned_abs() as usize) else {
            return Ok(None);
        };
        let integer = integer as u64 as f64;
        let magnitude = if scale >= 0 {
            integer / power
        } else {
            integer * power
        };
        Ok(Some(if self.negative { -magnitude } else { magnitude }))
    }

    pub(super) fn decimal_exponent_of_last_digit_group(&self) -> i32 {
        (i32::from(self.weight) + 1 - self.undecoded_digit_groups.len() as i32)
            * NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS as i32
    }
}

#[inline]
pub(super) fn decode_value_if_numeric_oid<T>(
    oid: Oid,
    bytes: &[u8],
    decode_value: impl FnOnce(&[u8]) -> Result<T, ConversionReason>,
) -> Result<T, ValueDecodeError> {
    match oid {
        oid::NUMERIC => {
            decode_value(bytes).map_err(|reason| ValueDecodeError::new::<T>(oid, reason))
        }
        _ => Err(ValueDecodeError::type_mismatch::<T>(oid)),
    }
}

#[inline]
pub(super) fn classify_numeric_text(bytes: &[u8]) -> Result<NumericValue<&str>, ConversionReason> {
    let text = simdutf8::compat::from_utf8(bytes)
        .map_err(|_error| ConversionReason::Malformed("invalid UTF-8"))?;
    Ok(match text {
        "NaN" => NumericValue::NaN,
        "Infinity" => NumericValue::PositiveInfinity,
        "-Infinity" => NumericValue::NegativeInfinity,
        _ => NumericValue::Finite(text),
    })
}

#[inline]
pub(super) fn parse_numeric_binary(
    bytes: &[u8],
) -> Result<NumericValue<FiniteNumericBinary<'_>>, ConversionReason> {
    let invalid_length = || ConversionReason::Malformed("invalid NUMERIC length");
    let (header, digit_bytes) = bytes.split_first_chunk::<8>().ok_or_else(invalid_length)?;

    let ndigits = u16::from_be_bytes([header[0], header[1]]) as usize;
    let weight = i16::from_be_bytes([header[2], header[3]]);
    let sign = u16::from_be_bytes([header[4], header[5]]);
    let display_scale = u16::from_be_bytes([header[6], header[7]]);

    match sign {
        NUMERIC_POS | NUMERIC_NEG => {
            let (undecoded_digit_groups, _) = digit_bytes
                .get(..ndigits * 2)
                .ok_or_else(invalid_length)?
                .as_chunks::<2>();
            Ok(NumericValue::Finite(FiniteNumericBinary {
                negative: sign == NUMERIC_NEG,
                weight,
                display_scale,
                undecoded_digit_groups,
            }))
        }
        NUMERIC_NAN => Ok(NumericValue::NaN),
        NUMERIC_PINF => Ok(NumericValue::PositiveInfinity),
        NUMERIC_NINF => Ok(NumericValue::NegativeInfinity),
        _ => Err(ConversionReason::Malformed("invalid NUMERIC sign")),
    }
}

#[inline]
fn join_digit_groups_into_u64(digit_groups: &[[u8; 2]]) -> Result<u64, ConversionReason> {
    digit_groups.iter().try_fold(0, |value, &digit_group| {
        Ok(value * u64::from(NUMERIC_DIGIT_GROUP_BASE)
            + u64::from(decode_numeric_digit_group(digit_group)?))
    })
}

#[inline]
fn decode_numeric_digit_group(bytes: [u8; 2]) -> Result<u16, ConversionReason> {
    match u16::from_be_bytes(bytes) {
        digit_group @ 0..NUMERIC_DIGIT_GROUP_BASE => Ok(digit_group),
        _ => Err(ConversionReason::Malformed("invalid NUMERIC digit")),
    }
}

fn split_digit_group_into_decimal_digits(
    digit_group: u16,
) -> [u8; NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS] {
    [
        (digit_group / 1000) as u8,
        (digit_group / 100 % 10) as u8,
        (digit_group / 10 % 10) as u8,
        (digit_group % 10) as u8,
    ]
}

/// Converts PostgreSQL NUMERIC binary encoding to String.
///
/// Based on PostgreSQL's `get_str_from_var()` from `numeric.c`:
/// <https://github.com/postgres/postgres/blob/master/src/backend/utils/adt/numeric.c>
///
/// Binary format:
/// - 2 bytes: ndigits (number of base-10000 digits)
/// - 2 bytes: weight (position of first digit relative to decimal point)
/// - 2 bytes: sign (0x0000=positive, 0x4000=negative, 0xC000=NaN, 0xD000=+Inf, 0xF000=-Inf)
/// - 2 bytes: dscale (display scale)
/// - ndigits * 2 bytes: digits (each 0-9999 in base 10000)
pub fn numeric_to_string(bytes: &[u8]) -> Result<String, ConversionReason> {
    let finite = match parse_numeric_binary(bytes)? {
        NumericValue::Finite(finite) => finite,
        NumericValue::NaN => return Ok("NaN".to_string()),
        NumericValue::PositiveInfinity => return Ok("Infinity".to_string()),
        NumericValue::NegativeInfinity => return Ok("-Infinity".to_string()),
    };
    for digit_group in finite.decode_digit_groups() {
        digit_group?;
    }

    let weight = i32::from(finite.weight);
    let dscale = usize::from(finite.display_scale);
    let integer_groups = (weight + 1).max(0) as usize;
    let decimal_digits_of_group = |index: i32| {
        let digit_group = usize::try_from(index)
            .ok()
            .and_then(|index| finite.undecoded_digit_groups.get(index))
            .map_or(0, |&digit_group| u16::from_be_bytes(digit_group));
        split_digit_group_into_decimal_digits(digit_group).map(|digit| char::from(b'0' + digit))
    };

    let mut result = String::with_capacity(
        "-0.".len() + (integer_groups + 1) * NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS + dscale,
    );
    if finite.negative && !finite.undecoded_digit_groups.is_empty() {
        result.push('-');
    }

    match integer_groups {
        0 => result.push('0'),
        _ if finite.undecoded_digit_groups.is_empty() => result.push('0'),
        _ => {
            let first_group = decimal_digits_of_group(0);
            let leading_zeros = first_group
                .iter()
                .take(NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS - 1)
                .take_while(|&&digit| digit == '0')
                .count();
            result.extend(&first_group[leading_zeros..]);
            for index in 1..=weight {
                result.extend(decimal_digits_of_group(index));
            }
        }
    }

    if dscale > 0 {
        result.push('.');
        let length = result.len() + dscale;
        for offset in 1..=dscale.div_ceil(NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS) as i32 {
            result.extend(decimal_digits_of_group(weight + offset));
        }
        result.truncate(length);
    }

    Ok(result)
}

fn write_numeric_scientific_text(
    finite: &FiniteNumericBinary<'_>,
    text: &mut ArrayString<NUMERIC_SCIENTIFIC_TEXT_CAPACITY>,
) -> Result<(), ConversionReason> {
    let mut significant_groups = finite.undecoded_digit_groups;
    let mut exponent = (i32::from(finite.weight) + 1) * 4;
    while let Some(([0, 0], rest)) = significant_groups.split_first()
        && !rest.is_empty()
    {
        significant_groups = rest;
        exponent -= 4;
    }

    let (groups_within_cap, groups_beyond_cap) = significant_groups
        .split_at_checked(NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS)
        .unwrap_or((significant_groups, &[]));
    let text_too_long = |_| ConversionReason::Malformed("NUMERIC text too long");

    text.write_str(if finite.negative { "-0." } else { "0." })
        .map_err(text_too_long)?;

    for &undecoded_digit_group in groups_within_cap {
        let digit_group = decode_numeric_digit_group(undecoded_digit_group)?;
        for decimal_digit in split_digit_group_into_decimal_digits(digit_group) {
            text.write_char(char::from(b'0' + decimal_digit))
                .map_err(text_too_long)?;
        }
    }

    if groups_beyond_cap
        .as_flattened()
        .iter()
        .any(|&byte| byte != 0)
    {
        text.write_char('1').map_err(text_too_long)?;
    }

    write!(text, "e{exponent:+07}").map_err(text_too_long)
}

pub(super) fn numeric_text_to_float<F>(
    bytes: &[u8],
    overflow_description: &'static str,
) -> Result<F, ConversionReason>
where
    F: FromStr + Into<f64> + Copy,
{
    let text = simdutf8::compat::from_utf8(bytes)
        .map_err(|_error| ConversionReason::Malformed("invalid UTF-8"))?;
    parse_float_rejecting_overflow(text, overflow_description)
}

fn finite_numeric_to_float_through_text<F>(
    finite: &FiniteNumericBinary<'_>,
    overflow_description: &'static str,
) -> Result<F, ConversionReason>
where
    F: FromStr + Into<f64> + Copy,
{
    let mut text = ArrayString::<NUMERIC_SCIENTIFIC_TEXT_CAPACITY>::new();
    write_numeric_scientific_text(finite, &mut text)?;
    parse_float_rejecting_overflow(&text, overflow_description)
}

fn parse_float_rejecting_overflow<F>(
    text: &str,
    overflow_description: &'static str,
) -> Result<F, ConversionReason>
where
    F: FromStr + Into<f64> + Copy,
{
    let value = text
        .parse::<F>()
        .map_err(|_error| ConversionReason::Malformed("invalid NUMERIC text"))?;
    if value.into().is_infinite() && text.bytes().any(|byte| byte.is_ascii_digit()) {
        return Err(ConversionReason::OutOfRange(overflow_description));
    }
    Ok(value)
}

/// Decode PostgreSQL NUMERIC binary format to f64.
// Optimization: compute a short number as integer / 10^scale, instead of through text.
pub fn numeric_to_f64(bytes: &[u8]) -> Result<f64, ConversionReason> {
    match parse_numeric_binary(bytes)? {
        NumericValue::Finite(finite) if finite.undecoded_digit_groups.is_empty() => Ok(0.0),
        NumericValue::Finite(finite) => match finite.to_correctly_rounded_f64_if_short()? {
            Some(value) => Ok(value),
            _ => finite_numeric_to_float_through_text(&finite, "NUMERIC value overflows f64"),
        },
        NumericValue::NaN => Ok(f64::NAN),
        NumericValue::PositiveInfinity => Ok(f64::INFINITY),
        NumericValue::NegativeInfinity => Ok(f64::NEG_INFINITY),
    }
}

fn is_halfway_between_adjacent_f32(value: f64) -> bool {
    const DISCARDED_BITS: u32 = f64::MANTISSA_DIGITS - f32::MANTISSA_DIGITS;
    value.to_bits() % (1 << DISCARDED_BITS) == 1 << (DISCARDED_BITS - 1)
}

/// Decode PostgreSQL NUMERIC binary format to f32.
// Optimization: compute a short number as `f64` and cast to `f32`, instead of through text.
pub fn numeric_to_f32(bytes: &[u8]) -> Result<f32, ConversionReason> {
    match parse_numeric_binary(bytes)? {
        NumericValue::Finite(finite) if finite.undecoded_digit_groups.is_empty() => Ok(0.0),
        NumericValue::Finite(finite) => match finite.to_correctly_rounded_f64_if_short()? {
            Some(value) if !is_halfway_between_adjacent_f32(value) => Ok(value as f32),
            _ => finite_numeric_to_float_through_text(&finite, "NUMERIC value overflows f32"),
        },
        NumericValue::NaN => Ok(f32::NAN),
        NumericValue::PositiveInfinity => Ok(f32::INFINITY),
        NumericValue::NegativeInfinity => Ok(f32::NEG_INFINITY),
    }
}

fn numeric_header(
    ndigits: usize,
    weight: i16,
    sign: u16,
    dscale: u16,
) -> [u8; NUMERIC_HEADER_SIZE] {
    let length = ((NUMERIC_HEADER_SIZE - 4 + 2 * ndigits) as i32).to_be_bytes();
    let ndigits = (ndigits as u16).to_be_bytes();
    let weight = weight.to_be_bytes();
    let sign = sign.to_be_bytes();
    let dscale = dscale.to_be_bytes();
    [
        length[0], length[1], length[2], length[3], ndigits[0], ndigits[1], weight[0], weight[1],
        sign[0], sign[1], dscale[0], dscale[1],
    ]
}

fn numeric_dscale(dscale: i64) -> Result<u16, ConversionReason> {
    u16::try_from(dscale)
        .ok()
        .filter(|&dscale| dscale <= NUMERIC_DSCALE_MAX)
        .ok_or(ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW))
}

fn numeric_weight(weight: i64) -> Result<i16, ConversionReason> {
    i16::try_from(weight).map_err(|_error| ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW))
}

pub(super) fn encode_numeric_special(sign: u16, buf: &mut Vec<u8>) {
    buf.extend_from_slice(&numeric_header(0, 0, sign, 0));
}

pub(super) fn encode_numeric_decimal_digits(
    negative: bool,
    decimal_digits: impl Iterator<Item = u8>,
    dweight: i64,
    dscale: i64,
    buf: &mut Vec<u8>,
) -> Result<(), ConversionReason> {
    const DEC_DIGITS: i64 = NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS as i64;

    let dscale = numeric_dscale(dscale)?;
    let mut weight = dweight.div_euclid(DEC_DIGITS);
    let offset = (DEC_DIGITS - 1 - dweight.rem_euclid(DEC_DIGITS)) as u32;

    let start = buf.len();
    let (lower, upper) = decimal_digits.size_hint();
    buf.reserve(
        NUMERIC_HEADER_SIZE
            + 2 * (upper.unwrap_or(lower) + offset as usize)
                .div_ceil(NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS),
    );
    buf.extend_from_slice(&[0; NUMERIC_HEADER_SIZE]);
    let digits_start = buf.len();

    let mut group = 0_u32;
    let mut group_decimal_digits = offset;
    decimal_digits.for_each(|decimal_digit| {
        group = group * 10 + u32::from(decimal_digit);
        group_decimal_digits += 1;
        if group_decimal_digits == NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS as u32 {
            match (group, buf.len() == digits_start) {
                (0, true) => weight -= 1,
                _ => buf.extend_from_slice(&(group as u16).to_be_bytes()),
            }
            group = 0;
            group_decimal_digits = 0;
        }
    });
    if group != 0 {
        group *= 10_u32.pow(NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS as u32 - group_decimal_digits);
        buf.extend_from_slice(&(group as u16).to_be_bytes());
    }
    while buf.len() > digits_start && buf.ends_with(&[0, 0]) {
        buf.truncate(buf.len() - 2);
    }

    let ndigits = (buf.len() - digits_start) / 2;
    let header = match ndigits {
        0 => numeric_header(0, 0, NUMERIC_POS, dscale),
        _ => match (numeric_weight(weight), negative) {
            (Ok(weight), false) => numeric_header(ndigits, weight, NUMERIC_POS, dscale),
            (Ok(weight), true) => numeric_header(ndigits, weight, NUMERIC_NEG, dscale),
            (Err(reason), _) => {
                buf.truncate(start);
                return Err(reason);
            }
        },
    };
    buf[start..digits_start].copy_from_slice(&header);
    Ok(())
}

fn ascii_digit_group(decimal_digits: &[u8; NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS]) -> u16 {
    const ASCII_ZERO_GROUP: u16 = b'0' as u16 * 1111;
    u16::from(decimal_digits[0]) * 1000
        + u16::from(decimal_digits[1]) * 100
        + u16::from(decimal_digits[2]) * 10
        + u16::from(decimal_digits[3])
        - ASCII_ZERO_GROUP
}

fn ascii_digits_value(decimal_digits: &[u8]) -> u16 {
    decimal_digits.iter().fold(0, |value, &decimal_digit| {
        value * 10 + u16::from(decimal_digit - b'0')
    })
}

fn encode_numeric_ascii_digits(
    negative: bool,
    integer: &[u8],
    fraction: &[u8],
    buf: &mut Vec<u8>,
) -> Result<(), ConversionReason> {
    const DEC_DIGITS: usize = NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS;
    const ZERO_GROUP: &[u8; DEC_DIGITS] = b"0000";

    let dscale = numeric_dscale(fraction.len() as i64)?;
    let integer = &integer[integer
        .iter()
        .position(|&decimal_digit| decimal_digit != b'0')
        .unwrap_or(integer.len())..];
    let fraction = &fraction[..fraction
        .iter()
        .rposition(|&decimal_digit| decimal_digit != b'0')
        .map_or(0, |last| last + 1)];

    let (weight, integer, fraction) = match (integer.is_empty(), fraction.is_empty()) {
        (true, true) => {
            buf.extend_from_slice(&numeric_header(0, 0, NUMERIC_POS, dscale));
            return Ok(());
        }
        (true, false) => {
            let zero_groups = fraction
                .as_chunks::<DEC_DIGITS>()
                .0
                .iter()
                .take_while(|group| *group == ZERO_GROUP)
                .count();
            (
                -(zero_groups as i64) - 1,
                integer,
                &fraction[zero_groups * DEC_DIGITS..],
            )
        }
        (false, true) => {
            let zero_groups = integer
                .as_rchunks::<DEC_DIGITS>()
                .1
                .iter()
                .rev()
                .take_while(|group| *group == ZERO_GROUP)
                .count();
            (
                integer.len().div_ceil(DEC_DIGITS) as i64 - 1,
                &integer[..integer.len() - zero_groups * DEC_DIGITS],
                fraction,
            )
        }
        (false, false) => (
            integer.len().div_ceil(DEC_DIGITS) as i64 - 1,
            integer,
            fraction,
        ),
    };
    let weight = numeric_weight(weight)?;
    let sign = match negative {
        true => NUMERIC_NEG,
        false => NUMERIC_POS,
    };

    let (integer_head, integer_groups) = integer.as_rchunks::<DEC_DIGITS>();
    let (fraction_groups, fraction_tail) = fraction.as_chunks::<DEC_DIGITS>();
    let head_groups = usize::from(!integer_head.is_empty());
    let tail_groups = usize::from(!fraction_tail.is_empty());
    let ndigits = head_groups + integer_groups.len() + fraction_groups.len() + tail_groups;

    buf.extend_from_slice(&numeric_header(ndigits, weight, sign, dscale));
    let digits_start = buf.len();
    buf.resize(digits_start + 2 * ndigits, 0);
    let (digits, _) = buf[digits_start..].as_chunks_mut::<2>();
    let (head_digits, after_head) = digits.split_at_mut(head_groups);
    let (integer_digits, after_integer) = after_head.split_at_mut(integer_groups.len());
    let (fraction_digits, tail_digits) = after_integer.split_at_mut(fraction_groups.len());

    for digit in head_digits {
        *digit = ascii_digits_value(integer_head).to_be_bytes();
    }
    for (digit, group) in integer_digits.iter_mut().zip(integer_groups) {
        *digit = ascii_digit_group(group).to_be_bytes();
    }
    for (digit, group) in fraction_digits.iter_mut().zip(fraction_groups) {
        *digit = ascii_digit_group(group).to_be_bytes();
    }
    for digit in tail_digits {
        let scale = 10_u16.pow((DEC_DIGITS - fraction_tail.len()) as u32);
        *digit = (ascii_digits_value(fraction_tail) * scale).to_be_bytes();
    }
    Ok(())
}

pub(super) const ENCODE_NUMERIC_UNSCALED_LIMIT: u128 = 10_u128.pow(29);

pub(super) fn encode_numeric_unscaled(
    negative: bool,
    unscaled: u128,
    decimal_exponent: i32,
    dscale: u16,
    buf: &mut Vec<u8>,
) {
    const DEC_DIGITS: i32 = NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS as i32;
    const ALIGNMENT: [u128; NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS] = [1, 10, 100, 1000];
    const HALF: u64 = 10_u64.pow(16);
    const HALF_GROUPS: usize = 4;
    const GROUPS: usize = 2 * HALF_GROUPS;

    fn half_groups(half: u64) -> [u16; HALF_GROUPS] {
        [
            (half / 10_u64.pow(12)) as u16,
            (half / 10_u64.pow(8) % 10000) as u16,
            (half / 10_u64.pow(4) % 10000) as u16,
            (half % 10000) as u16,
        ]
    }

    let aligned = unscaled * ALIGNMENT[decimal_exponent.rem_euclid(DEC_DIGITS) as usize];
    let (high, low) = match u64::try_from(aligned) {
        Ok(aligned) => (aligned / HALF, aligned % HALF),
        Err(_) => (
            (aligned / u128::from(HALF)) as u64,
            (aligned % u128::from(HALF)) as u64,
        ),
    };
    let mut groups = [0_u16; GROUPS];
    match high {
        0 => {}
        _ => groups[..HALF_GROUPS].copy_from_slice(&half_groups(high)),
    }
    groups[HALF_GROUPS..].copy_from_slice(&half_groups(low));

    let first = groups.iter().position(|&group| group != 0);
    let last = groups.iter().rposition(|&group| group != 0);
    let lowest_weight = decimal_exponent.div_euclid(DEC_DIGITS);
    let (groups, weight, sign) = match (first, last, negative) {
        (Some(first), Some(last), false) => (
            &groups[first..=last],
            (GROUPS - 1 - first) as i32 + lowest_weight,
            NUMERIC_POS,
        ),
        (Some(first), Some(last), true) => (
            &groups[first..=last],
            (GROUPS - 1 - first) as i32 + lowest_weight,
            NUMERIC_NEG,
        ),
        _ => (&groups[..0], 0, NUMERIC_POS),
    };

    let mut bytes = [0_u8; NUMERIC_HEADER_SIZE + 2 * GROUPS];
    let length = NUMERIC_HEADER_SIZE + 2 * groups.len();
    bytes[..NUMERIC_HEADER_SIZE].copy_from_slice(&numeric_header(
        groups.len(),
        weight as i16,
        sign,
        dscale,
    ));
    for (out, group) in bytes[NUMERIC_HEADER_SIZE..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(groups)
    {
        *out = group.to_be_bytes();
    }
    buf.extend_from_slice(&bytes[..length]);
}

fn ascii_digits_u64(value: u64, decimal_digits: &[u8]) -> u64 {
    decimal_digits.iter().fold(value, |value, &decimal_digit| {
        value * 10 + u64::from(decimal_digit - b'0')
    })
}

pub(super) fn encode_numeric_float<F>(value: F, buf: &mut Vec<u8>)
where
    F: zmij::Float + Into<f64> + Copy,
{
    match value.into() {
        special if special.is_nan() => encode_numeric_special(NUMERIC_NAN, buf),
        f64::INFINITY => encode_numeric_special(NUMERIC_PINF, buf),
        f64::NEG_INFINITY => encode_numeric_special(NUMERIC_NINF, buf),
        _ => encode_numeric_finite_float(value, buf),
    }
}

fn encode_numeric_finite_float(value: impl zmij::Float, buf: &mut Vec<u8>) {
    let mut buffer = zmij::Buffer::new();
    let (negative, unsigned) = match buffer.format_finite(value).as_bytes() {
        [b'-', unsigned @ ..] => (true, unsigned),
        unsigned => (false, unsigned),
    };
    let (significand, exponent) = match unsigned.iter().rposition(|&byte| byte == b'e') {
        Some(mark) => match &unsigned[mark + 1..] {
            [b'-', exponent @ ..] => (&unsigned[..mark], -(ascii_digits_u64(0, exponent) as i32)),
            [b'+', exponent @ ..] | exponent => {
                (&unsigned[..mark], ascii_digits_u64(0, exponent) as i32)
            }
        },
        None => (unsigned, 0),
    };
    let (integer, fraction) = match significand.iter().position(|&byte| byte == b'.') {
        Some(point) => match &significand[point + 1..] {
            b"0" => (&significand[..point], &[][..]),
            fraction => (&significand[..point], fraction),
        },
        None => (significand, &[][..]),
    };
    let (integer, integer_zeros) = match fraction {
        [] => {
            let significant = integer
                .iter()
                .rposition(|&decimal_digit| decimal_digit != b'0')
                .map_or(0, |last| last + 1);
            (&integer[..significant], integer.len() - significant)
        }
        _ => (integer, 0),
    };
    let decimal_exponent = exponent + integer_zeros as i32 - fraction.len() as i32;
    encode_numeric_unscaled(
        negative,
        u128::from(ascii_digits_u64(ascii_digits_u64(0, integer), fraction)),
        decimal_exponent,
        (-decimal_exponent).max(0) as u16,
        buf,
    );
}

fn is_c_space(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

fn strip_prefix_ignore_ascii_case<'a>(text: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let (head, rest) = text.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

struct DecimalDigits {
    end: usize,
    count: usize,
    value: u64,
    underscores: bool,
}

fn decimal_digits_with_underscores(
    text: &[u8],
    mut value: u64,
    numeric_in_since_16: bool,
) -> Result<DecimalDigits, ConversionReason> {
    let mut end = 0;
    let mut underscores = 0;
    loop {
        match (text.get(end), numeric_in_since_16) {
            (Some(digit @ b'0'..=b'9'), _) => {
                value = value.wrapping_mul(10).wrapping_add(u64::from(digit - b'0'));
                end += 1;
            }
            (Some(b'_'), true) => match text.get(end + 1) {
                Some(b'0'..=b'9') => {
                    underscores += 1;
                    end += 1;
                }
                _ => return Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX)),
            },
            _ => {
                return Ok(DecimalDigits {
                    end,
                    count: end - underscores,
                    value,
                    underscores: underscores != 0,
                });
            }
        }
    }
}

fn numeric_exponent(text: &[u8]) -> Result<(i64, &[u8]), ConversionReason> {
    const EXPONENT_MAX: i64 = (i32::MAX / 2) as i64;

    let (negative, unsigned) = match text {
        [b'+', unsigned @ ..] => (false, unsigned),
        [b'-', unsigned @ ..] => (true, unsigned),
        unsigned => (false, unsigned),
    };
    let mut exponent = 0_i64;
    let mut end = 0;
    loop {
        match (unsigned.get(end), unsigned.get(end + 1), end) {
            (Some(digit @ b'0'..=b'9'), _, _) => {
                exponent = exponent * 10 + i64::from(digit - b'0');
                if exponent > EXPONENT_MAX {
                    return Err(ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW));
                }
                end += 1;
            }
            (_, _, 0) | (Some(b'_'), None | Some(b'\0'..=b'/' | b':'..), _) => {
                return Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX));
            }
            (Some(b'_'), Some(_), _) => end += 1,
            _ => break,
        }
    }
    match negative {
        true => Ok((-exponent, &unsigned[end..])),
        false => Ok((exponent, &unsigned[end..])),
    }
}

fn numeric_exponent_strtol(text: &[u8]) -> Result<(i64, &[u8]), ConversionReason> {
    const EXPONENT_BOUND: i64 = (i32::MAX / 2) as i64;

    let after_spaces = &text[text
        .iter()
        .position(|byte| !is_c_space(byte))
        .unwrap_or(text.len())..];
    let sign_length = match after_spaces {
        [b'+' | b'-', ..] => 1,
        _ => 0,
    };
    let digit_count = after_spaces[sign_length..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let (number, rest) = after_spaces.split_at(sign_length + digit_count);
    let exponent = core::str::from_utf8(number)
        .map_err(|_error| ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX))?
        .parse::<i64>()
        .map_err(|error| match error.kind() {
            IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => {
                ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW)
            }
            _ => ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX),
        })?;
    match exponent >= EXPONENT_BOUND || exponent <= -EXPONENT_BOUND {
        true => Err(ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW)),
        false => Ok((exponent, rest)),
    }
}

fn encode_numeric_decimal_text<'a>(
    negative: bool,
    text: &'a [u8],
    numeric_in_since_16: bool,
    buf: &mut Vec<u8>,
) -> Result<(&'a [u8], Result<(), ConversionReason>), ConversionReason> {
    const ALIGNED_DECIMAL_DIGITS_MAX: usize = 19;
    const ALIGNED_EXPONENT_MAX: u64 = 100_000;

    let integer_digits = decimal_digits_with_underscores(text, 0, numeric_in_since_16)?;
    let (integer, after_integer) = text.split_at(integer_digits.end);
    let (fraction, fraction_digits, after_fraction) = match after_integer {
        [b'.', b'_', ..] => return Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX)),
        [b'.', after_point @ ..] => {
            let digits = decimal_digits_with_underscores(
                after_point,
                integer_digits.value,
                numeric_in_since_16,
            )?;
            let (fraction, after_fraction) = after_point.split_at(digits.end);
            (fraction, digits, after_fraction)
        }
        _ => (
            &[][..],
            DecimalDigits {
                end: 0,
                count: 0,
                value: integer_digits.value,
                underscores: false,
            },
            after_integer,
        ),
    };
    if integer_digits.count + fraction_digits.count == 0 {
        return Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX));
    }
    let (exponent, rest) = match (after_fraction, numeric_in_since_16) {
        ([b'e' | b'E', after_exponent_mark @ ..], true) => numeric_exponent(after_exponent_mark)?,
        ([b'e' | b'E', after_exponent_mark @ ..], false) => {
            numeric_exponent_strtol(after_exponent_mark)?
        }
        _ => (0, after_fraction),
    };
    let dweight = integer_digits.count as i64 - 1 + exponent;
    let dscale = (fraction_digits.count as i64 - exponent).max(0);

    let encoded = match (
        integer_digits.count + fraction_digits.count <= ALIGNED_DECIMAL_DIGITS_MAX
            && exponent.unsigned_abs() <= ALIGNED_EXPONENT_MAX,
        integer_digits.underscores || fraction_digits.underscores,
        exponent,
    ) {
        (true, _, _) => numeric_dscale(dscale).map(|dscale| {
            encode_numeric_unscaled(
                negative,
                u128::from(fraction_digits.value),
                (exponent - fraction_digits.count as i64) as i32,
                dscale,
                buf,
            )
        }),
        (false, false, 0) => encode_numeric_ascii_digits(negative, integer, fraction, buf),
        (false, _, _) => {
            let is_digit = |byte: &&u8| byte.is_ascii_digit();
            encode_numeric_decimal_digits(
                negative,
                integer
                    .iter()
                    .chain(fraction)
                    .filter(is_digit)
                    .map(|byte| byte - b'0'),
                dweight,
                dscale,
                buf,
            )
        }
    };
    Ok((rest, encoded))
}

fn encode_numeric_non_decimal_integer_text<'a>(
    negative: bool,
    text: &'a [u8],
    radix: u32,
    buf: &mut Vec<u8>,
) -> Result<&'a [u8], ConversionReason> {
    const NBASE: u64 = 10000;
    const GROUP_MULTIPLIER_MAX: u64 = 1 << 32;

    let start = buf.len();
    buf.extend_from_slice(&[0; NUMERIC_HEADER_SIZE]);
    let digits_start = buf.len();

    let multiply_add = |numeric: &mut Vec<u8>, multiplier: u64, addend: u64| {
        let mut carry = addend;
        for digit in numeric[digits_start..].as_chunks_mut::<2>().0 {
            let value = u64::from(u16::from_le_bytes(*digit)) * multiplier + carry;
            *digit = ((value % NBASE) as u16).to_le_bytes();
            carry = value / NBASE;
        }
        while carry != 0 {
            numeric.extend_from_slice(&((carry % NBASE) as u16).to_le_bytes());
            carry /= NBASE;
        }
        numeric_weight(((numeric.len() - digits_start) / 2) as i64 - 1)
    };
    let digit_value = |byte: &u8| char::from(*byte).to_digit(radix);

    let mut end = 0;
    let mut group = 0_u64;
    let mut group_multiplier = 1_u64;
    let parsed = loop {
        let value = match (text.get(end), text.get(end + 1).and_then(digit_value)) {
            (Some(b'_'), Some(value)) => {
                end += 2;
                value
            }
            (Some(b'_'), None) => break Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX)),
            (Some(byte), _) => match digit_value(byte) {
                Some(value) => {
                    end += 1;
                    value
                }
                None => break Ok(()),
            },
            (None, _) => break Ok(()),
        };
        if group_multiplier > GROUP_MULTIPLIER_MAX / u64::from(radix) {
            if let Err(reason) = multiply_add(buf, group_multiplier, group) {
                break Err(reason);
            }
            group = 0;
            group_multiplier = 1;
        }
        group = group * u64::from(radix) + u64::from(value);
        group_multiplier *= u64::from(radix);
    };
    let weight = match (parsed, end) {
        (Ok(()), 0) => Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX)),
        (Ok(()), _) => multiply_add(buf, group_multiplier, group),
        (Err(reason), _) => Err(reason),
    };
    let weight = match weight {
        Ok(weight) => weight,
        Err(reason) => {
            buf.truncate(start);
            return Err(reason);
        }
    };

    buf[digits_start..].reverse();
    while buf.len() > digits_start && buf.ends_with(&[0, 0]) {
        buf.truncate(buf.len() - 2);
    }
    let header = match ((buf.len() - digits_start) / 2, negative) {
        (0, _) => numeric_header(0, 0, NUMERIC_POS, 0),
        (ndigits, false) => numeric_header(ndigits, weight, NUMERIC_POS, 0),
        (ndigits, true) => numeric_header(ndigits, weight, NUMERIC_NEG, 0),
    };
    buf[start..digits_start].copy_from_slice(&header);
    Ok(&text[end..])
}

pub(super) fn encode_numeric_text(
    text: &[u8],
    buf: &mut Vec<u8>,
    server_major_version: Option<u32>,
) -> Result<(), ConversionReason> {
    let numeric_in_since_16 = server_major_version.is_none_or(|major| major >= 16);
    let start = buf.len();
    let numstart = &text[text
        .iter()
        .position(|byte| !is_c_space(byte))
        .unwrap_or(text.len())..];
    let (negative, unsigned) = match numstart {
        [b'+', unsigned @ ..] => (false, unsigned),
        [b'-', unsigned @ ..] => (true, unsigned),
        unsigned => (false, unsigned),
    };
    let (rest, encoded) = match (unsigned, numeric_in_since_16) {
        ([b'0', b'x' | b'X', digits @ ..], true) => (
            encode_numeric_non_decimal_integer_text(negative, digits, 16, buf)?,
            Ok(()),
        ),
        ([b'0', b'o' | b'O', digits @ ..], true) => (
            encode_numeric_non_decimal_integer_text(negative, digits, 8, buf)?,
            Ok(()),
        ),
        ([b'0', b'b' | b'B', digits @ ..], true) => (
            encode_numeric_non_decimal_integer_text(negative, digits, 2, buf)?,
            Ok(()),
        ),
        ([b'0'..=b'9' | b'.', ..], _) => {
            encode_numeric_decimal_text(negative, unsigned, numeric_in_since_16, buf)?
        }
        _ => {
            let infinity = match negative {
                true => NUMERIC_NINF,
                false => NUMERIC_PINF,
            };
            let (sign, rest) = strip_prefix_ignore_ascii_case(numstart, b"NaN")
                .map(|rest| (NUMERIC_NAN, rest))
                .or_else(|| {
                    strip_prefix_ignore_ascii_case(unsigned, b"Infinity")
                        .or_else(|| strip_prefix_ignore_ascii_case(unsigned, b"inf"))
                        .map(|rest| (infinity, rest))
                })
                .ok_or(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX))?;
            encode_numeric_special(sign, buf);
            (rest, Ok(()))
        }
    };
    match (rest.iter().all(is_c_space), encoded) {
        (true, Ok(())) => Ok(()),
        (true, Err(reason)) => Err(reason),
        (false, _) => {
            buf.truncate(start);
            Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX))
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    // Helper to build NUMERIC binary representation
    fn make_numeric(ndigits: i16, weight: i16, sign: u16, dscale: u16, digits: &[i16]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&ndigits.to_be_bytes());
        buf.extend_from_slice(&weight.to_be_bytes());
        buf.extend_from_slice(&sign.to_be_bytes());
        buf.extend_from_slice(&dscale.to_be_bytes());
        for &d in digits {
            buf.extend_from_slice(&d.to_be_bytes());
        }
        buf
    }

    #[test]
    fn numeric_to_string_zero() {
        let bytes1 = make_numeric(0, 0, 0x0000, 0, &[]);
        assert_eq!(numeric_to_string(&bytes1).unwrap(), "0");

        // Zero with scale
        let bytes2 = make_numeric(0, 0, 0x0000, 2, &[]);
        assert_eq!(numeric_to_string(&bytes2).unwrap(), "0.00");
    }

    #[test]
    fn numeric_to_string_simple() {
        // 12345 = 1 * 10000 + 2345, weight=1
        let bytes = make_numeric(2, 1, 0x0000, 0, &[1, 2345]);
        assert_eq!(numeric_to_string(&bytes).unwrap(), "12345");
    }

    #[test]
    fn numeric_to_string_decimal() {
        // 123.45: weight=0, dscale=2, digits=[123, 4500]
        let bytes = make_numeric(2, 0, 0x0000, 2, &[123, 4500]);
        assert_eq!(numeric_to_string(&bytes).unwrap(), "123.45");
    }

    #[test]
    fn numeric_to_string_negative() {
        // -123.45
        let bytes = make_numeric(2, 0, 0x4000, 2, &[123, 4500]);
        assert_eq!(numeric_to_string(&bytes).unwrap(), "-123.45");
    }

    #[test]
    fn numeric_to_string_small_decimal() {
        // 0.0001: weight=-1, digits=[1]
        let bytes = make_numeric(1, -1, 0x0000, 4, &[1]);
        assert_eq!(numeric_to_string(&bytes).unwrap(), "0.0001");
    }

    #[test]
    fn numeric_to_string_special_values() {
        // NaN
        let bytes1 = make_numeric(0, 0, 0xC000, 0, &[]);
        assert_eq!(numeric_to_string(&bytes1).unwrap(), "NaN");

        // +Infinity
        let bytes2 = make_numeric(0, 0, 0xD000, 0, &[]);
        assert_eq!(numeric_to_string(&bytes2).unwrap(), "Infinity");

        // -Infinity
        let bytes3 = make_numeric(0, 0, 0xF000, 0, &[]);
        assert_eq!(numeric_to_string(&bytes3).unwrap(), "-Infinity");
    }

    #[test]
    fn numeric_to_f64_basic() {
        // 123.45
        let bytes = make_numeric(2, 0, 0x0000, 2, &[123, 4500]);
        assert_eq!(numeric_to_f64(&bytes).unwrap(), 123.45);
    }

    #[test]
    fn numeric_to_f64_negative() {
        // -123.45
        let bytes = make_numeric(2, 0, 0x4000, 2, &[123, 4500]);
        assert_eq!(numeric_to_f64(&bytes).unwrap(), -123.45);
    }

    #[test]
    fn numeric_to_f64_special() {
        // NaN
        let bytes1 = make_numeric(0, 0, 0xC000, 0, &[]);
        assert!(numeric_to_f64(&bytes1).unwrap().is_nan());

        // +Infinity
        let bytes2 = make_numeric(0, 0, 0xD000, 0, &[]);
        assert_eq!(numeric_to_f64(&bytes2).unwrap(), f64::INFINITY);

        // -Infinity
        let bytes3 = make_numeric(0, 0, 0xF000, 0, &[]);
        assert_eq!(numeric_to_f64(&bytes3).unwrap(), f64::NEG_INFINITY);
    }

    #[test]
    fn numeric_to_f32_basic() {
        // 123.45
        let bytes = make_numeric(2, 0, 0x0000, 2, &[123, 4500]);
        assert_eq!(numeric_to_f32(&bytes).unwrap(), 123.45);
    }

    #[test]
    fn numeric_to_f32_special() {
        // NaN
        let bytes1 = make_numeric(0, 0, 0xC000, 0, &[]);
        assert!(numeric_to_f32(&bytes1).unwrap().is_nan());

        // +Infinity
        let bytes2 = make_numeric(0, 0, 0xD000, 0, &[]);
        assert_eq!(numeric_to_f32(&bytes2).unwrap(), f32::INFINITY);

        // -Infinity
        let bytes3 = make_numeric(0, 0, 0xF000, 0, &[]);
        assert_eq!(numeric_to_f32(&bytes3).unwrap(), f32::NEG_INFINITY);
    }

    #[test]
    fn numeric_to_string_digit_groups() {
        let cases: [(i16, u16, u16, &[i16], &str); 12] = [
            (2, 0x0000, 0, &[1, 0, 1], "100000001"),
            (1, 0x0000, 0, &[9999, 9999], "99999999"),
            (1, 0x0000, 2, &[1], "10000.00"),
            (0, 0x0000, 4, &[1, 1], "1.0001"),
            (0, 0x0000, 4, &[9999, 9999], "9999.9999"),
            (0, 0x0000, 6, &[1, 5000], "1.500000"),
            (0, 0x0000, 8, &[1, 2345, 6789], "1.23456789"),
            (-1, 0x0000, 1, &[5000], "0.5"),
            (-1, 0x4000, 1, &[5000], "-0.5"),
            (-1, 0x0000, 5, &[1, 2000], "0.00012"),
            (-2, 0x0000, 8, &[1], "0.00000001"),
            (-2, 0x0000, 10, &[1], "0.0000000100"),
        ];
        for (weight, sign, dscale, digits, expected) in cases {
            let bytes = make_numeric(digits.len() as i16, weight, sign, dscale, digits);
            assert_eq!(numeric_to_string(&bytes).unwrap(), expected);
        }
    }

    #[test]
    fn numeric_to_string_negative_zero() {
        let bytes = make_numeric(0, 0, 0x4000, 2, &[]);
        assert_eq!(numeric_to_string(&bytes).unwrap(), "0.00");
    }

    #[test]
    fn numeric_to_string_invalid_length() {
        numeric_to_string(&[]).unwrap_err();
        numeric_to_string(&[0; 7]).unwrap_err();
        numeric_to_string(&make_numeric(2, 0, 0x0000, 0, &[1])).unwrap_err();
        numeric_to_string(&make_numeric(1, 0, 0x0000, 0, &[1])[..9]).unwrap_err();
    }

    #[test]
    fn numeric_to_string_invalid_digit_group() {
        for digits in [&[10000][..], &[12345], &[-1], &[1, 10000], &[1, -1]] {
            for weight in [-1, 0, 1] {
                let bytes = make_numeric(digits.len() as i16, weight, 0x0000, 4, digits);
                assert!(matches!(
                    numeric_to_string(&bytes).unwrap_err(),
                    ConversionReason::Malformed("invalid NUMERIC digit")
                ));
            }
        }
    }

    #[test]
    fn numeric_to_string_invalid_sign() {
        for sign in [0x0001, 0x8000, 0xC001] {
            for digits in [&[][..], &[5]] {
                let bytes = make_numeric(digits.len() as i16, 0, sign, 0, digits);
                assert!(matches!(
                    numeric_to_string(&bytes).unwrap_err(),
                    ConversionReason::Malformed("invalid NUMERIC sign")
                ));
            }
        }
    }

    #[test]
    fn numeric_to_float_invalid_sign() {
        for sign in [0x0001, 0x8000, 0xC001] {
            for digits in [&[][..], &[5]] {
                let bytes = make_numeric(digits.len() as i16, 0, sign, 0, digits);
                assert!(matches!(
                    numeric_to_f64(&bytes).unwrap_err(),
                    ConversionReason::Malformed("invalid NUMERIC sign")
                ));
                assert!(matches!(
                    numeric_to_f32(&bytes).unwrap_err(),
                    ConversionReason::Malformed("invalid NUMERIC sign")
                ));
            }
        }
    }

    #[test]
    fn numeric_to_float_invalid_length() {
        for bytes in [
            Vec::new(),
            vec![0; 7],
            make_numeric(2, 0, 0x0000, 0, &[1]),
            make_numeric(1, 0, 0x0000, 0, &[1])[..9].to_vec(),
            make_numeric(-1, 0, 0x0000, 0, &[1]),
        ] {
            numeric_to_f64(&bytes).unwrap_err();
            numeric_to_f32(&bytes).unwrap_err();
        }
    }

    fn with_declared_ndigits(ndigits: u16, digits: &[i16]) -> Vec<u8> {
        let mut bytes = make_numeric(0, 0, 0x0000, 0, digits);
        bytes[..2].copy_from_slice(&ndigits.to_be_bytes());
        bytes
    }

    #[test]
    fn numeric_to_string_ndigits_exceeds_digit_bytes() {
        for ndigits in [0xFFFF, 0x8000] {
            for digits in [&[][..], &[1], &[1; 0x7FFF]] {
                let error = numeric_to_string(&with_declared_ndigits(ndigits, digits)).unwrap_err();
                assert!(matches!(error, ConversionReason::Malformed(_)));
            }
        }
    }

    #[test]
    fn numeric_to_float_ndigits_exceeds_digit_bytes() {
        for ndigits in [0xFFFF, 0x8000] {
            for digits in [&[][..], &[1], &[1; 0x7FFF]] {
                let bytes = with_declared_ndigits(ndigits, digits);
                assert!(matches!(
                    numeric_to_f64(&bytes).unwrap_err(),
                    ConversionReason::Malformed(_)
                ));
                assert!(matches!(
                    numeric_to_f32(&bytes).unwrap_err(),
                    ConversionReason::Malformed(_)
                ));
            }
        }
    }

    #[test]
    fn numeric_to_string_32768_digit_groups() {
        let mut bytes = with_declared_ndigits(0x8000, &[9999; 0x8000]);
        bytes[2..4].copy_from_slice(&i16::MAX.to_be_bytes());
        assert_eq!(numeric_to_string(&bytes).unwrap(), "9".repeat(0x8000 * 4));

        bytes[4..6].copy_from_slice(&NUMERIC_NEG.to_be_bytes());
        assert_eq!(
            numeric_to_string(&bytes).unwrap(),
            format!("-{}", "9".repeat(0x8000 * 4))
        );
    }

    #[test]
    fn numeric_to_float_32768_digit_groups() {
        let mut overflowing = with_declared_ndigits(0x8000, &[9999; 0x8000]);
        overflowing[2..4].copy_from_slice(&i16::MAX.to_be_bytes());
        assert!(matches!(
            numeric_to_f64(&overflowing).unwrap_err(),
            ConversionReason::OutOfRange("NUMERIC value overflows f64")
        ));
        assert!(matches!(
            numeric_to_f32(&overflowing).unwrap_err(),
            ConversionReason::OutOfRange("NUMERIC value overflows f32")
        ));

        let mut digits = [0; 0x8000];
        digits[0] = 12;
        digits[1] = 5000;
        digits[0x7FFF] = 1;
        let representable = with_declared_ndigits(0x8000, &digits);
        assert_eq!(numeric_to_f64(&representable).unwrap(), 12.5);
        assert_eq!(numeric_to_f32(&representable).unwrap(), 12.5);
    }

    #[test]
    fn numeric_to_float_zero() {
        for sign in [0x0000, 0x4000] {
            let bytes = make_numeric(0, 0, sign, 3, &[]);
            assert_eq!(numeric_to_f64(&bytes).unwrap(), 0.0);
            assert_eq!(numeric_to_f32(&bytes).unwrap(), 0.0);
        }
    }

    #[test]
    fn numeric_to_float_exact_values() {
        let cases: [(i16, u16, u16, &[i16], f64); 7] = [
            (5, 0x0000, 0, &[1], 1e20),
            (1, 0x4000, 0, &[1, 2345], -12345.0),
            (0, 0x0000, 1, &[0, 5000], 0.5),
            (-1, 0x0000, 1, &[5000], 0.5),
            (-1, 0x0000, 1, &[3000], 0.3),
            (-1, 0x0000, 1, &[1000], 0.1),
            (0, 0x0000, 2, &[123, 4500], 123.45),
        ];
        for (weight, sign, dscale, digits, expected) in cases {
            let bytes = make_numeric(digits.len() as i16, weight, sign, dscale, digits);
            assert_eq!(numeric_to_f64(&bytes).unwrap(), expected);
            assert_eq!(numeric_to_f32(&bytes).unwrap(), expected as f32);
        }
    }

    #[test]
    fn numeric_to_float_overflow() {
        let f64_overflow = make_numeric(1, 100, 0x0000, 0, &[1]);
        numeric_to_f64(&f64_overflow).unwrap_err();
        numeric_to_f32(&f64_overflow).unwrap_err();
        let negative_f64_overflow = make_numeric(1, 100, 0x4000, 0, &[1]);
        numeric_to_f64(&negative_f64_overflow).unwrap_err();
        numeric_to_f32(&negative_f64_overflow).unwrap_err();

        let f32_overflow = make_numeric(1, 10, 0x0000, 0, &[1]);
        assert_eq!(numeric_to_f64(&f32_overflow).unwrap(), 1e40);
        numeric_to_f32(&f32_overflow).unwrap_err();
        numeric_to_f32(&make_numeric(1, 10, 0x4000, 0, &[1])).unwrap_err();
        assert_eq!(
            numeric_to_f32(&make_numeric(1, 9, 0x0000, 0, &[1])).unwrap(),
            1e36
        );
    }

    #[test]
    fn numeric_to_float_underflow() {
        let bytes = make_numeric(1, -100, 0x0000, 400, &[1]);
        assert_eq!(numeric_to_f64(&bytes).unwrap(), 0.0);
        assert_eq!(numeric_to_f32(&bytes).unwrap(), 0.0);
    }

    fn numeric_from_integer_text(sign: u16, text: &str) -> Vec<u8> {
        numeric_from_integer_text_with_decimal_exponent(sign, text, 0)
    }

    fn numeric_from_integer_text_with_decimal_exponent(
        sign: u16,
        text: &str,
        decimal_exponent: i32,
    ) -> Vec<u8> {
        let fraction_digits = (-decimal_exponent).max(0) as usize;
        let fraction_groups = fraction_digits.div_ceil(4);
        let trailing_zeros =
            decimal_exponent.max(0) as usize + fraction_groups * 4 - fraction_digits;
        let unpadded_length = text.len() + trailing_zeros;
        let padded = format!(
            "{}{text}{}",
            "0".repeat(unpadded_length.next_multiple_of(4) - unpadded_length),
            "0".repeat(trailing_zeros)
        );
        let digits: Vec<i16> = padded
            .as_bytes()
            .chunks(4)
            .map(|group| core::str::from_utf8(group).unwrap().parse().unwrap())
            .collect();
        make_numeric(
            digits.len() as i16,
            (digits.len() as isize - 1 - fraction_groups as isize) as i16,
            sign,
            fraction_digits as u16,
            &digits,
        )
    }

    #[test]
    fn numeric_to_float_matches_text() {
        let cases: [(i16, u16, &[i16], &str); 20] = [
            (-1, 0x0000, &[7000], "0.7"),
            (-1, 0x4000, &[7000], "-0.7"),
            (-1, 0x0000, &[3], "0.0003"),
            (-1, 0x4000, &[3], "-0.0003"),
            (-1, 0x0000, &[1000], "0.1"),
            (-1, 0x4000, &[1000], "-0.1"),
            (0, 0x0000, &[123, 4500], "123.45"),
            (0, 0x4000, &[123, 4500], "-123.45"),
            (5, 0x0000, &[100], "1e22"),
            (5, 0x4000, &[100], "-1e22"),
            (5, 0x0000, &[1000], "1e23"),
            (5, 0x4000, &[1000], "-1e23"),
            (3, 0x0000, &[9007, 1992, 5474, 993], "9007199254740993"),
            (3, 0x4000, &[9007, 1992, 5474, 993], "-9007199254740993"),
            (-2, 0x0000, &[2500], "2.5e-5"),
            (-2, 0x4000, &[2500], "-2.5e-5"),
            (0, 0x0000, &[4, 3500], "4.35"),
            (0, 0x4000, &[4, 3500], "-4.35"),
            (1, 0x0000, &[1677, 7217], "16777217"),
            (1, 0x4000, &[1677, 7217], "-16777217"),
        ];
        for (weight, sign, digits, text) in cases {
            let bytes = make_numeric(digits.len() as i16, weight, sign, 0, digits);
            assert_eq!(
                numeric_to_f64(&bytes).unwrap(),
                text.parse::<f64>().unwrap()
            );
            assert_eq!(
                numeric_to_f32(&bytes).unwrap(),
                text.parse::<f32>().unwrap()
            );
        }
    }

    #[test]
    fn numeric_to_float_matches_text_for_five_decimal_fractions() {
        for sign in [0x0000, 0x4000] {
            for fraction in (0..100_000_i32).step_by(7) {
                let text = format!("{}0.{fraction:05}", if sign == 0x4000 { "-" } else { "" });
                let digits = [(fraction / 10) as i16, (fraction % 10 * 1000) as i16];
                let bytes = make_numeric(2, -1, sign, 5, &digits);
                assert_eq!(
                    numeric_to_f64(&bytes).unwrap(),
                    text.parse::<f64>().unwrap()
                );
                assert_eq!(
                    numeric_to_f32(&bytes).unwrap(),
                    text.parse::<f32>().unwrap()
                );
            }
        }
    }

    #[test]
    fn numeric_to_float_matches_text_around_exact_integer_and_power_limits() {
        let significands = [
            1,
            (1 << 24) - 1,
            (1 << 24) + 1,
            83_886_085,
            (1 << 53) - 1,
            1 << 53,
            (1 << 53) + 1,
            10_u128.pow(16) - 1,
            10_u128.pow(32) - 1,
            10_u128.pow(32) + 1,
        ];
        for significand in significands {
            for exponent in -30..=30 {
                for sign in ["", "-"] {
                    let text = format!("{sign}{significand}e{exponent}");
                    let bytes = &encoded_text_ok(&text);
                    assert_eq!(
                        numeric_to_f64(bytes).unwrap().to_bits(),
                        text.parse::<f64>().unwrap().to_bits(),
                        "{text}"
                    );
                    let expected = text.parse::<f32>().unwrap();
                    match numeric_to_f32(bytes) {
                        Ok(value) => assert_eq!(value.to_bits(), expected.to_bits(), "{text}"),
                        Err(error) => assert!(
                            matches!(error, ConversionReason::OutOfRange(_))
                                && expected.is_infinite(),
                            "{text}: {error}"
                        ),
                    }
                }
            }
        }
    }

    pub(in crate::conversion) fn numeric_texts_up_to_40_integer_and_40_fraction_digits()
    -> impl Iterator<Item = String> {
        let lengths = (1..=40).flat_map(|integer| (0..=40).map(move |scale| (integer, scale)));
        lengths.flat_map(|(integer, scale)| {
            let length = integer + scale;
            [
                "1234567890".repeat(8)[..length].to_string(),
                "9".repeat(length),
                format!("5{}", "0".repeat(length - 1)),
            ]
            .into_iter()
            .flat_map(move |digits| {
                let (integer_digits, fraction_digits) = digits.split_at(integer);
                let magnitude = match scale {
                    0 => integer_digits.to_string(),
                    _ => format!("{integer_digits}.{fraction_digits}"),
                };
                let below_one = format!("0.{digits}");
                [format!("-{magnitude}"), magnitude, below_one]
            })
        })
    }

    #[test]
    fn numeric_to_string_matches_encoded_text_at_every_length() {
        for text in numeric_texts_up_to_40_integer_and_40_fraction_digits() {
            assert_eq!(numeric_to_string(&encoded_text_ok(&text)).unwrap(), text);
        }
    }

    #[test]
    fn numeric_to_float_overflow_with_zero_digit_group() {
        for sign in [0x0000, 0x4000] {
            let bytes = make_numeric(3, 100, sign, 0, &[1, 0, 1]);
            assert!(matches!(
                numeric_to_f64(&bytes).unwrap_err(),
                ConversionReason::OutOfRange("NUMERIC value overflows f64")
            ));
            assert!(matches!(
                numeric_to_f32(&bytes).unwrap_err(),
                ConversionReason::OutOfRange("NUMERIC value overflows f32")
            ));
        }
    }

    #[test]
    fn numeric_to_f64_range_boundary() {
        for sign in [0x0000, 0x4000] {
            numeric_to_f64(&make_numeric(1, 78, sign, 0, &[1])).unwrap_err();
            numeric_to_f64(&make_numeric(1, i16::MAX, sign, 0, &[1])).unwrap_err();
        }
        assert_eq!(
            numeric_to_f64(&make_numeric(1, 77, 0x0000, 0, &[1])).unwrap(),
            1e308
        );

        let max_text = format!("{:.0}", f64::MAX);
        assert_eq!(
            numeric_to_f64(&numeric_from_integer_text(0x0000, &max_text)).unwrap(),
            f64::MAX
        );
        assert_eq!(
            numeric_to_f64(&numeric_from_integer_text(0x4000, &max_text)).unwrap(),
            f64::MIN
        );
    }

    #[test]
    fn numeric_to_f32_range_boundary() {
        for sign in [0x0000, 0x4000] {
            numeric_to_f32(&make_numeric(1, 10, sign, 0, &[1])).unwrap_err();
            numeric_to_f32(&make_numeric(1, i16::MAX, sign, 0, &[1])).unwrap_err();
        }

        let max_text = "340282350000000000000000000000000000000";
        assert_eq!(
            numeric_to_f32(&numeric_from_integer_text(0x0000, max_text)).unwrap(),
            f32::MAX
        );
        assert_eq!(
            numeric_to_f32(&numeric_from_integer_text(0x4000, max_text)).unwrap(),
            f32::MIN
        );
        assert_eq!(
            numeric_to_f32(&numeric_from_integer_text(
                0x0000,
                &format!("{:.0}", f32::MAX)
            ))
            .unwrap(),
            f32::MAX
        );
    }

    #[test]
    fn numeric_to_float_tiny_values() {
        for sign in [0x0000, 0x4000] {
            let smallest_weight = make_numeric(1, i16::MIN, sign, 0, &[1]);
            assert_eq!(numeric_to_f64(&smallest_weight).unwrap(), 0.0);
            assert_eq!(numeric_to_f32(&smallest_weight).unwrap(), 0.0);
        }

        let f64_subnormal = numeric_to_f64(&make_numeric(1, -81, 0x0000, 0, &[5000])).unwrap();
        assert!(f64_subnormal.is_subnormal());
        assert_eq!(f64_subnormal, "5e-321".parse::<f64>().unwrap());
        assert_eq!(
            numeric_to_f64(&make_numeric(1, -81, 0x4000, 0, &[5000])).unwrap(),
            "-5e-321".parse::<f64>().unwrap()
        );
        assert_eq!(
            numeric_to_f64(&make_numeric(1, -81, 0x0000, 0, &[1])).unwrap(),
            0.0
        );

        let f32_subnormal = numeric_to_f32(&make_numeric(1, -11, 0x0000, 0, &[1])).unwrap();
        assert!(f32_subnormal.is_subnormal());
        assert_eq!(f32_subnormal, "1e-44".parse::<f32>().unwrap());
        assert_eq!(
            numeric_to_f32(&make_numeric(1, -11, 0x4000, 0, &[1])).unwrap(),
            "-1e-44".parse::<f32>().unwrap()
        );
    }

    #[test]
    fn numeric_to_float_digit_group_out_of_range() {
        let mut last_within_cap = vec![0_i16; NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS];
        last_within_cap[0] = 1;
        last_within_cap[NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS - 1] = 10000;
        let cases: [&[i16]; 6] = [
            &[10000],
            &[-1],
            &[1, 10000],
            &[1, -1],
            &[i16::MIN],
            &last_within_cap,
        ];
        for digits in cases {
            for sign in [0x0000, 0x4000] {
                let bytes = make_numeric(digits.len() as i16, 0, sign, 0, digits);
                assert!(matches!(
                    numeric_to_f64(&bytes).unwrap_err(),
                    ConversionReason::Malformed(_)
                ));
                assert!(matches!(
                    numeric_to_f32(&bytes).unwrap_err(),
                    ConversionReason::Malformed(_)
                ));
            }
        }
    }

    #[test]
    fn numeric_to_float_digit_group_out_of_range_beyond_cap() {
        for group in [10000, -1, i16::MIN] {
            let mut digits = vec![0_i16; NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS + 1];
            digits[0] = 1;
            digits[NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS] = group;
            for (sign, expected) in [(0x0000, 1.0), (0x4000, -1.0)] {
                let bytes = make_numeric(digits.len() as i16, 0, sign, 0, &digits);
                assert_eq!(numeric_to_f64(&bytes).unwrap(), expected);
                assert_eq!(numeric_to_f32(&bytes).unwrap(), expected as f32);
            }
        }
    }

    #[test]
    fn numeric_to_float_zero_groups_beyond_cap() {
        let mut digits = vec![0_i16; NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS + 2];
        digits[0] = 12;
        digits[1] = 5000;
        for sign in [0x0000, 0x4000] {
            let short = make_numeric(2, 0, sign, 1, &digits[..2]);
            let long = make_numeric(digits.len() as i16, 0, sign, 1, &digits);
            assert_eq!(
                numeric_to_f64(&long).unwrap(),
                numeric_to_f64(&short).unwrap()
            );
            assert_eq!(
                numeric_to_f32(&long).unwrap(),
                numeric_to_f32(&short).unwrap()
            );
            assert_eq!(numeric_to_f64(&long).unwrap().abs(), 12.5);
        }
    }

    #[test]
    fn numeric_to_f64_nonzero_group_beyond_cap_breaks_tie() {
        let cap = NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS;
        let mut digits = vec![0_i16; cap + 1];
        digits[..4].copy_from_slice(&[9007, 1992, 5474, 993]);
        let tie = make_numeric(cap as i16, 3, 0x0000, 0, &digits[..cap]);
        assert_eq!(numeric_to_f64(&tie).unwrap(), 9_007_199_254_740_992.0);
        let tie_beyond_cap = make_numeric(cap as i16 + 1, 3, 0x0000, 0, &digits);
        assert_eq!(
            numeric_to_f64(&tie_beyond_cap).unwrap(),
            9_007_199_254_740_992.0
        );

        digits[cap] = 1;
        let above_tie = make_numeric(cap as i16 + 1, 3, 0x0000, 0, &digits);
        assert_eq!(numeric_to_f64(&above_tie).unwrap(), 9_007_199_254_740_994.0);
        let negative_above_tie = make_numeric(cap as i16 + 1, 3, 0x4000, 0, &digits);
        assert_eq!(
            numeric_to_f64(&negative_above_tie).unwrap(),
            -9_007_199_254_740_994.0
        );
    }

    #[test]
    fn numeric_to_f32_nonzero_group_beyond_cap_breaks_tie() {
        let cap = NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS;
        let mut digits = vec![0_i16; cap + 1];
        digits[..2].copy_from_slice(&[1677, 7217]);
        let tie = make_numeric(cap as i16, 1, 0x0000, 0, &digits[..cap]);
        assert_eq!(numeric_to_f32(&tie).unwrap(), 16_777_216.0);
        let tie_beyond_cap = make_numeric(cap as i16 + 1, 1, 0x0000, 0, &digits);
        assert_eq!(numeric_to_f32(&tie_beyond_cap).unwrap(), 16_777_216.0);

        digits[cap] = 1;
        let above_tie = make_numeric(cap as i16 + 1, 1, 0x0000, 0, &digits);
        assert_eq!(numeric_to_f32(&above_tie).unwrap(), 16_777_218.0);
        let negative_above_tie = make_numeric(cap as i16 + 1, 1, 0x4000, 0, &digits);
        assert_eq!(numeric_to_f32(&negative_above_tie).unwrap(), -16_777_218.0);
    }

    #[test]
    fn numeric_to_float_leading_zero_groups() {
        let mut digits = vec![0_i16; 251];
        digits[250] = 5000;
        for (sign, expected) in [(0x0000, 0.5), (0x4000, -0.5)] {
            let bytes = make_numeric(251, 249, sign, 1, &digits);
            assert_eq!(numeric_to_f64(&bytes).unwrap(), expected);
            assert_eq!(numeric_to_f32(&bytes).unwrap(), expected as f32);
        }

        let zeros = make_numeric(251, i16::MAX, 0x4000, 0, &[0; 251]);
        assert_eq!(numeric_to_f64(&zeros).unwrap(), 0.0);
        assert_eq!(numeric_to_f32(&zeros).unwrap(), 0.0);
    }

    #[test]
    fn numeric_to_float_longest_text() {
        let mut bytes = with_declared_ndigits(0xFFFF, &[0; 0x7FFF]);
        bytes.resize(8 + 0xFFFF * 2, 0);
        bytes[2..4].copy_from_slice(&i16::MIN.to_be_bytes());
        bytes[4..6].copy_from_slice(&NUMERIC_NEG.to_be_bytes());
        let leading_zero_groups = 0xFFFF - NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS - 2;
        let first_nonzero = 8 + leading_zero_groups * 2;
        for group in bytes[first_nonzero..].as_chunks_mut::<2>().0 {
            *group = 9999_i16.to_be_bytes();
        }
        assert_eq!(numeric_to_f64(&bytes).unwrap(), 0.0);
        assert_eq!(numeric_to_f32(&bytes).unwrap(), 0.0);

        let mut text = ArrayString::<NUMERIC_SCIENTIFIC_TEXT_CAPACITY>::new();
        let (digit_groups, _) = bytes[8..].as_chunks::<2>();
        let finite = FiniteNumericBinary {
            negative: true,
            weight: i16::MIN,
            display_scale: 0,
            undecoded_digit_groups: digit_groups,
        };
        write_numeric_scientific_text(&finite, &mut text).unwrap();
        assert_eq!(text.len(), NUMERIC_SCIENTIFIC_TEXT_CAPACITY);
        assert_eq!(
            text.as_str(),
            format!(
                "-0.{}1e-{}",
                "9".repeat(NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS * 4),
                (i16::MAX as usize + leading_zero_groups) * 4
            )
        );
    }

    const F64_SECOND_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS: &str = "445014771701440202508199667279499186358524265859260511351695091228726223124931264069530541271189424317838013700808305231545782515453032382772695923684574304409936197089118747150815050941806048037511737832041185193533879641611520514874130831632725201246060231058690536206311752656217652146466431814205051640436322226680064743260560117135282915796422274554896821334728738317548403413978098469341510556195293821919814730032341053661708792231510873354131880491105553390278848567812190177545006298062245710295816371174594568773301103242116891776567137054973871082078224775842509670618916870627821633352993761380751142008862499795052791018709663463944015644907297315659352441231715398102212132212018470035807616260163568645811358486831521563686919762403704226016998291015625";
    const F64_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS: &str = "445014771701440251914764251404153604015403552681397747857675352661202665683499514137081268292064610847821649864407543211202252060024805475438366959278553944287415798167306559780886369972946500822093454616939395562405743247311393587179131470373640557744498962306030263523273266659389190686273844438061610757538988082348741561964516148197776110323581423800429751880383178430296416384978052662540451464236950154372290444819242526339724727755372028367612233140452755328181529638887107210867274745595602918620135732098423503356981704302231953474664667838396644265370703825667756978382676143106568194200775798725448137345332679521829966869966268975935330693818311826037979822904224956476109468201955118135219258317189939548603786162277173854562306587467901408672332763671875";

    const F32_SECOND_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS: &str = "23509884914498053672149124358850538621499114215048837615401376489965919354407919428240347770042717456817626953125";
    const F32_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS: &str = "23509886315796517996966195282580121911415245495310779491917148247034203244199002114100949256680905818939208984375";

    fn numeric_digit_group_count(bytes: &[u8]) -> usize {
        usize::from(u16::from_be_bytes(*bytes.first_chunk::<2>().unwrap()))
    }

    fn assert_f64_bits_from_integer_text_with_decimal_exponent(
        digits: &str,
        decimal_exponent: i32,
        expected_bits: u64,
    ) {
        for (sign, prefix, sign_bit) in [(0x0000, "", 0), (0x4000, "-", 1_u64 << 63)] {
            let bytes =
                numeric_from_integer_text_with_decimal_exponent(sign, digits, decimal_exponent);
            let value = numeric_to_f64(&bytes).unwrap();
            assert_eq!(value.to_bits(), expected_bits | sign_bit);
            let text = format!("{prefix}{digits}e{decimal_exponent}");
            assert_eq!(value.to_bits(), text.parse::<f64>().unwrap().to_bits());
        }
    }

    fn assert_f32_bits_from_integer_text_with_decimal_exponent(
        digits: &str,
        decimal_exponent: i32,
        expected_bits: u32,
    ) {
        for (sign, prefix, sign_bit) in [(0x0000, "", 0), (0x4000, "-", 1_u32 << 31)] {
            let bytes =
                numeric_from_integer_text_with_decimal_exponent(sign, digits, decimal_exponent);
            let value = numeric_to_f32(&bytes).unwrap();
            assert_eq!(value.to_bits(), expected_bits | sign_bit);
            let text = format!("{prefix}{digits}e{decimal_exponent}");
            assert_eq!(value.to_bits(), text.parse::<f32>().unwrap().to_bits());
        }
    }

    #[test]
    fn numeric_to_f64_longest_midpoint_ties_to_even() {
        let digits = F64_SECOND_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS;
        assert_eq!(digits.len(), F64_MIDPOINT_MAX_SIGNIFICANT_DIGITS);
        let bytes = numeric_from_integer_text_with_decimal_exponent(0x0000, digits, -1075);
        assert_eq!(
            numeric_digit_group_count(&bytes),
            NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS
        );
        assert_eq!(&bytes[8..10], &[0, digits.as_bytes()[0] - b'0']);
        assert_f64_bits_from_integer_text_with_decimal_exponent(
            digits,
            -1075,
            0x001f_ffff_ffff_fffe,
        );
    }

    #[test]
    fn numeric_to_f64_digit_beyond_cap_after_longest_midpoint_rounds_up() {
        let digits = format!(
            "{F64_SECOND_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS}{}1",
            "0".repeat(131)
        );
        assert_eq!(digits.len(), 900);
        let bytes = numeric_from_integer_text_with_decimal_exponent(0x0000, &digits, -1207);
        assert!(numeric_digit_group_count(&bytes) > NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS);
        assert_eq!(&bytes[8..10], &[0, digits.as_bytes()[0] - b'0']);
        assert_f64_bits_from_integer_text_with_decimal_exponent(
            &digits,
            -1207,
            0x001f_ffff_ffff_ffff,
        );
    }

    #[test]
    fn numeric_to_f64_midpoint_below_twice_min_positive_ties_to_even() {
        let digits = F64_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS;
        assert_eq!(digits.len(), F64_MIDPOINT_MAX_SIGNIFICANT_DIGITS);
        assert_f64_bits_from_integer_text_with_decimal_exponent(
            digits,
            -1075,
            0x0020_0000_0000_0000,
        );
    }

    #[test]
    fn numeric_to_f64_truncated_midpoint_rounds_down() {
        let digits = &F64_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS
            [..F64_MIDPOINT_MAX_SIGNIFICANT_DIGITS - 1];
        assert_f64_bits_from_integer_text_with_decimal_exponent(
            digits,
            -1074,
            0x001f_ffff_ffff_ffff,
        );
    }

    #[test]
    fn numeric_to_f32_second_midpoint_below_twice_min_positive_ties_to_even() {
        assert_f32_bits_from_integer_text_with_decimal_exponent(
            F32_SECOND_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS,
            -150,
            0x00ff_fffe,
        );
    }

    #[test]
    fn numeric_to_f32_digit_beyond_cap_after_midpoint_rounds_up() {
        let digits = format!(
            "{F32_SECOND_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS}{}1",
            "0".repeat(900)
        );
        let decimal_exponent = -150 - 901;
        let bytes =
            numeric_from_integer_text_with_decimal_exponent(0x0000, &digits, decimal_exponent);
        assert!(numeric_digit_group_count(&bytes) > NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS);
        assert_f32_bits_from_integer_text_with_decimal_exponent(
            &digits,
            decimal_exponent,
            0x00ff_ffff,
        );
    }

    #[test]
    fn numeric_to_f32_midpoint_below_twice_min_positive_ties_to_even() {
        assert_f32_bits_from_integer_text_with_decimal_exponent(
            F32_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS,
            -150,
            0x0100_0000,
        );
    }

    #[test]
    fn numeric_to_f32_truncated_midpoint_rounds_down() {
        let digits = &F32_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS
            [..F32_MIDPOINT_BELOW_TWICE_MIN_POSITIVE_DIGITS.len() - 1];
        assert_f32_bits_from_integer_text_with_decimal_exponent(digits, -149, 0x00ff_ffff);
    }

    const PREFIX: [u8; 3] = [0xAA, 0xBB, 0xCC];
    const INTEGER_DIGITS_MAX: usize = (i16::MAX as usize + 1) * NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS;
    const DSCALE_MAX: usize = NUMERIC_DSCALE_MAX as usize;

    fn assert_normalized(value: &[u8]) {
        let (header, digit_bytes) = value.split_first_chunk::<8>().unwrap();
        let ndigits = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let weight = i16::from_be_bytes([header[2], header[3]]);
        let sign = u16::from_be_bytes([header[4], header[5]]);
        let dscale = u16::from_be_bytes([header[6], header[7]]);
        assert_eq!(digit_bytes.len(), 2 * ndigits);
        assert!(dscale <= NUMERIC_DSCALE_MAX);
        let digits: Vec<u16> = digit_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        assert!(digits.iter().all(|&digit| digit < 10000), "{digits:?}");
        assert!(
            [
                NUMERIC_POS,
                NUMERIC_NEG,
                NUMERIC_NAN,
                NUMERIC_PINF,
                NUMERIC_NINF
            ]
            .contains(&sign),
            "{sign:#06x}"
        );
        match (sign, digits.as_slice()) {
            (NUMERIC_NAN | NUMERIC_PINF | NUMERIC_NINF, _) => {
                assert_eq!((ndigits, weight, dscale), (0, 0, 0));
            }
            (_, []) => assert_eq!((weight, sign), (0, NUMERIC_POS)),
            (_, [first, .., last] | [first @ last]) => {
                assert_ne!(*first, 0);
                assert_ne!(*last, 0);
            }
        }
    }

    fn checked_payload(mut buf: Vec<u8>) -> Vec<u8> {
        assert_eq!(buf[..PREFIX.len()], PREFIX);
        let payload = buf.split_off(PREFIX.len());
        let (length, value) = payload.split_first_chunk::<4>().unwrap();
        assert_eq!(
            usize::try_from(i32::from_be_bytes(*length)).unwrap(),
            value.len()
        );
        assert_normalized(value);
        value.to_vec()
    }

    fn encoded_text_with_prefix(text: &[u8]) -> (Vec<u8>, Result<(), ConversionReason>) {
        let mut buf = PREFIX.to_vec();
        let result = encode_numeric_text(text, &mut buf, None);
        if result.is_err() {
            assert_eq!(buf, PREFIX, "{:?}", String::from_utf8_lossy(text));
        }
        (buf, result)
    }

    fn encoded_text(text: &[u8]) -> Result<Vec<u8>, ConversionReason> {
        let (buf, result) = encoded_text_with_prefix(text);
        result.map(|()| checked_payload(buf))
    }

    fn encoded_text_ok(text: &str) -> Vec<u8> {
        encoded_text(text.as_bytes())
            .map_err(|reason| format!("{text:?}: {reason}"))
            .unwrap()
    }

    fn text_numeric_string(text: &str) -> String {
        numeric_to_string(&encoded_text_ok(text)).unwrap()
    }

    fn numeric(weight: i16, sign: u16, dscale: u16, digits: &[i16]) -> Vec<u8> {
        make_numeric(digits.len() as i16, weight, sign, dscale, digits)
    }

    fn assert_malformed(text: &[u8]) {
        assert!(
            matches!(
                encoded_text(text),
                Err(ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX))
            ),
            "{:?}",
            String::from_utf8_lossy(text)
        );
    }

    fn assert_overflow(text: &[u8]) {
        assert!(
            matches!(
                encoded_text(text),
                Err(ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW))
            ),
            "{:?}",
            String::from_utf8_lossy(&text[..text.len().min(64)])
        );
    }

    fn canonical_decimal(negative: bool, integer: &str, fraction: &str, exponent: i64) -> String {
        let all = format!("{integer}{fraction}");
        let point = integer.len() as i64 + exponent;
        let (shifted_integer, shifted_fraction) = match point {
            ..=0 => (
                String::new(),
                format!("{}{all}", "0".repeat(point.unsigned_abs() as usize)),
            ),
            _ if point as usize >= all.len() => (
                format!("{all}{}", "0".repeat(point as usize - all.len())),
                String::new(),
            ),
            _ => (
                all[..point as usize].to_string(),
                all[point as usize..].to_string(),
            ),
        };
        let trimmed_integer = match shifted_integer.trim_start_matches('0') {
            "" => "0",
            trimmed => trimmed,
        };
        let is_zero = trimmed_integer == "0" && shifted_fraction.bytes().all(|byte| byte == b'0');
        let sign = match negative && !is_zero {
            true => "-",
            false => "",
        };
        match shifted_fraction.is_empty() {
            true => format!("{sign}{trimmed_integer}"),
            false => format!("{sign}{trimmed_integer}.{shifted_fraction}"),
        }
    }

    fn radix_to_decimal(digits: &str, radix: u32) -> String {
        let mut decimal_le = vec![0_u32];
        for digit in digits.chars().filter_map(|c| c.to_digit(radix)) {
            let mut carry = digit;
            for decimal_digit in decimal_le.iter_mut() {
                let value = *decimal_digit * radix + carry;
                *decimal_digit = value % 10;
                carry = value / 10;
            }
            while carry != 0 {
                decimal_le.push(carry % 10);
                carry /= 10;
            }
        }
        while decimal_le.len() > 1 && decimal_le.last() == Some(&0) {
            decimal_le.pop();
        }
        decimal_le
            .iter()
            .rev()
            .map(|&digit| char::from(b'0' + digit as u8))
            .collect()
    }

    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, bound: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) % bound
        }

        fn digits(&mut self, length: u64) -> String {
            core::iter::repeat_with(|| match self.below(3) {
                0 => '0',
                _ => char::from(b'0' + self.below(10) as u8),
            })
            .take(length as usize)
            .collect()
        }
    }

    fn with_underscores(digits: &str) -> String {
        let mut text = String::new();
        for (index, digit) in digits.chars().enumerate() {
            if index > 0 {
                text.push('_');
            }
            text.push(digit);
        }
        text
    }

    #[test]
    fn encode_numeric_text_exact_bytes() {
        let cases: [(&str, Vec<u8>); 16] = [
            ("0", numeric(0, NUMERIC_POS, 0, &[])),
            ("1", numeric(0, NUMERIC_POS, 0, &[1])),
            ("-1", numeric(0, NUMERIC_NEG, 0, &[1])),
            ("12345", numeric(1, NUMERIC_POS, 0, &[1, 2345])),
            ("-12345.6789", numeric(1, NUMERIC_NEG, 4, &[1, 2345, 6789])),
            ("1.50", numeric(0, NUMERIC_POS, 2, &[1, 5000])),
            ("0.0001", numeric(-1, NUMERIC_POS, 4, &[1])),
            ("0.00000001", numeric(-2, NUMERIC_POS, 8, &[1])),
            ("10000", numeric(1, NUMERIC_POS, 0, &[1])),
            ("100000000", numeric(2, NUMERIC_POS, 0, &[1])),
            ("100000001", numeric(2, NUMERIC_POS, 0, &[1, 0, 1])),
            ("1.2300", numeric(0, NUMERIC_POS, 4, &[1, 2300])),
            ("1.00000000", numeric(0, NUMERIC_POS, 8, &[1])),
            ("9999.9999", numeric(0, NUMERIC_POS, 4, &[9999, 9999])),
            ("1e131071", numeric(i16::MAX, NUMERIC_POS, 0, &[1000])),
            ("0x2710", numeric(1, NUMERIC_POS, 0, &[1])),
        ];
        for (text, expected) in cases {
            assert_eq!(encoded_text_ok(text), expected, "{text}");
        }
    }

    #[test]
    fn encode_numeric_text_special_values() {
        let cases = [
            ("NaN", NUMERIC_NAN),
            ("nan", NUMERIC_NAN),
            ("NAN", NUMERIC_NAN),
            ("nAn", NUMERIC_NAN),
            (" \t NaN \n", NUMERIC_NAN),
            ("Infinity", NUMERIC_PINF),
            ("infinity", NUMERIC_PINF),
            ("INFINITY", NUMERIC_PINF),
            ("+Infinity", NUMERIC_PINF),
            ("-Infinity", NUMERIC_NINF),
            ("inf", NUMERIC_PINF),
            ("INF", NUMERIC_PINF),
            ("+inf", NUMERIC_PINF),
            ("-inf", NUMERIC_NINF),
            ("-iNf", NUMERIC_NINF),
            ("\r\x0b\x0c-Infinity\t", NUMERIC_NINF),
        ];
        for (text, sign) in cases {
            assert_eq!(encoded_text_ok(text), numeric(0, sign, 0, &[]), "{text}");
        }
        for text in [
            "+NaN",
            "-NaN",
            "NaN1",
            "NaNx",
            "Na",
            "N",
            "nann",
            "- inf",
            "-+inf",
            "infin",
            "infinit",
            "Infinityy",
            "Infinity1",
            "inf1",
            "in",
            "i",
            "+",
            "-",
            "NaN NaN",
            "In finity",
        ] {
            assert_malformed(text.as_bytes());
        }
    }

    #[test]
    fn encode_numeric_text_canonical_inputs_round_trip() {
        let digits = "123456789";
        for integer_length in 1..=9 {
            for fraction_length in 0..=9 {
                let integer = &digits[..integer_length];
                let fraction = &digits[9 - fraction_length..];
                for sign in ["", "-"] {
                    let text = match fraction_length {
                        0 => format!("{sign}{integer}"),
                        _ => format!("{sign}{integer}.{fraction}"),
                    };
                    assert_eq!(text_numeric_string(&text), text);
                    let zero_integer = match fraction_length {
                        0 => continue,
                        _ => format!("{sign}0.{fraction}"),
                    };
                    assert_eq!(text_numeric_string(&zero_integer), zero_integer);
                    let shifted = format!("{sign}0.{}{fraction}", "0".repeat(integer_length));
                    assert_eq!(text_numeric_string(&shifted), shifted);
                }
            }
        }
    }

    #[test]
    fn encode_numeric_text_group_alignment_bytes() {
        let integer_cases: [(&str, i16, &[i16]); 9] = [
            ("1", 0, &[1]),
            ("12", 0, &[12]),
            ("123", 0, &[123]),
            ("1234", 0, &[1234]),
            ("12345", 1, &[1, 2345]),
            ("123456", 1, &[12, 3456]),
            ("1234567", 1, &[123, 4567]),
            ("12345678", 1, &[1234, 5678]),
            ("123456789", 2, &[1, 2345, 6789]),
        ];
        for (text, weight, digits) in integer_cases {
            assert_eq!(
                encoded_text_ok(text),
                numeric(weight, NUMERIC_POS, 0, digits)
            );
        }
        let fraction_cases: [(&str, &[i16]); 9] = [
            ("0.1", &[1000]),
            ("0.12", &[1200]),
            ("0.123", &[1230]),
            ("0.1234", &[1234]),
            ("0.12345", &[1234, 5000]),
            ("0.123456", &[1234, 5600]),
            ("0.1234567", &[1234, 5670]),
            ("0.12345678", &[1234, 5678]),
            ("0.123456789", &[1234, 5678, 9000]),
        ];
        for (text, digits) in fraction_cases {
            let dscale = (text.len() - 2) as u16;
            assert_eq!(
                encoded_text_ok(text),
                numeric(-1, NUMERIC_POS, dscale, digits)
            );
        }
    }

    #[test]
    fn encode_numeric_text_leading_and_trailing_zeros() {
        let cases = [
            ("000123", "123"),
            ("-000123", "-123"),
            ("0000", "0"),
            ("00000.5", "0.5"),
            ("0.000001", "0.000001"),
            ("0.00000001", "0.00000001"),
            ("000.000100", "0.000100"),
            ("10000", "10000"),
            ("100000000", "100000000"),
            ("1.2300", "1.2300"),
            ("1.00000000", "1.00000000"),
            ("1000.0001", "1000.0001"),
            ("10000.00010000", "10000.00010000"),
            ("0010000.0", "10000.0"),
            ("1.", "1"),
            ("-1.", "-1"),
            (".5", "0.5"),
            ("-.5", "-0.5"),
            ("+.5", "0.5"),
            ("+1", "1"),
        ];
        for (text, expected) in cases {
            assert_eq!(text_numeric_string(text), expected, "{text}");
        }
        assert_eq!(encoded_text_ok("1.2300"), encoded_text_ok("1_2_300e-4"));
        assert_eq!(
            encoded_text_ok("1.00000000"),
            numeric(0, NUMERIC_POS, 8, &[1])
        );
        assert_eq!(
            encoded_text_ok("0.000001"),
            numeric(-2, NUMERIC_POS, 6, &[100])
        );
    }

    #[test]
    fn encode_numeric_text_zero_forms() {
        let cases: [(&str, u16); 16] = [
            ("0", 0),
            ("-0", 0),
            ("+0", 0),
            ("000", 0),
            ("0.000", 3),
            ("-0.000", 3),
            (".0", 1),
            ("-.0", 1),
            ("0.", 0),
            ("0e5", 0),
            ("0e-5", 5),
            ("-0e-5", 5),
            ("0.00e1", 1),
            ("0.00e-1", 3),
            ("0e1000000000", 0),
            ("0_0.0_0", 2),
        ];
        for (text, dscale) in cases {
            assert_eq!(
                encoded_text_ok(text),
                numeric(0, NUMERIC_POS, dscale, &[]),
                "{text}"
            );
        }
        for text in ["0x0", "-0x0", "0o0", "0b0", "0x0000", "-0b_0_0"] {
            assert_eq!(
                encoded_text_ok(text),
                numeric(0, NUMERIC_POS, 0, &[]),
                "{text}"
            );
        }
    }

    #[test]
    fn encode_numeric_text_exponent_shifts() {
        for exponent in 1..=9 {
            assert_eq!(
                text_numeric_string(&format!("1e{exponent}")),
                format!("1{}", "0".repeat(exponent))
            );
            assert_eq!(
                text_numeric_string(&format!("1e-{exponent}")),
                format!("0.{}1", "0".repeat(exponent - 1))
            );
            assert_eq!(
                text_numeric_string(&format!("-1E+{exponent}")),
                format!("-1{}", "0".repeat(exponent))
            );
        }
        let cases = [
            ("123.456e2", "12345.6"),
            ("123.456e-2", "1.23456"),
            ("123.456e3", "123456"),
            ("123.456e4", "1234560"),
            ("123.456e-3", "0.123456"),
            ("123.456e-4", "0.0123456"),
            ("1.5e-1", "0.15"),
            ("1.5e1", "15"),
            ("1.500e1", "15.00"),
            ("15e-1", "1.5"),
            ("1234e-4", "0.1234"),
            ("12340000e-4", "1234.0000"),
            ("-2.5e-3", "-0.0025"),
            ("1e0", "1"),
            ("1e-0", "1"),
            ("1e+0", "1"),
            ("1e0005", "100000"),
            ("1e00000000000000000000001", "10"),
            ("1e-00000000000000000000001", "0.1"),
            ("1e0_000_000_000_000_000_000_001", "10"),
            ("1e1_0", "10000000000"),
            ("1e-0_1", "0.1"),
            ("1_0e1", "100"),
            (".5e1", "5"),
            (".5e-1", "0.05"),
            ("5.e-1", "0.5"),
            ("0.0001e4", "1"),
            ("0.00010e4", "1.0"),
            ("  1.5e2  ", "150"),
        ];
        for (text, expected) in cases {
            assert_eq!(text_numeric_string(text), expected, "{text}");
        }
        assert_eq!(encoded_text_ok("1e4"), numeric(1, NUMERIC_POS, 0, &[1]));
        assert_eq!(encoded_text_ok("1e-4"), numeric(-1, NUMERIC_POS, 4, &[1]));
        assert_eq!(
            encoded_text_ok("1e-5"),
            numeric(-2, NUMERIC_POS, 5, &[1000])
        );
        assert_eq!(encoded_text_ok("1e3"), numeric(0, NUMERIC_POS, 0, &[1000]));
    }

    #[test]
    fn encode_numeric_text_underscores() {
        let cases = [
            ("1_000", "1000"),
            ("1_000.000_1", "1000.0001"),
            ("-1_2_3_4_5.6_7", "-12345.67"),
            (".5_5", "0.55"),
            ("0_0_1", "1"),
            ("1_0000_0000", "100000000"),
            (
                "1e5_0",
                "100000000000000000000000000000000000000000000000000",
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(text_numeric_string(text), expected, "{text}");
        }
        for text in [
            "_1", "1_", "1__0", "1._5", "1_.5", "._5", "1_e5", "1e_5", "1e5_", "1e5__0", "1e-_5",
            "_", "-_1", "1_ ", "1.5_", "1.5__5", "1_000_", "1e+_1",
        ] {
            assert_malformed(text.as_bytes());
        }
    }

    #[test]
    fn encode_numeric_text_paths_agree() {
        let digits = "123456789";
        for integer_length in 0..=9 {
            for fraction_length in 0..=9 {
                if integer_length + fraction_length == 0 {
                    continue;
                }
                let integer = &digits[..integer_length];
                let fraction = &digits[9 - fraction_length..];
                let plain = format!("{integer}.{fraction}");
                let expected = encoded_text_ok(&plain);
                let underscored = format!(
                    "{}.{}",
                    with_underscores(integer),
                    with_underscores(fraction)
                );
                assert_eq!(encoded_text_ok(&underscored), expected, "{underscored}");
                for shift in 0..=6_usize {
                    let shifted = format!("{integer}{fraction}e-{}", fraction_length);
                    assert_eq!(encoded_text_ok(&shifted), expected, "{shifted}");
                    let zeros = "0".repeat(shift);
                    let padded = format!("{zeros}{integer}.{fraction}{zeros}e0");
                    let mut expected_padded = expected.clone();
                    let dscale = (fraction_length + shift) as u16;
                    expected_padded[6..8].copy_from_slice(&dscale.to_be_bytes());
                    assert_eq!(encoded_text_ok(&padded), expected_padded, "{padded}");
                }
            }
        }
    }

    #[test]
    fn encode_numeric_text_matches_reference() {
        let mut random = Lcg(0x5eed);
        for _ in 0..4000 {
            let integer_length = random.below(14);
            let integer = random.digits(integer_length);
            let fraction_length = random.below(14);
            let fraction = random.digits(fraction_length);
            let has_point = !fraction.is_empty() || random.below(4) == 0;
            if integer.is_empty() && fraction.is_empty() {
                continue;
            }
            let exponent = match random.below(3) {
                0 => 0,
                _ => random.below(41) as i64 - 20,
            };
            let negative = random.below(2) == 0;
            let underscores = random.below(4) == 0;
            let render = |digits: &str| match underscores {
                true => with_underscores(digits),
                false => digits.to_string(),
            };
            let mut text = String::new();
            text.push_str(["", " ", "\t\n"][random.below(3) as usize]);
            text.push_str(match (negative, random.below(2)) {
                (true, _) => "-",
                (false, 0) => "+",
                (false, _) => "",
            });
            text.push_str(&render(&integer));
            if has_point {
                text.push('.');
                text.push_str(&render(&fraction));
            }
            if exponent != 0 || random.below(8) == 0 {
                text.push_str(["e", "E"][random.below(2) as usize]);
                text.push_str(&exponent.to_string());
            }
            text.push_str(["", " ", "\r\x0b\x0c"][random.below(3) as usize]);
            assert_eq!(
                text_numeric_string(&text),
                canonical_decimal(negative, &integer, &fraction, exponent),
                "{text:?}"
            );
        }
    }

    #[test]
    fn encode_numeric_text_whitespace() {
        for text in [
            " 1.5",
            "1.5 ",
            "\t1.5\t",
            "\n1.5\n",
            "\x0b1.5\x0b",
            "\x0c1.5\x0c",
            "\r1.5\r",
            " \t\n\x0b\x0c\r1.5 \t\n\x0b\x0c\r",
        ] {
            assert_eq!(text_numeric_string(text), "1.5", "{text:?}");
        }
        for text in [
            "",
            " ",
            " \t\n\x0b\x0c\r",
            "1 2",
            "1.5 x",
            "- 1",
            "+ 1",
            "1. 5",
            "1 .5",
            "1e 5",
            "1 e5",
            "0x 1",
            "0 x1",
            "1\u{a0}",
            "\u{a0}1",
            "\u{85}1",
            "\x001",
            "1\x00",
            "1\x002",
            "1\x00 ",
            "\x1c1",
        ] {
            assert_malformed(text.as_bytes());
        }
    }

    #[test]
    fn encode_numeric_text_malformed() {
        for text in [
            "+",
            "-",
            ".",
            "+.",
            "-.",
            "..",
            "1..5",
            "1.5.5",
            "--1",
            "+-1",
            "-+1",
            "++1",
            "e5",
            ".e5",
            "e",
            "1e",
            "1e+",
            "1e-",
            "1E",
            "1e1.5",
            "1e1e1",
            "1ee1",
            "abc",
            "1a",
            "1.5a",
            "0x1.5",
            "0x1p1",
            "0b12",
            "0b2",
            "0o8",
            "0o18",
            "0xg",
            "0x",
            "0X",
            "0o",
            "0b",
            "0x_",
            "0x__1",
            "0x1_",
            "0x1__F",
            "0x-1",
            "0x+1",
            "-0x",
            "00x1",
            "0x1 1",
            "1x1",
            "1,5",
            "1'000",
            "\u{ff11}",
            "1\u{e9}",
            "\u{e9}",
            "\u{663}",
            "0xF\u{ff}",
            "\u{1}",
            "Inf.",
            "1.5\x7f",
        ] {
            assert_malformed(text.as_bytes());
        }
        for bytes in [&b"\xff"[..], b"1\xff", b"\xc3\xa91", b"1.\x80", b"0x\xff"] {
            assert_malformed(bytes);
        }
    }

    #[test]
    fn encode_numeric_text_integer_weight_boundary() {
        let largest = "9".repeat(INTEGER_DIGITS_MAX);
        let value = encoded_text_ok(&largest);
        assert_eq!(value[..8], [0x80, 0x00, 0x7F, 0xFF, 0, 0, 0, 0]);
        assert_eq!(numeric_to_string(&value).unwrap(), largest);
        assert_eq!(
            text_numeric_string(&format!("-{largest}")),
            format!("-{largest}")
        );

        let power = format!("1{}", "0".repeat(INTEGER_DIGITS_MAX - 1));
        assert_eq!(
            encoded_text_ok(&power),
            numeric(i16::MAX, NUMERIC_POS, 0, &[1000])
        );
        assert_eq!(
            encoded_text_ok(&format!("{power}.5")),
            numeric(i16::MAX, NUMERIC_POS, 1, &{
                let mut digits = vec![0_i16; INTEGER_DIGITS_MAX / 4 + 1];
                digits[0] = 1000;
                digits[INTEGER_DIGITS_MAX / 4] = 5000;
                digits
            })
        );
        assert_eq!(
            encoded_text_ok(&format!("{}{power}", "0".repeat(1000))),
            encoded_text_ok(&power)
        );

        for text in [
            "9".repeat(INTEGER_DIGITS_MAX + 1),
            format!("1{}", "0".repeat(INTEGER_DIGITS_MAX)),
            format!("-1{}", "0".repeat(INTEGER_DIGITS_MAX)),
            format!("1{}.5", "0".repeat(INTEGER_DIGITS_MAX)),
            format!("1{}", "_0".repeat(INTEGER_DIGITS_MAX)),
            "1e131072".to_string(),
            "-1e131072".to_string(),
            "0.0001e131076".to_string(),
            "10e131071".to_string(),
            "1e1073741823".to_string(),
            "1e1073741824".to_string(),
            "1e-1073741824".to_string(),
            "1e2147483648".to_string(),
            "1e99999999999999999999999999".to_string(),
            "0e1073741824".to_string(),
            "0e-1073741824".to_string(),
        ] {
            assert_overflow(text.as_bytes());
        }
        assert_eq!(text_numeric_string("0.0001e131075"), power);
        assert_eq!(encoded_text_ok("1e131071"), encoded_text_ok("10e131070"));
    }

    #[test]
    fn encode_numeric_text_dscale_boundary() {
        let smallest = format!("0.{}1", "0".repeat(16_382));
        let value = encoded_text_ok(&smallest);
        assert_eq!(value, numeric(-4096, NUMERIC_POS, 16_383, &[10]));
        assert_eq!(numeric_to_string(&value).unwrap(), smallest);
        assert_eq!(encoded_text_ok("1e-16383"), value);
        assert_eq!(encoded_text_ok("0.1e-16382"), value);
        assert_eq!(
            encoded_text_ok(&format!("0.{}", "0".repeat(16_383))),
            numeric(0, NUMERIC_POS, 16_383, &[])
        );
        assert_eq!(
            encoded_text_ok("0e-16383"),
            numeric(0, NUMERIC_POS, 16_383, &[])
        );
        assert_eq!(
            text_numeric_string(&format!("1.{}", "9".repeat(16_383))),
            format!("1.{}", "9".repeat(16_383))
        );

        for text in [
            format!("0.{}1", "0".repeat(16_383)),
            format!("0.{}", "0".repeat(DSCALE_MAX + 1)),
            format!("1.{}", "0".repeat(DSCALE_MAX + 1)),
            format!("0.{}1", "1_".repeat(DSCALE_MAX)),
            "1e-16384".to_string(),
            "0e-16384".to_string(),
            "1.5e-16383".to_string(),
            "0e-1073741823".to_string(),
            "1e-1073741823".to_string(),
        ] {
            assert_overflow(text.as_bytes());
        }
    }

    #[test]
    fn encode_numeric_text_non_decimal_integers() {
        let cases: [(&str, &str); 26] = [
            ("0x1F", "31"),
            ("0X1f", "31"),
            ("0x_1F", "31"),
            ("0x1_F", "31"),
            ("0xff", "255"),
            ("0x1e5", "485"),
            ("0x2710", "10000"),
            ("0x10", "16"),
            ("-0x10", "-16"),
            ("+0x10", "16"),
            ("0x0001", "1"),
            ("  0x10  ", "16"),
            ("0o17", "15"),
            ("0O17", "15"),
            ("0o_7_7", "63"),
            ("-0o777", "-511"),
            ("0b101", "5"),
            ("0B101", "5"),
            ("0b_1_0", "2"),
            ("-0b1", "-1"),
            ("0xFFFFFFFF", "4294967295"),
            ("0x100000000", "4294967296"),
            ("0xFFFFFFFFFFFFFFFF", "18446744073709551615"),
            ("0x10000000000000000", "18446744073709551616"),
            ("0o1777777777777777777777", "18446744073709551615"),
            ("0o2000000000000000000000", "18446744073709551616"),
        ];
        for (text, expected) in cases {
            assert_eq!(text_numeric_string(text), expected, "{text}");
        }
        assert_eq!(encoded_text_ok("-0x10"), numeric(0, NUMERIC_NEG, 0, &[16]));
        assert_eq!(
            encoded_text_ok("0x5F5E100"),
            numeric(2, NUMERIC_POS, 0, &[1])
        );
        assert_eq!(
            encoded_text_ok(&format!("0b{}", "1".repeat(64))),
            encoded_text_ok("18446744073709551615")
        );
        assert_eq!(
            encoded_text_ok(&format!("0b1{}", "0".repeat(64))),
            encoded_text_ok("18446744073709551616")
        );
        assert_eq!(
            encoded_text_ok(&format!("0x{}", "f".repeat(32))),
            encoded_text_ok(&u128::MAX.to_string())
        );
        assert_eq!(
            encoded_text_ok(&format!("-0o{:o}", u128::MAX)),
            encoded_text_ok(&format!("-{}", u128::MAX))
        );
    }

    #[test]
    fn encode_numeric_text_long_non_decimal_integers() {
        let mut random = Lcg(0xbeef);
        for (prefix, radix, alphabet) in [
            ("0x", 16, &b"0123456789abcdefABCDEF"[..]),
            ("0o", 8, b"01234567"),
            ("0b", 2, b"01"),
        ] {
            for length in [1, 7, 8, 9, 31, 32, 33, 40, 64, 100, 257, 1000] {
                for _ in 0..4 {
                    let digits: String = core::iter::repeat_with(|| {
                        char::from(alphabet[random.below(alphabet.len() as u64) as usize])
                    })
                    .take(length)
                    .collect();
                    let expected = radix_to_decimal(&digits, radix);
                    assert_eq!(
                        text_numeric_string(&format!("{prefix}{digits}")),
                        expected,
                        "{prefix}{digits}"
                    );
                    let negative = match expected.as_str() {
                        "0" => expected.clone(),
                        _ => format!("-{expected}"),
                    };
                    assert_eq!(
                        text_numeric_string(&format!("-{prefix}{}", with_underscores(&digits))),
                        negative
                    );
                }
            }
        }
        let forty = "fedcba9876543210FEDCBA9876543210fedcba98";
        assert_eq!(
            text_numeric_string(&format!("0x{forty}")),
            radix_to_decimal(forty, 16)
        );
        assert_eq!(
            radix_to_decimal(&format!("{:x}", u128::MAX), 16),
            u128::MAX.to_string()
        );
    }

    #[test]
    fn encode_numeric_text_appends() {
        let mut buf = PREFIX.to_vec();
        encode_numeric_text(b"1.5", &mut buf, None).unwrap();
        encode_numeric_text(b"-0x10", &mut buf, None).unwrap();
        encode_numeric_text(b"NaN", &mut buf, None).unwrap();
        encode_numeric_text(b"1e4", &mut buf, None).unwrap();
        encode_numeric_text(b"1_0", &mut buf, None).unwrap();
        encode_numeric_text(b"1.5x", &mut buf, None).unwrap_err();
        encode_numeric_text(b"0x1g", &mut buf, None).unwrap_err();
        encode_numeric_text(b"0x1_", &mut buf, None).unwrap_err();
        encode_numeric_text(b"1e131072", &mut buf, None).unwrap_err();
        encode_numeric_text(b"1_0x", &mut buf, None).unwrap_err();
        encode_numeric_text(b"infx", &mut buf, None).unwrap_err();
        let mut expected = PREFIX.to_vec();
        for value in [
            numeric(0, NUMERIC_POS, 1, &[1, 5000]),
            numeric(0, NUMERIC_NEG, 0, &[16]),
            numeric(0, NUMERIC_NAN, 0, &[]),
            numeric(1, NUMERIC_POS, 0, &[1]),
            numeric(0, NUMERIC_POS, 0, &[10]),
        ] {
            expected.extend_from_slice(&(value.len() as i32).to_be_bytes());
            expected.extend_from_slice(&value);
        }
        assert_eq!(buf, expected);
    }

    #[test]
    fn encode_numeric_special_bytes() {
        let mut buf = PREFIX.to_vec();
        for sign in [NUMERIC_NAN, NUMERIC_PINF, NUMERIC_NINF] {
            encode_numeric_special(sign, &mut buf);
        }
        let mut expected = PREFIX.to_vec();
        for sign in [NUMERIC_NAN, NUMERIC_PINF, NUMERIC_NINF] {
            expected.extend_from_slice(&[0, 0, 0, 8, 0, 0, 0, 0]);
            expected.extend_from_slice(&sign.to_be_bytes());
            expected.extend_from_slice(&[0, 0]);
        }
        assert_eq!(buf, expected);
    }

    fn encoded_decimal_digits_with_prefix(
        negative: bool,
        digits: &str,
        dweight: i64,
        dscale: i64,
    ) -> (Vec<u8>, Result<(), ConversionReason>) {
        let mut buf = PREFIX.to_vec();
        let decimal_digits = digits.bytes().map(|byte| byte - b'0');
        let result =
            encode_numeric_decimal_digits(negative, decimal_digits, dweight, dscale, &mut buf);
        if result.is_err() {
            assert_eq!(buf, PREFIX);
        }
        (buf, result)
    }

    fn encoded_decimal_digits(
        negative: bool,
        digits: &str,
        dweight: i64,
        dscale: i64,
    ) -> Result<Vec<u8>, ConversionReason> {
        let (buf, result) = encoded_decimal_digits_with_prefix(negative, digits, dweight, dscale);
        result.map(|()| checked_payload(buf))
    }

    #[test]
    fn encode_numeric_decimal_digits_matches_text() {
        let mut random = Lcg(0xd16);
        for _ in 0..3000 {
            let length = random.below(30);
            let digits = random.digits(length);
            let dweight = random.below(41) as i64 - 20;
            let negative = random.below(2) == 0;
            let fraction_length = (digits.len() as i64 - 1 - dweight).max(0);
            let dscale = fraction_length + random.below(3) as i64;
            let value = encoded_decimal_digits(negative, &digits, dweight, dscale).unwrap();
            let text = match digits.is_empty() {
                true => format!("0e-{dscale}"),
                false => format!(
                    "{}0.{}e{}",
                    if negative { "-" } else { "" },
                    digits,
                    dweight + 1
                ),
            };
            let mut expected = encoded_text_ok(&text);
            expected[6..8].copy_from_slice(&(dscale as u16).to_be_bytes());
            assert_eq!(value, expected, "{text} dscale {dscale}");
        }
    }

    #[test]
    fn encode_numeric_decimal_digits_boundaries() {
        assert_eq!(
            encoded_decimal_digits(false, "", 0, 0).unwrap(),
            numeric(0, NUMERIC_POS, 0, &[])
        );
        assert_eq!(
            encoded_decimal_digits(true, "000", 5, 3).unwrap(),
            numeric(0, NUMERIC_POS, 3, &[])
        );
        assert_eq!(
            encoded_decimal_digits(true, "0", i64::MAX, 7).unwrap(),
            numeric(0, NUMERIC_POS, 7, &[])
        );
        assert_eq!(
            encoded_decimal_digits(false, "0", i64::MIN, 0).unwrap(),
            numeric(0, NUMERIC_POS, 0, &[])
        );
        assert_eq!(
            encoded_decimal_digits(false, "0001", 0, 3).unwrap(),
            numeric(-1, NUMERIC_POS, 3, &[10])
        );
        assert_eq!(
            encoded_decimal_digits(false, "00000001", 3, 4).unwrap(),
            numeric(-1, NUMERIC_POS, 4, &[1])
        );
        assert_eq!(
            encoded_decimal_digits(true, "10000", 4, 0).unwrap(),
            numeric(1, NUMERIC_NEG, 0, &[1])
        );
        assert_eq!(
            encoded_decimal_digits(false, "1", INTEGER_DIGITS_MAX as i64 - 1, 0).unwrap(),
            numeric(i16::MAX, NUMERIC_POS, 0, &[1000])
        );
        assert_eq!(
            encoded_decimal_digits(false, "1", -16_383, 16_383).unwrap(),
            numeric(-4096, NUMERIC_POS, 16_383, &[10])
        );
        for (digits, dweight, dscale) in [
            ("1", INTEGER_DIGITS_MAX as i64, 0),
            ("1", i64::MAX, 0),
            ("1", i64::MIN, 0),
            ("1", -(INTEGER_DIGITS_MAX as i64) - 1, 0),
            ("1", 0, DSCALE_MAX as i64 + 1),
            ("1", 0, -1),
            ("1", 0, i64::MAX),
            ("1", 0, i64::MIN),
            ("", 0, DSCALE_MAX as i64 + 1),
        ] {
            assert!(
                matches!(
                    encoded_decimal_digits(false, digits, dweight, dscale),
                    Err(ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW))
                ),
                "{digits} {dweight} {dscale}"
            );
        }
    }

    #[test]
    fn encode_numeric_finite_float_matches_text() {
        for value in [
            -f64::from_bits(1),
            f64::from_bits(1),
            -f64::MIN_POSITIVE,
            f64::MIN,
            f64::MAX,
            -f64::from_bits(0x000F_FFFF_FFFF_FFFF),
            0.1,
            1e21,
            1e22,
            123.45,
            1.0,
            -0.0,
            0.0,
            2_f64.powi(53) + 2.0,
        ] {
            let text = value.to_string();
            let mut value_buf = PREFIX.to_vec();
            encode_numeric_finite_float(value, &mut value_buf);
            let value_bytes = checked_payload(value_buf);
            let expected = match value == 0.0 {
                true => "0",
                false => text.as_str(),
            };
            assert_eq!(numeric_to_string(&value_bytes).unwrap(), expected);
            assert_eq!(value_bytes, encoded_text_ok(&text), "{text}");
        }
        for value in [
            0.1_f32,
            f32::MAX,
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            -1.5,
        ] {
            let text = value.to_string();
            let mut value_buf = PREFIX.to_vec();
            encode_numeric_finite_float(value, &mut value_buf);
            assert_eq!(checked_payload(value_buf), encoded_text_ok(&text), "{text}");
        }
    }

    #[test]
    fn encode_numeric_unscaled_matches_text() {
        let mut random = Lcg(0xa119);
        let mut unscaled_values = vec![
            0_u128,
            1,
            9999,
            10_000,
            u128::from(u64::MAX) - 1,
            u128::from(u64::MAX),
            u128::from(u64::MAX) + 1,
            10_u128.pow(16) - 1,
            10_u128.pow(16),
            10_u128.pow(19),
            10_u128.pow(28),
            10_u128.pow(29) - 1,
        ];
        for _ in 0..300 {
            let length = random.below(30);
            let digits = random.digits(length);
            unscaled_values.push(digits.parse().unwrap_or(0));
        }
        for unscaled in unscaled_values {
            for decimal_exponent in -30..=12 {
                for negative in [false, true] {
                    let dscale = (-decimal_exponent).max(0) as u16;
                    let mut buf = PREFIX.to_vec();
                    encode_numeric_unscaled(negative, unscaled, decimal_exponent, dscale, &mut buf);
                    let text = format!(
                        "{}{unscaled}e{decimal_exponent}",
                        if negative { "-" } else { "" }
                    );
                    assert_eq!(checked_payload(buf), encoded_text_ok(&text), "{text}");
                }
            }
        }
    }

    const SERVERS_BEFORE_16: [Option<u32>; 3] = [Some(15), Some(14), Some(0)];
    const SERVERS_SINCE_16: [Option<u32>; 4] = [None, Some(16), Some(18), Some(u32::MAX)];

    fn encoded_text_for_server(
        text: &[u8],
        server_major_version: Option<u32>,
    ) -> Result<Vec<u8>, String> {
        let mut buf = PREFIX.to_vec();
        match (
            encode_numeric_text(text, &mut buf, server_major_version),
            buf == PREFIX,
        ) {
            (Ok(()), _) => Ok(checked_payload(buf)),
            (Err(reason), true) => Err(format!("{reason:?}")),
            (Err(reason), false) => Err(format!("{reason:?} and bytes left in the buffer")),
        }
    }

    fn malformed() -> Result<Vec<u8>, String> {
        Err(format!(
            "{:?}",
            ConversionReason::Malformed(NUMERIC_INVALID_SYNTAX)
        ))
    }

    fn overflow() -> Result<Vec<u8>, String> {
        Err(format!(
            "{:?}",
            ConversionReason::OutOfRange(NUMERIC_VALUE_OVERFLOW)
        ))
    }

    fn assert_encoded_for_servers(
        text: &[u8],
        servers: &[Option<u32>],
        expected: &Result<Vec<u8>, String>,
    ) {
        for &server_major_version in servers {
            assert_eq!(
                &encoded_text_for_server(text, server_major_version),
                expected,
                "{:?} on {server_major_version:?}",
                String::from_utf8_lossy(text)
            );
        }
    }

    #[test]
    fn encode_numeric_text_grammar_shared_before_and_since_16() {
        for text in [
            "0",
            "-0",
            "+0",
            "1",
            "-1",
            "+1",
            "1.5",
            "-1.5",
            "+1.5",
            "0.0",
            "000123.4500",
            ".5",
            "-.5",
            "5.",
            "-5.",
            "1e5",
            "1E5",
            "1e+5",
            "1E-3",
            "-2.5e-3",
            ".5e1",
            "5.e-1",
            "1e0",
            "1e-0",
            "1e0005",
            "1e00000000000000000000001",
            "0e1073741822",
            "1e100000",
            "1e-16383",
            "0e-16383",
            "123456789012345678901234567890.123456789012345678901234567890",
            "0.000000000000000000000000000000000001",
            " 1.5",
            "1.5 ",
            " \t\n\x0b\x0c\r-1.5e2 \t\n\x0b\x0c\r",
            "NaN",
            "nan",
            " NaN ",
            "Infinity",
            "+Infinity",
            "-Infinity",
            "inf",
            "+inf",
            "-inf",
            "INF",
            "-InFiNiTy",
            "",
            " ",
            "+",
            "-",
            ".",
            "..",
            "1..5",
            "--1",
            "+-1",
            "e5",
            ".e5",
            "1e",
            "1E",
            "1e+",
            "1e-",
            "1e ",
            "1e + 5",
            "1e +",
            "1e\t",
            "1e+-5",
            "1e1.5",
            "1e1e1",
            "1ee1",
            "1 2",
            "1 e5",
            "- 1",
            "1.5x",
            "abc",
            "1,5",
            "_1",
            "1_",
            "1__0",
            "1._5",
            "0x",
            "0xg",
            "0x_",
            "0x1_",
            "0x1.5",
            "0b2",
            "0o8",
            "infx",
            "Inf.",
            "\u{a0}1",
            "1\u{a0}",
            "1\x00",
            "1e\x005",
            "1e\u{a0}5",
            "1e\u{85}5",
            "1e\x1c5",
            "1e131072",
            "1e-16384",
            "0e-16384",
            "1e1073741822x",
            "0e-1073741822",
        ] {
            let expected = encoded_text_for_server(text.as_bytes(), None);
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_BEFORE_16, &expected);
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_SINCE_16, &expected);
        }
        for bytes in [&b"\xff"[..], b"1\xff", b"1e\xff", b"1e5\xff", b"1e\xa05"] {
            let expected = encoded_text_for_server(bytes, None);
            assert_eq!(expected, malformed(), "{bytes:?}");
            assert_encoded_for_servers(bytes, &SERVERS_BEFORE_16, &expected);
        }
    }

    #[test]
    fn encode_numeric_text_underscores_and_radix_prefixes_since_16() {
        let cases = [
            ("1_000", "1000"),
            ("-1_000", "-1000"),
            ("1_0e1", "100"),
            ("1.5_5", "1.55"),
            ("1_000.000_1", "1000.0001"),
            ("1e1_0", "1e10"),
            ("1e-0_1", "1e-1"),
            ("0x1F", "31"),
            ("0X1f", "31"),
            ("-0x10", "-16"),
            ("+0x10", "16"),
            ("0x_1F", "31"),
            ("0o17", "15"),
            ("0O17", "15"),
            ("0b101", "5"),
            ("0B1_01", "5"),
            (" 0x10 ", "16"),
            ("0x0", "0"),
            ("0b0", "0"),
        ];
        for (text, plain) in cases {
            let expected = encoded_text_for_server(plain.as_bytes(), Some(15));
            assert!(expected.is_ok(), "{plain}");
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_SINCE_16, &expected);
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_BEFORE_16, &malformed());
        }
    }

    #[test]
    fn encode_numeric_text_strtol_exponent_before_16() {
        let cases = [
            ("1e 5", "1e5"),
            ("1e\t5", "1e5"),
            ("1e\n3", "1e3"),
            ("1e\x0b5", "1e5"),
            ("1e\x0c5", "1e5"),
            ("1e\r5", "1e5"),
            ("1e \t\n\x0b\x0c\r5", "1e5"),
            ("1e +5", "1e5"),
            ("1e -2", "1e-2"),
            ("1E  -3", "1e-3"),
            ("-1.5e -1", "-0.15"),
            (".5e 1", "5"),
            ("5.e -1", "0.5"),
            ("1e 5 ", "1e5"),
            (" 1e 5 ", "1e5"),
            ("1e 0", "1"),
            ("1e -0", "1"),
            ("1e 0005", "1e5"),
            ("1e 00000000000000000000001", "10"),
            ("1e 1073741822x", "invalid"),
            ("0e 1073741822", "0"),
        ];
        for (text, plain) in cases {
            let expected = match plain {
                "invalid" => malformed(),
                _ => {
                    let expected = encoded_text_for_server(plain.as_bytes(), None);
                    assert!(expected.is_ok(), "{plain}");
                    expected
                }
            };
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_BEFORE_16, &expected);
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_SINCE_16, &malformed());
        }
    }

    #[test]
    fn encode_numeric_text_exponent_bound_before_16() {
        let zero = encoded_text_for_server(b"0", None);
        let cases = [
            ("0e1073741823", overflow(), zero.clone()),
            ("0e+1073741823", overflow(), zero.clone()),
            ("0e-1073741823", overflow(), overflow()),
            ("0e1073741824", overflow(), overflow()),
            ("0e-1073741824", overflow(), overflow()),
            ("1e1073741823", overflow(), overflow()),
            ("1e-1073741823", overflow(), overflow()),
            ("1e1073741822", overflow(), overflow()),
            ("1e-1073741822", overflow(), overflow()),
            ("1e1073741823x", overflow(), malformed()),
            ("0e-1073741823x", overflow(), malformed()),
            ("1e 1073741823", overflow(), malformed()),
            ("1e2147483648", overflow(), overflow()),
            ("1e9223372036854775807", overflow(), overflow()),
            ("1e-9223372036854775808", overflow(), overflow()),
            ("1e9223372036854775808", overflow(), overflow()),
            ("1e99999999999999999999", overflow(), overflow()),
            ("1e-99999999999999999999", overflow(), overflow()),
            ("0e99999999999999999999", overflow(), overflow()),
            ("1e99999999999999999999x", overflow(), overflow()),
            ("1e 99999999999999999999", overflow(), malformed()),
        ];
        for (text, before_16, since_16) in cases {
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_BEFORE_16, &before_16);
            assert_encoded_for_servers(text.as_bytes(), &SERVERS_SINCE_16, &since_16);
        }
    }

    #[test]
    fn encode_numeric_text_appends_before_16() {
        let mut buf = PREFIX.to_vec();
        encode_numeric_text(b"1.5", &mut buf, Some(15)).unwrap();
        encode_numeric_text(b"1e -2", &mut buf, Some(15)).unwrap();
        encode_numeric_text(b"1_0", &mut buf, Some(15)).unwrap_err();
        encode_numeric_text(b"0x10", &mut buf, Some(15)).unwrap_err();
        encode_numeric_text(b"1e1073741823", &mut buf, Some(15)).unwrap_err();
        encode_numeric_text(b"1e1073741823x", &mut buf, Some(15)).unwrap_err();
        encode_numeric_text(b"1e1073741822", &mut buf, Some(15)).unwrap_err();
        encode_numeric_text(b"1e 5x", &mut buf, Some(15)).unwrap_err();
        encode_numeric_text(b"-inf", &mut buf, Some(15)).unwrap();
        encode_numeric_text(b"1e 4", &mut buf, Some(15)).unwrap();
        let mut expected = PREFIX.to_vec();
        for value in [
            numeric(0, NUMERIC_POS, 1, &[1, 5000]),
            numeric(-1, NUMERIC_POS, 2, &[100]),
            numeric(0, NUMERIC_NINF, 0, &[]),
            numeric(1, NUMERIC_POS, 0, &[1]),
        ] {
            expected.extend_from_slice(&(value.len() as i32).to_be_bytes());
            expected.extend_from_slice(&value);
        }
        assert_eq!(buf, expected);
    }
}
