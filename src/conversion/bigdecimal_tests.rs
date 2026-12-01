use super::*;

fn numeric(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&(digits.len() as u16).to_be_bytes());
    buf.extend_from_slice(&weight.to_be_bytes());
    buf.extend_from_slice(&sign.to_be_bytes());
    buf.extend_from_slice(&dscale.to_be_bytes());
    for digit in digits {
        buf.extend_from_slice(&digit.to_be_bytes());
    }
    buf
}

fn decoded(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> BigDecimal {
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(weight, sign, dscale, digits),
        &TypeRegistry::default(),
    )
    .unwrap()
}

fn unscaled_and_scale(decimal: &BigDecimal) -> (String, i64) {
    let (unscaled, scale) = decimal.as_bigint_and_exponent();
    (unscaled.to_string(), scale)
}

fn encoded_text(decimal: &BigDecimal) -> String {
    let mut buf = Vec::new();
    decimal
        .encode(oid::NUMERIC, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[..4], ((buf.len() - 4) as i32).to_be_bytes());
    String::from_utf8(buf[4..].to_vec()).unwrap()
}

#[test]
fn text_decode() {
    let decimal =
        BigDecimal::from_text(oid::NUMERIC, b"-123.450", &TypeRegistry::default()).unwrap();
    assert_eq!(unscaled_and_scale(&decimal), ("-123450".to_string(), 3));
}

#[test]
fn text_decode_beyond_rust_decimal_range() {
    let text = "123456789012345678901234567890123456789012345678901234567890.0123456789";
    let decimal =
        BigDecimal::from_text(oid::NUMERIC, text.as_bytes(), &TypeRegistry::default()).unwrap();
    assert_eq!(decimal.to_plain_string(), text);
}

#[test]
fn text_decode_special_values() {
    for text in ["NaN", "Infinity", "-Infinity"] {
        BigDecimal::from_text(oid::NUMERIC, text.as_bytes(), &TypeRegistry::default()).unwrap_err();
    }
}

#[test]
fn text_decode_wrong_oid() {
    BigDecimal::from_text(oid::INT4, b"1", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn binary_decode_zero() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 0, &[])),
        ("0".to_string(), 0)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 2, &[])),
        ("0".to_string(), 2)
    );
}

#[test]
fn binary_decode_integer() {
    assert_eq!(
        unscaled_and_scale(&decoded(1, NUMERIC_POS, 0, &[1, 2345])),
        ("12345".to_string(), 0)
    );
}

#[test]
fn binary_decode_integer_with_omitted_trailing_digits() {
    assert_eq!(
        unscaled_and_scale(&decoded(2, NUMERIC_POS, 0, &[1])),
        ("100000000".to_string(), 0)
    );
}

#[test]
fn binary_decode_fraction_matches_dscale() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_NEG, 2, &[123, 4500])),
        ("-12345".to_string(), 2)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 6, &[1, 5000])),
        ("1500000".to_string(), 6)
    );
    assert_eq!(
        unscaled_and_scale(&decoded(-2, NUMERIC_POS, 8, &[1])),
        ("1".to_string(), 8)
    );
}

#[test]
fn binary_decode_keeps_digits_beyond_dscale() {
    assert_eq!(
        unscaled_and_scale(&decoded(0, NUMERIC_POS, 1, &[1, 2340])),
        ("1234".to_string(), 3)
    );
}

#[test]
fn binary_decode_matches_text_decode() {
    let binary = decoded(
        4,
        NUMERIC_POS,
        10,
        &[1234, 5678, 9012, 3456, 7890, 123, 4567, 8900],
    );
    let text = BigDecimal::from_text(
        oid::NUMERIC,
        b"12345678901234567890.0123456789",
        &TypeRegistry::default(),
    )
    .unwrap();
    assert_eq!(unscaled_and_scale(&binary), unscaled_and_scale(&text));
}

#[test]
fn binary_decode_special_values() {
    for sign in [NUMERIC_NAN, NUMERIC_PINF, NUMERIC_NINF, 0x8000] {
        BigDecimal::from_binary(
            oid::NUMERIC,
            &numeric(0, sign, 0, &[]),
            &TypeRegistry::default(),
        )
        .unwrap_err();
    }
}

#[test]
fn binary_decode_invalid_input() {
    BigDecimal::from_binary(oid::NUMERIC, &[0; 7], &TypeRegistry::default()).unwrap_err();
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(0, NUMERIC_POS, 0, &[1])[..9],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    BigDecimal::from_binary(
        oid::NUMERIC,
        &numeric(0, NUMERIC_POS, 0, &[10000]),
        &TypeRegistry::default(),
    )
    .unwrap_err();
    BigDecimal::from_binary(
        oid::INT4,
        &numeric(0, NUMERIC_POS, 0, &[1]),
        &TypeRegistry::default(),
    )
    .unwrap_err();
}

#[test]
fn encode() {
    assert_eq!(encoded_text(&"12345.6789".parse().unwrap()), "12345.6789");
    assert_eq!(encoded_text(&"-0.50".parse().unwrap()), "-0.50");
    assert_eq!(encoded_text(&BigDecimal::from(0)), "0");
}

#[test]
fn encode_wrong_oid() {
    let mut buf = Vec::new();
    BigDecimal::from(1)
        .encode(oid::INT4, &mut buf, &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn natural_oid() {
    assert_eq!(
        BigDecimal::natural_oid(&TypeRegistry::default()),
        Some(oid::NUMERIC)
    );
}
