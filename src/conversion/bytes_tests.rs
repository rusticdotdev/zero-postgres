use super::*;

#[test]
fn bytea_hex() {
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"\\xDEADBEEF", &TypeRegistry::default()).unwrap(),
        vec![0xDE, 0xAD, 0xBE, 0xEF]
    );
}

#[test]
fn bytea_hex_as_slice() {
    let decoded = <&[u8]>::from_text(oid::BYTEA, b"\\xDEADBEEF", &TypeRegistry::default());
    assert!(
        matches!(decoded, Err(_) | Ok([0xDE, 0xAD, 0xBE, 0xEF])),
        "{decoded:?}"
    );
}

#[test]
fn bytea_empty_hex_as_slice() {
    assert_eq!(
        <&[u8]>::from_text(oid::BYTEA, b"\\x", &TypeRegistry::default()).unwrap(),
        b""
    );
}

#[test]
fn bytea_escape_as_slice() {
    assert_eq!(
        <&[u8]>::from_text(oid::BYTEA, b"", &TypeRegistry::default()).unwrap(),
        b""
    );
    assert_eq!(
        <&[u8]>::from_text(oid::BYTEA, b"abc 123", &TypeRegistry::default()).unwrap(),
        b"abc 123"
    );
    <&[u8]>::from_text(oid::BYTEA, b"abc\\000def", &TypeRegistry::default()).unwrap_err();
    <&[u8]>::from_text(oid::BYTEA, b"a\\\\b", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn bytea_escape() {
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"", &TypeRegistry::default()).unwrap(),
        b""
    );
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"abc 123", &TypeRegistry::default()).unwrap(),
        b"abc 123"
    );
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"a\\000\\\\b", &TypeRegistry::default()).unwrap(),
        [0x61, 0x00, 0x5c, 0x62]
    );
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"\\377\\200\\037~", &TypeRegistry::default()).unwrap(),
        [0xff, 0x80, 0x1f, 0x7e]
    );
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"\\\\x41", &TypeRegistry::default()).unwrap(),
        b"\\x41"
    );
}

#[test]
fn bytea_escape_malformed() {
    Vec::<u8>::from_text(oid::BYTEA, b"abc\\", &TypeRegistry::default()).unwrap_err();
    Vec::<u8>::from_text(oid::BYTEA, b"\\12", &TypeRegistry::default()).unwrap_err();
    Vec::<u8>::from_text(oid::BYTEA, b"\\400", &TypeRegistry::default()).unwrap_err();
    Vec::<u8>::from_text(oid::BYTEA, b"\\128", &TypeRegistry::default()).unwrap_err();
    Vec::<u8>::from_text(oid::BYTEA, b"\\n", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn bytea_escape_all_bytes() {
    let original: Vec<u8> = (0..=u8::MAX).collect();
    let mut text = Vec::new();
    for &byte in &original {
        match byte {
            b'\\' => text.extend_from_slice(b"\\\\"),
            0x20..=0x7e => text.push(byte),
            _ => text.extend_from_slice(format!("\\{byte:03o}").as_bytes()),
        }
    }
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, &text, &TypeRegistry::default()).unwrap(),
        original
    );
}

#[test]
fn bytea_hex_any_case_and_empty() {
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"\\xdeadBEef00ff", &TypeRegistry::default()).unwrap(),
        [0xde, 0xad, 0xbe, 0xef, 0x00, 0xff]
    );
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"\\x", &TypeRegistry::default()).unwrap(),
        b""
    );
    assert_eq!(
        Vec::<u8>::from_text(oid::BYTEA, b"\\x5c78", &TypeRegistry::default()).unwrap(),
        b"\\x"
    );
}

#[test]
fn bytea_hex_malformed() {
    for text in [
        b"\\xa".as_slice(),
        b"\\xabc",
        b"\\xzz",
        b"\\x0g",
        b"\\xg0",
        b"\\x 0",
        b"\\x0x",
        b"\\x\\x",
        b"\\X00",
        b"\\x00\\x00",
        b"\\x\xff\xff",
    ] {
        Vec::<u8>::from_text(oid::BYTEA, text, &TypeRegistry::default()).unwrap_err();
        <&[u8]>::from_text(oid::BYTEA, text, &TypeRegistry::default()).unwrap_err();
    }
}

#[test]
fn bytea_binary() {
    let original: Vec<u8> = (0..=u8::MAX).collect();
    assert_eq!(
        Vec::<u8>::from_binary(oid::BYTEA, &original, &TypeRegistry::default()).unwrap(),
        original
    );
    assert_eq!(
        <&[u8]>::from_binary(oid::BYTEA, &original, &TypeRegistry::default()).unwrap(),
        original
    );
    assert_eq!(
        Vec::<u8>::from_binary(oid::BYTEA, b"\\x41", &TypeRegistry::default()).unwrap(),
        b"\\x41"
    );
    assert_eq!(
        <&[u8]>::from_binary(oid::BYTEA, b"", &TypeRegistry::default()).unwrap(),
        b""
    );
}

#[test]
fn bytea_decode_wrong_oid() {
    for oid in [oid::TEXT, oid::VARCHAR, oid::INT4, oid::UUID, 0] {
        Vec::<u8>::from_text(oid, b"\\x00", &TypeRegistry::default()).unwrap_err();
        Vec::<u8>::from_binary(oid, b"\0", &TypeRegistry::default()).unwrap_err();
        <&[u8]>::from_text(oid, b"abc", &TypeRegistry::default()).unwrap_err();
        <&[u8]>::from_binary(oid, b"\0", &TypeRegistry::default()).unwrap_err();
    }
}

#[test]
fn bytea_null() {
    assert!(matches!(
        Vec::<u8>::from_null(oid::BYTEA).unwrap_err(),
        ValueDecodeError {
            oid: oid::BYTEA,
            reason: ConversionReason::UnexpectedNull,
            ..
        }
    ));
    assert!(matches!(
        <&[u8]>::from_null(oid::BYTEA).unwrap_err(),
        ValueDecodeError {
            oid: oid::BYTEA,
            reason: ConversionReason::UnexpectedNull,
            ..
        }
    ));
    assert_eq!(Option::<Vec<u8>>::from_null(oid::BYTEA).unwrap(), None);
    assert_eq!(
        Option::<&[u8]>::from_binary(oid::BYTEA, b"", &TypeRegistry::default()).unwrap(),
        Some(b"".as_slice())
    );
}

#[test]
fn bytea_encode() {
    let mut buf = b"xy".to_vec();
    [0x00_u8, 0xff, b'\\']
        .as_slice()
        .encode(oid::BYTEA, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [b'x', b'y', 0, 0, 0, 3, 0x00, 0xff, b'\\']);

    let mut owned = b"xy".to_vec();
    vec![0x00_u8, 0xff, b'\\']
        .encode(oid::BYTEA, &mut owned, &TypeRegistry::default())
        .unwrap();
    assert_eq!(owned, buf);

    buf.clear();
    Vec::<u8>::new()
        .encode(oid::BYTEA, &mut buf, &TypeRegistry::default())
        .unwrap();
    None::<Vec<u8>>
        .encode(oid::BYTEA, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
    assert_eq!(
        <&[u8]>::from_binary(oid::BYTEA, &buf[4..4], &TypeRegistry::default()).unwrap(),
        b""
    );
}

#[test]
fn bytea_encode_wrong_oid() {
    for target_oid in [oid::TEXT, oid::VARCHAR, oid::INT4, oid::UUID, 0] {
        let mut buf = b"xy".to_vec();
        b"abc"
            .as_slice()
            .encode(target_oid, &mut buf, &TypeRegistry::default())
            .unwrap_err();
        b"abc"
            .to_vec()
            .encode(target_oid, &mut buf, &TypeRegistry::default())
            .unwrap_err();
        assert_eq!(buf, b"xy");
    }
}

#[test]
fn bytea_natural_oid() {
    assert_eq!(
        <[u8]>::natural_oid(&TypeRegistry::default()),
        Some(oid::BYTEA)
    );
    assert_eq!(
        Vec::<u8>::natural_oid(&TypeRegistry::default()),
        Some(oid::BYTEA)
    );
    assert_eq!(
        <Option<&[u8]>>::natural_oid(&TypeRegistry::default()),
        Some(oid::BYTEA)
    );
}
