use super::*;
use crate::type_registry::PgTypeKind;

#[test]
fn string_text() {
    assert_eq!(
        String::from_text(oid::TEXT, b"hello", &TypeRegistry::default()).unwrap(),
        "hello"
    );
}

#[test]
fn type_mismatch() {
    // Trying to decode INT4 as String should fail
    String::from_binary(oid::INT4, &[0, 0, 0, 1], &TypeRegistry::default()).unwrap_err();
}

#[test]
fn encode_jsonb_prefixes_version() {
    let mut buf = Vec::new();
    "{}".encode(oid::JSONB, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 3, 1, b'{', b'}']);
}

#[test]
fn encode_json_has_no_version() {
    let mut buf = Vec::new();
    "{}".encode(oid::JSON, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 2, b'{', b'}']);
}

#[test]
fn json_decode() {
    let json = br#"{"a": [1, 2], "b": "\u00e9"}"#;
    assert_eq!(
        <&str>::from_text(oid::JSON, json, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        json
    );
    assert_eq!(
        <&str>::from_binary(oid::JSON, json, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        json
    );
    assert_eq!(
        String::from_text(oid::JSON, json, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        json
    );
    assert_eq!(
        String::from_binary(oid::JSON, json, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        json
    );
}

#[test]
fn json_decode_invalid_utf8() {
    <&str>::from_binary(oid::JSON, &[b'"', 0xff, b'"'], &TypeRegistry::default()).unwrap_err();
    String::from_text(oid::JSON, &[b'"', 0xff, b'"'], &TypeRegistry::default()).unwrap_err();
}

#[test]
fn jsonb_decode() {
    assert_eq!(
        <&str>::from_text(oid::JSONB, b"{}", &TypeRegistry::default()).unwrap(),
        "{}"
    );
    assert_eq!(
        String::from_text(oid::JSONB, b"{}", &TypeRegistry::default()).unwrap(),
        "{}"
    );
    assert_eq!(
        <&str>::from_binary(oid::JSONB, b"\x01{}", &TypeRegistry::default()).unwrap(),
        "{}"
    );
    assert_eq!(
        String::from_binary(oid::JSONB, b"\x01{}", &TypeRegistry::default()).unwrap(),
        "{}"
    );
    assert_eq!(
        <&str>::from_binary(oid::JSONB, b"\x01", &TypeRegistry::default()).unwrap(),
        ""
    );
}

#[test]
fn jsonb_decode_unsupported_version() {
    <&str>::from_binary(oid::JSONB, b"", &TypeRegistry::default()).unwrap_err();
    <&str>::from_binary(oid::JSONB, b"{}", &TypeRegistry::default()).unwrap_err();
    <&str>::from_binary(oid::JSONB, b"\x02{}", &TypeRegistry::default()).unwrap_err();
    String::from_binary(oid::JSONB, b"", &TypeRegistry::default()).unwrap_err();
    String::from_binary(oid::JSONB, b"\x00{}", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn jsonb_round_trip() {
    let mut buf = Vec::new();
    "{\"a\": 1}"
        .encode(oid::JSONB, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(
        <&str>::from_binary(oid::JSONB, &buf[4..], &TypeRegistry::default()).unwrap(),
        "{\"a\": 1}"
    );
}

#[test]
fn jsonpath_decode() {
    assert_eq!(
        <&str>::from_text(oid::JSONPATH, b"$.a[*]", &TypeRegistry::default()).unwrap(),
        "$.a[*]"
    );
    assert_eq!(
        String::from_text(oid::JSONPATH, b"$.a[*]", &TypeRegistry::default()).unwrap(),
        "$.a[*]"
    );
    assert_eq!(
        <&str>::from_binary(oid::JSONPATH, b"\x01$.a[*]", &TypeRegistry::default()).unwrap(),
        "$.a[*]"
    );
    assert_eq!(
        String::from_binary(oid::JSONPATH, b"\x01$.a[*]", &TypeRegistry::default()).unwrap(),
        "$.a[*]"
    );
}

#[test]
fn jsonpath_decode_unsupported_version() {
    <&str>::from_binary(oid::JSONPATH, b"", &TypeRegistry::default()).unwrap_err();
    <&str>::from_binary(oid::JSONPATH, b"$.a", &TypeRegistry::default()).unwrap_err();
    String::from_binary(oid::JSONPATH, b"\x02$.a", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn jsonpath_encode() {
    let mut buf = Vec::new();
    "$.a"
        .encode(oid::JSONPATH, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 4, 1, b'$', b'.', b'a']);

    let mut owned = Vec::new();
    String::from("$.a")
        .encode(oid::JSONPATH, &mut owned, &TypeRegistry::default())
        .unwrap();
    assert_eq!(owned, buf);
    assert_eq!(
        <&str>::from_binary(oid::JSONPATH, &buf[4..], &TypeRegistry::default()).unwrap(),
        "$.a"
    );
}

#[test]
fn numeric_encode() {
    let mut buf = Vec::new();
    "-12.50"
        .encode(oid::NUMERIC, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 6, b'-', b'1', b'2', b'.', b'5', b'0']);

    let mut owned = Vec::new();
    String::from("-12.50")
        .encode(oid::NUMERIC, &mut owned, &TypeRegistry::default())
        .unwrap();
    assert_eq!(owned, buf);
    assert_eq!(
        <&str>::from_text(oid::NUMERIC, &buf[4..], &TypeRegistry::default()).unwrap(),
        "-12.50"
    );
}

#[test]
fn xml_decode() {
    let xml = "<a>\u{e9}</a>".as_bytes();
    assert_eq!(
        <&str>::from_text(oid::XML, xml, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        xml
    );
    assert_eq!(
        <&str>::from_binary(oid::XML, xml, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        xml
    );
    assert_eq!(
        String::from_text(oid::XML, xml, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        xml
    );
    assert_eq!(
        String::from_binary(oid::XML, xml, &TypeRegistry::default())
            .unwrap()
            .as_bytes(),
        xml
    );
    <&str>::from_binary(oid::XML, &[b'<', 0xE9, b'>'], &TypeRegistry::default()).unwrap_err();
}

#[test]
fn xml_encode() {
    let mut buf = Vec::new();
    "<a/>"
        .encode(oid::XML, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 4, b'<', b'a', b'/', b'>']);

    let mut owned = Vec::new();
    String::from("<a/>")
        .encode(oid::XML, &mut owned, &TypeRegistry::default())
        .unwrap();
    assert_eq!(owned, buf);
}

#[test]
fn xml_parameter_uses_text_format() {
    use crate::protocol::types::{FormatCode, preferred_format};
    assert!(matches!(preferred_format(oid::XML), FormatCode::Text));
}

const MOOD: Oid = 20084;
const EMAIL: Oid = 20085;
const CITEXT: Oid = 20086;
const JSONB_DOMAIN: Oid = 20087;
const POSITIVE: Oid = 20088;
const UNREGISTERED: Oid = 29999;

fn custom_types() -> TypeRegistry {
    [
        (MOOD, "mood", PgTypeKind::Enum, None),
        (EMAIL, "email", PgTypeKind::Domain { base: CITEXT }, None),
        (CITEXT, "citext", PgTypeKind::Base, Some(oid::TEXT)),
        (
            JSONB_DOMAIN,
            "settings",
            PgTypeKind::Domain { base: oid::JSONB },
            None,
        ),
        (
            POSITIVE,
            "positive",
            PgTypeKind::Domain { base: oid::INT4 },
            None,
        ),
    ]
    .into_iter()
    .map(
        |(oid, name, kind, same_wire_format_as)| crate::type_registry::PgType {
            oid,
            schema: "public".into(),
            name: name.into(),
            kind,
            same_wire_format_as,
        },
    )
    .collect()
}

#[test]
fn registered_text_like_types_decode() {
    let types = custom_types();
    for oid in [MOOD, EMAIL, CITEXT] {
        assert_eq!(String::from_binary(oid, b"happy", &types).unwrap(), "happy");
        assert_eq!(<&str>::from_binary(oid, b"happy", &types).unwrap(), "happy");
        assert_eq!(String::from_text(oid, b"happy", &types).unwrap(), "happy");
    }
    assert_eq!(
        String::from_binary(JSONB_DOMAIN, b"\x01{}", &types).unwrap(),
        "{}"
    );
    assert_eq!(
        <&str>::from_binary(JSONB_DOMAIN, b"\x01{}", &types).unwrap(),
        "{}"
    );
}

#[test]
fn registered_text_like_types_encode() {
    let types = custom_types();
    for oid in [MOOD, EMAIL, CITEXT] {
        let mut buf = Vec::new();
        "ok".encode(oid, &mut buf, &types).unwrap();
        assert_eq!(buf, [0, 0, 0, 2, b'o', b'k']);

        buf.clear();
        String::from("ok").encode(oid, &mut buf, &types).unwrap();
        assert_eq!(buf, [0, 0, 0, 2, b'o', b'k']);
    }
    let mut buf = Vec::new();
    "{}".encode(JSONB_DOMAIN, &mut buf, &types).unwrap();
    assert_eq!(buf, [0, 0, 0, 3, 1, b'{', b'}']);
}

#[test]
fn other_dynamic_oids_are_rejected() {
    let types = custom_types();
    for (oid, registry) in [
        (UNREGISTERED, &types),
        (POSITIVE, &types),
        (MOOD, &TypeRegistry::default()),
    ] {
        String::from_binary(oid, b"happy", registry).unwrap_err();
        <&str>::from_binary(oid, b"happy", registry).unwrap_err();
        let mut buf = Vec::new();
        "happy".encode(oid, &mut buf, registry).unwrap_err();
        assert!(buf.is_empty());
    }
}
