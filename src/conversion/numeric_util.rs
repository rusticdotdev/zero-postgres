//! Utility functions for decoding PostgreSQL NUMERIC binary format.

use core::fmt::Write;

use arrayvec::ArrayString;

use crate::error::ConversionReason;

// NUMERIC sign constants
const NUMERIC_NEG: u16 = 0x4000;
const NUMERIC_NAN: u16 = 0xC000;
const NUMERIC_PINF: u16 = 0xD000;
const NUMERIC_NINF: u16 = 0xF000;

const F64_MIDPOINT_MAX_SIGNIFICANT_DIGITS: usize = 768;
const NUMERIC_DIGIT_GROUP_DECIMAL_DIGITS: usize = 4;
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
    let (header, digit_bytes) = bytes
        .split_first_chunk::<8>()
        .ok_or_else(|| ConversionReason::Malformed("invalid NUMERIC length"))?;

    let ndigits = u16::from_be_bytes([header[0], header[1]]) as usize;
    let weight = i16::from_be_bytes([header[2], header[3]]) as i32;
    let sign = u16::from_be_bytes([header[4], header[5]]);
    let dscale = u16::from_be_bytes([header[6], header[7]]) as i32;

    // Handle special values
    match sign {
        NUMERIC_NAN => return Ok("NaN".to_string()),
        NUMERIC_PINF => return Ok("Infinity".to_string()),
        NUMERIC_NINF => return Ok("-Infinity".to_string()),
        _ => {}
    }

    // Zero case
    if ndigits == 0 {
        return if dscale > 0 {
            let mut s = "0.".to_string();
            for _ in 0..dscale {
                s.push('0');
            }
            Ok(s)
        } else {
            Ok("0".to_string())
        };
    }

    // Read base-10000 digits
    let (digit_pairs, _) = digit_bytes
        .get(..ndigits * 2)
        .ok_or_else(|| ConversionReason::Malformed("truncated NUMERIC data"))?
        .as_chunks::<2>();
    let mut digits = Vec::with_capacity(ndigits);
    for pair in digit_pairs {
        digits.push(i16::from_be_bytes(*pair));
    }

    // Build the string representation
    let mut result = String::new();

    // Add sign
    if sign == NUMERIC_NEG {
        result.push('-');
    }

    // Number of decimal digits before the decimal point
    // Each base-10000 digit represents 4 decimal digits
    let int_digits = (weight + 1) * 4;

    if int_digits <= 0 {
        // All digits are after decimal point
        result.push_str("0.");
        // Add leading zeros after decimal point
        for _ in 0..(-int_digits) {
            result.push('0');
        }
        // Add all digit groups (each group is 4 decimal digits)
        let mut frac_digits_written = -int_digits;
        for (i, &d) in digits.iter().enumerate() {
            let s = format!("{:04}", d);
            if i == ndigits - 1 && dscale > 0 {
                // Last group: only output up to dscale
                for c in s.chars() {
                    if frac_digits_written < dscale {
                        result.push(c);
                        frac_digits_written += 1;
                    }
                }
            } else {
                result.push_str(&s);
                frac_digits_written += 4;
            }
        }
        // Pad with trailing zeros if needed
        while frac_digits_written < dscale {
            result.push('0');
            frac_digits_written += 1;
        }
    } else {
        // Some digits before decimal point
        let mut d_idx = 0;

        // First digit group (may have fewer than 4 digits displayed)
        if d_idx < ndigits {
            let d = digits[d_idx];
            result.push_str(&d.to_string());
            d_idx += 1;
        }

        // Remaining integer part digits
        let full_int_groups = weight as usize;
        while d_idx <= full_int_groups && d_idx < ndigits {
            result.push_str(&format!("{:04}", digits[d_idx]));
            d_idx += 1;
        }

        // Pad with zeros if we have fewer digits than weight suggests
        while d_idx <= full_int_groups {
            result.push_str("0000");
            d_idx += 1;
        }

        // Decimal point and fractional part
        if dscale > 0 {
            result.push('.');

            let mut frac_digits_written = 0;
            while d_idx < ndigits && frac_digits_written < dscale {
                let s = format!("{:04}", digits[d_idx]);
                for c in s.chars() {
                    if frac_digits_written < dscale {
                        result.push(c);
                        frac_digits_written += 1;
                    }
                }
                d_idx += 1;
            }

            // Pad with trailing zeros if needed
            while frac_digits_written < dscale {
                result.push('0');
                frac_digits_written += 1;
            }
        }
    }

    Ok(result)
}

fn write_numeric_scientific_text(
    negative: bool,
    weight: i16,
    digit_groups: &[[u8; 2]],
    text: &mut ArrayString<NUMERIC_SCIENTIFIC_TEXT_CAPACITY>,
) -> Result<(), ConversionReason> {
    let mut significant_groups = digit_groups;
    let mut exponent = (i32::from(weight) + 1) * 4;
    while let Some(([0, 0], rest)) = significant_groups.split_first()
        && !rest.is_empty()
    {
        significant_groups = rest;
        exponent -= 4;
    }

    let (groups_within_cap, groups_beyond_cap) = significant_groups
        .split_at_checked(NUMERIC_SCIENTIFIC_TEXT_DIGIT_GROUPS)
        .unwrap_or((significant_groups, &[]));
    let text_too_long = |_: core::fmt::Error| ConversionReason::Malformed("NUMERIC text too long");

    text.write_str(if negative { "-0." } else { "0." })
        .map_err(text_too_long)?;

    for pair in groups_within_cap {
        let group = i16::from_be_bytes(*pair);
        if !(0..=9999).contains(&group) {
            return Err(ConversionReason::Malformed("invalid NUMERIC digit"));
        }
        for divisor in [1000, 100, 10, 1] {
            text.write_char(char::from(b'0' + (group / divisor % 10) as u8))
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

/// Decode PostgreSQL NUMERIC binary format to f64.
pub fn numeric_to_f64(bytes: &[u8]) -> Result<f64, ConversionReason> {
    let (header, digit_bytes) = bytes
        .split_first_chunk::<8>()
        .ok_or_else(|| ConversionReason::Malformed("NUMERIC too short"))?;

    let ndigits = u16::from_be_bytes([header[0], header[1]]) as usize;
    let weight = i16::from_be_bytes([header[2], header[3]]);
    let sign = u16::from_be_bytes([header[4], header[5]]);

    // Handle special values
    match sign {
        NUMERIC_NAN => return Ok(f64::NAN),
        NUMERIC_PINF => return Ok(f64::INFINITY),
        NUMERIC_NINF => return Ok(f64::NEG_INFINITY),
        _ => {}
    }

    // Zero case
    if ndigits == 0 {
        return Ok(0.0);
    }

    let (digit_groups, _) = digit_bytes
        .get(..ndigits * 2)
        .ok_or_else(|| ConversionReason::Malformed("truncated NUMERIC data"))?
        .as_chunks::<2>();

    let mut text = ArrayString::<NUMERIC_SCIENTIFIC_TEXT_CAPACITY>::new();
    write_numeric_scientific_text(sign == NUMERIC_NEG, weight, digit_groups, &mut text)?;
    let value = text
        .parse::<f64>()
        .map_err(|_error| ConversionReason::Malformed("invalid NUMERIC text"))?;

    if value.is_infinite() {
        return Err(ConversionReason::OutOfRange("NUMERIC value overflows f64"));
    }

    Ok(value)
}

/// Decode PostgreSQL NUMERIC binary format to f32.
pub fn numeric_to_f32(bytes: &[u8]) -> Result<f32, ConversionReason> {
    let (header, digit_bytes) = bytes
        .split_first_chunk::<8>()
        .ok_or_else(|| ConversionReason::Malformed("NUMERIC too short"))?;

    let ndigits = u16::from_be_bytes([header[0], header[1]]) as usize;
    let weight = i16::from_be_bytes([header[2], header[3]]);
    let sign = u16::from_be_bytes([header[4], header[5]]);

    // Handle special values
    match sign {
        NUMERIC_NAN => return Ok(f32::NAN),
        NUMERIC_PINF => return Ok(f32::INFINITY),
        NUMERIC_NINF => return Ok(f32::NEG_INFINITY),
        _ => {}
    }

    // Zero case
    if ndigits == 0 {
        return Ok(0.0);
    }

    let (digit_groups, _) = digit_bytes
        .get(..ndigits * 2)
        .ok_or_else(|| ConversionReason::Malformed("truncated NUMERIC data"))?
        .as_chunks::<2>();

    let mut text = ArrayString::<NUMERIC_SCIENTIFIC_TEXT_CAPACITY>::new();
    write_numeric_scientific_text(sign == NUMERIC_NEG, weight, digit_groups, &mut text)?;
    let value = text
        .parse::<f32>()
        .map_err(|_error| ConversionReason::Malformed("invalid NUMERIC text"))?;

    if value.is_infinite() {
        return Err(ConversionReason::OutOfRange("NUMERIC value overflows f32"));
    }

    Ok(value)
}

#[cfg(test)]
mod tests {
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
        write_numeric_scientific_text(true, i16::MIN, digit_groups, &mut text).unwrap();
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
}
