use super::*;

const ELEVEN_BITS_BINARY: [u8; 6] = [0, 0, 0, 11, 0xB3, 0xA0];

fn encoded<V: ToWireValue>(value: V, target_oid: Oid) -> Vec<u8> {
    let mut buf = Vec::new();
    value
        .encode(target_oid, &mut buf, &TypeRegistry::default())
        .unwrap();
    buf
}

#[test]
fn bit_string_encode() {
    let buf = encoded((&[0xB3_u8, 0xA0][..], 11_u32), oid::VARBIT);
    assert_eq!(buf[..4], 6_i32.to_be_bytes());
    assert_eq!(buf[4..], ELEVEN_BITS_BINARY);

    assert_eq!(encoded((vec![0xB3_u8, 0xA0], 11_u32), oid::BIT), buf);
}

#[test]
fn bit_string_encode_empty() {
    let buf = encoded((&[][..], 0_u32), oid::VARBIT);
    assert_eq!(buf[..4], 4_i32.to_be_bytes());
    assert_eq!(buf[4..], [0, 0, 0, 0]);
}

#[test]
fn bit_string_encode_appends() {
    let mut buf = vec![0xFF];
    (vec![0x80_u8], 1_u32)
        .encode(oid::VARBIT, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0xFF, 0, 0, 0, 5, 0, 0, 0, 1, 0x80]);
}

#[test]
fn bit_string_encode_byte_length_mismatch() {
    let mut buf = Vec::new();
    for (bytes, bit_length) in [
        (&[0xB3_u8][..], 11_u32),
        (&[0xB3, 0xA0, 0x00][..], 11),
        (&[0xB3][..], 0),
        (&[][..], 1),
    ] {
        (bytes, bit_length)
            .encode(oid::VARBIT, &mut buf, &TypeRegistry::default())
            .unwrap_err();
        assert!(buf.is_empty());
    }
}

#[test]
fn bit_string_encode_oid_mismatch() {
    let mut buf = Vec::new();
    (&[0x80_u8][..], 1_u32)
        .encode(oid::BYTEA, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn bit_string_encode_unspecified_oid() {
    let mut buf = Vec::new();
    (&[0x80_u8][..], 1_u32)
        .encode(0, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (vec![0x80_u8], 1_u32)
        .encode(0, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn bit_string_natural_oid() {
    assert_eq!(<(&[u8], u32)>::natural_oid(&TypeRegistry::default()), None);
    assert_eq!(
        <(Vec<u8>, u32)>::natural_oid(&TypeRegistry::default()),
        None
    );
}

#[test]
fn bit_string_binary() {
    assert_eq!(
        <(&[u8], u32)>::from_binary(oid::VARBIT, &ELEVEN_BITS_BINARY, &TypeRegistry::default())
            .unwrap(),
        (&[0xB3_u8, 0xA0][..], 11)
    );
    assert_eq!(
        <(Vec<u8>, u32)>::from_binary(oid::BIT, &ELEVEN_BITS_BINARY, &TypeRegistry::default())
            .unwrap(),
        (vec![0xB3, 0xA0], 11)
    );
    assert_eq!(
        <(&[u8], u32)>::from_binary(oid::VARBIT, &[0, 0, 0, 0], &TypeRegistry::default()).unwrap(),
        (&[][..], 0)
    );
}

#[test]
fn bit_string_binary_invalid() {
    for bytes in [
        &[][..],
        &[0, 0, 0],
        &[0, 0, 0, 11, 0xB3],
        &[0, 0, 0, 11, 0xB3, 0xA0, 0x00],
        &[0xFF, 0xFF, 0xFF, 0xFF],
        &[0x7F, 0xFF, 0xFF, 0xF9],
    ] {
        <(&[u8], u32)>::from_binary(oid::VARBIT, bytes, &TypeRegistry::default()).unwrap_err();
        <(Vec<u8>, u32)>::from_binary(oid::VARBIT, bytes, &TypeRegistry::default()).unwrap_err();
    }
    <(&[u8], u32)>::from_binary(oid::BYTEA, &ELEVEN_BITS_BINARY, &TypeRegistry::default())
        .unwrap_err();
    <(Vec<u8>, u32)>::from_binary(oid::BYTEA, &ELEVEN_BITS_BINARY, &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn bit_string_text() {
    assert_eq!(
        <(Vec<u8>, u32)>::from_text(oid::VARBIT, b"10110011101", &TypeRegistry::default()).unwrap(),
        (vec![0xB3, 0xA0], 11)
    );
    assert_eq!(
        <(Vec<u8>, u32)>::from_text(oid::BIT, b"11111111", &TypeRegistry::default()).unwrap(),
        (vec![0xFF], 8)
    );
    assert_eq!(
        <(Vec<u8>, u32)>::from_text(oid::VARBIT, b"", &TypeRegistry::default()).unwrap(),
        (vec![], 0)
    );
}

#[test]
fn bit_string_text_invalid() {
    <(Vec<u8>, u32)>::from_text(oid::VARBIT, b"1012", &TypeRegistry::default()).unwrap_err();
    <(Vec<u8>, u32)>::from_text(oid::VARBIT, b"x1F", &TypeRegistry::default()).unwrap_err();
    <(Vec<u8>, u32)>::from_text(oid::TEXT, b"101", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn bit_string_text_cannot_borrow() {
    <(&[u8], u32)>::from_text(oid::VARBIT, b"101", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn bit_string_roundtrip() {
    let value = (vec![0xDE_u8, 0xAD, 0xC0], 18_u32);
    let buf = encoded(&value, oid::VARBIT);
    assert_eq!(
        <(Vec<u8>, u32)>::from_binary(oid::VARBIT, &buf[4..], &TypeRegistry::default()).unwrap(),
        value
    );
}

#[test]
fn bit_string_at_byte_boundaries() {
    for (digits, bytes) in [
        (&b"1"[..], &[0x80_u8][..]),
        (b"1111111", &[0xFE]),
        (b"10000001", &[0x81]),
        (b"100000001", &[0x80, 0x80]),
        (b"1111111111111111", &[0xFF, 0xFF]),
        (b"00000000000000001", &[0x00, 0x00, 0x80]),
    ] {
        let bit_length = digits.len() as u32;
        assert_eq!(
            <(Vec<u8>, u32)>::from_text(oid::BIT, digits, &TypeRegistry::default()).unwrap(),
            (bytes.to_vec(), bit_length)
        );
        let buf = encoded((bytes, bit_length), oid::BIT);
        assert_eq!(buf[..4], ((4 + bytes.len()) as i32).to_be_bytes());
        assert_eq!(buf[4..8], bit_length.to_be_bytes());
        assert_eq!(
            <(&[u8], u32)>::from_binary(oid::BIT, &buf[4..], &TypeRegistry::default()).unwrap(),
            (bytes, bit_length)
        );
    }
}

#[test]
fn encode_error_names_the_maximum_bit_length() {
    let mut buf = Vec::new();
    let reason =
        encode_length_prefix_and_bit_length(MAX_BIT_LENGTH + 1, oid::VARBIT, &mut buf).unwrap_err();
    assert!(matches!(
        reason,
        ConversionReason::OutOfRange(description)
            if description == format!("bit string exceeds the maximum bit length {MAX_BIT_LENGTH}")
    ));
}
