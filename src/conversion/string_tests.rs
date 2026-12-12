use super::*;
use crate::conversion::numeric_util::numeric_to_string;
use crate::error::ConversionReason;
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
    assert_eq!(
        buf,
        [0, 0, 0, 12, 0, 2, 0, 0, 0x40, 0, 0, 2, 0, 12, 0x13, 0x88]
    );

    let mut owned = Vec::new();
    String::from("-12.50")
        .encode(oid::NUMERIC, &mut owned, &TypeRegistry::default())
        .unwrap();
    assert_eq!(owned, buf);
    assert_eq!(numeric_to_string(&buf[4..]).unwrap(), "-12.50");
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

#[test]
fn text_format_decodes_any_oid() {
    for registry in [&TypeRegistry::default(), &custom_types()] {
        for oid in [
            oid::INT4,
            oid::NUMERIC,
            oid::BYTEA,
            oid::BOOL,
            oid::TEXT_ARRAY,
            POSITIVE,
            MOOD,
            UNREGISTERED,
            0,
            Oid::MAX,
        ] {
            assert_eq!(String::from_text(oid, b"{1,2}", registry).unwrap(), "{1,2}");
            assert_eq!(<&str>::from_text(oid, b"{1,2}", registry).unwrap(), "{1,2}");
            assert_eq!(String::from_text(oid, b"", registry).unwrap(), "");
            <&str>::from_text(oid, &[b'a', 0xff], registry).unwrap_err();
            String::from_text(oid, &[0xc3], registry).unwrap_err();
        }
    }
}

#[test]
fn binary_decode_of_each_builtin_text_type() {
    let text = "abc\u{e9}  ".as_bytes();
    for oid in [oid::TEXT, oid::VARCHAR, oid::BPCHAR, oid::NAME] {
        assert_eq!(
            <&str>::from_binary(oid, text, &TypeRegistry::default())
                .unwrap()
                .as_bytes(),
            text
        );
        assert_eq!(
            String::from_binary(oid, text, &TypeRegistry::default())
                .unwrap()
                .as_bytes(),
            text
        );
        assert_eq!(
            <&str>::from_binary(oid, b"", &TypeRegistry::default()).unwrap(),
            ""
        );
        assert_eq!(
            String::from_binary(oid, b"\x01{}", &TypeRegistry::default()).unwrap(),
            "\u{1}{}"
        );
        <&str>::from_binary(oid, &[0xe9], &TypeRegistry::default()).unwrap_err();
        String::from_binary(oid, &[b'a', 0xc3], &TypeRegistry::default()).unwrap_err();
    }
}

#[test]
fn binary_decode_rejects_other_builtin_oids() {
    for registry in [&TypeRegistry::default(), &custom_types()] {
        for oid in [
            oid::NUMERIC,
            oid::BYTEA,
            oid::BOOL,
            oid::INT8,
            oid::UUID,
            oid::TEXT_ARRAY,
            oid::VOID,
            0,
            Oid::MAX,
        ] {
            String::from_binary(oid, b"text", registry).unwrap_err();
            <&str>::from_binary(oid, b"text", registry).unwrap_err();
            String::from_binary(oid, b"", registry).unwrap_err();
            <&str>::from_binary(oid, b"", registry).unwrap_err();
        }
    }
}

#[test]
fn encode_to_each_builtin_text_type() {
    let text = "abc\u{e9}  ";
    for target_oid in [
        oid::TEXT,
        oid::VARCHAR,
        oid::BPCHAR,
        oid::NAME,
        oid::JSON,
        oid::XML,
    ] {
        let mut buf = b"xy".to_vec();
        text.encode(target_oid, &mut buf, &TypeRegistry::default())
            .unwrap();
        assert_eq!(
            buf,
            [b"xy\x00\x00\x00\x07".as_slice(), text.as_bytes()].concat()
        );

        let mut owned = b"xy".to_vec();
        String::from(text)
            .encode(target_oid, &mut owned, &TypeRegistry::default())
            .unwrap();
        assert_eq!(owned, buf);

        let mut empty = Vec::new();
        "".encode(target_oid, &mut empty, &TypeRegistry::default())
            .unwrap();
        assert_eq!(empty, [0, 0, 0, 0]);
    }

    let mut buf = b"xy".to_vec();
    text.encode(oid::NUMERIC, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    String::from(text)
        .encode(oid::NUMERIC, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    "".encode(oid::NUMERIC, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert_eq!(buf, b"xy");
}

#[test]
fn encode_empty_with_version() {
    for target_oid in [oid::JSONB, oid::JSONPATH] {
        let mut buf = Vec::new();
        "".encode(target_oid, &mut buf, &TypeRegistry::default())
            .unwrap();
        assert_eq!(buf, [0, 0, 0, 1, 1]);
        assert_eq!(
            <&str>::from_binary(target_oid, &buf[4..], &TypeRegistry::default()).unwrap(),
            ""
        );

        buf.clear();
        "\u{e9}"
            .encode(target_oid, &mut buf, &TypeRegistry::default())
            .unwrap();
        assert_eq!(buf, [0, 0, 0, 3, 1, 0xc3, 0xa9]);
    }
}

#[test]
fn encode_rejects_other_builtin_oids() {
    for registry in [&TypeRegistry::default(), &custom_types()] {
        for target_oid in [
            oid::INT4,
            oid::BYTEA,
            oid::BOOL,
            oid::UUID,
            oid::TEXT_ARRAY,
            oid::VOID,
            0,
            Oid::MAX,
        ] {
            let mut buf = b"xy".to_vec();
            let error = "1".encode(target_oid, &mut buf, registry).unwrap_err();
            assert!(
                matches!(
                    error,
                    ValueEncodeError {
                        rust_type: "str",
                        reason: ConversionReason::TypeMismatch(_),
                        ..
                    }
                ),
                "{error:?}"
            );
            String::from("1")
                .encode(target_oid, &mut buf, registry)
                .unwrap_err();
            Some("1")
                .encode(target_oid, &mut buf, registry)
                .unwrap_err();
            assert_eq!(buf, b"xy");
        }
    }
}

#[test]
fn option_and_reference_encode() {
    let mut buf = Vec::new();
    None::<&str>
        .encode(oid::TEXT, &mut buf, &TypeRegistry::default())
        .unwrap();
    None::<String>
        .encode(oid::INT4, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0xff; 8]);

    buf.clear();
    Some("a")
        .encode(oid::JSONB, &mut buf, &TypeRegistry::default())
        .unwrap();
    (&&String::from("b"))
        .encode(oid::VARCHAR, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 2, 1, b'a', 0, 0, 0, 1, b'b']);
}

#[test]
fn natural_oid_is_text() {
    for registry in [&TypeRegistry::default(), &custom_types()] {
        assert_eq!(<str>::natural_oid(registry), Some(oid::TEXT));
        assert_eq!(<&str>::natural_oid(registry), Some(oid::TEXT));
        assert_eq!(String::natural_oid(registry), Some(oid::TEXT));
        assert_eq!(<Option<String>>::natural_oid(registry), Some(oid::TEXT));
        assert_eq!(<Option<&str>>::natural_oid(registry), Some(oid::TEXT));
    }
}

const SHORT_NAME: Oid = 20089;
const NICKNAME: Oid = 20090;
const PATH_DOMAIN: Oid = 20091;
const PRICE: Oid = 20092;
const OWN_BASE: Oid = 20093;
const MOODS: Oid = 20094;
const BEST_MOOD: Oid = 20095;
const HSTORE: Oid = 20096;
const TAGS: Oid = 20097;

fn nested_types() -> TypeRegistry {
    [
        (MOOD, "mood", PgTypeKind::Enum),
        (
            SHORT_NAME,
            "short_name",
            PgTypeKind::Domain { base: oid::VARCHAR },
        ),
        (
            NICKNAME,
            "nickname",
            PgTypeKind::Domain { base: SHORT_NAME },
        ),
        (
            PATH_DOMAIN,
            "path",
            PgTypeKind::Domain {
                base: oid::JSONPATH,
            },
        ),
        (PRICE, "price", PgTypeKind::Domain { base: oid::NUMERIC }),
        (OWN_BASE, "own_base", PgTypeKind::Domain { base: OWN_BASE }),
        (MOODS, "_mood", PgTypeKind::Array { element: MOOD }),
        (BEST_MOOD, "best_mood", PgTypeKind::Domain { base: MOOD }),
        (HSTORE, "hstore", PgTypeKind::Base),
        (TAGS, "tags", PgTypeKind::Domain { base: HSTORE }),
    ]
    .into_iter()
    .map(|(oid, name, kind)| crate::type_registry::PgType {
        oid,
        schema: "public".into(),
        name: name.into(),
        kind,
        same_wire_format_as: None,
    })
    .collect()
}

#[test]
fn registered_domain_chain_decodes_and_encodes() {
    let types = nested_types();
    for oid in [SHORT_NAME, NICKNAME, BEST_MOOD] {
        assert_eq!(String::from_binary(oid, b"", &types).unwrap(), "");
        assert_eq!(<&str>::from_binary(oid, b"bob ", &types).unwrap(), "bob ");
        <&str>::from_binary(oid, &[0xff], &types).unwrap_err();
        String::from_binary(oid, &[0xff], &types).unwrap_err();

        let mut buf = b"xy".to_vec();
        "bob".encode(oid, &mut buf, &types).unwrap();
        assert_eq!(buf, b"xy\x00\x00\x00\x03bob");
    }

    assert_eq!(
        String::from_binary(PATH_DOMAIN, b"\x01$.a", &types).unwrap(),
        "$.a"
    );
    let mut buf = Vec::new();
    "$.a".encode(PATH_DOMAIN, &mut buf, &types).unwrap();
    assert_eq!(buf, [0, 0, 0, 4, 1, b'$', b'.', b'a']);
}

#[test]
fn registered_domain_keeps_the_rules_of_its_base() {
    let types = custom_types();
    String::from_binary(JSONB_DOMAIN, b"", &types).unwrap_err();
    <&str>::from_binary(JSONB_DOMAIN, b"{}", &types).unwrap_err();
    String::from_binary(JSONB_DOMAIN, b"\x02{}", &types).unwrap_err();

    let nested = nested_types();
    <&str>::from_binary(PATH_DOMAIN, b"$.a", &nested).unwrap_err();
    String::from_binary(PRICE, b"12.50", &nested).unwrap_err();
    <&str>::from_binary(PRICE, &[0, 1, 0, 0, 0, 0, 0, 0, 0, 12], &nested).unwrap_err();
}

#[test]
fn registered_types_without_a_text_wire_format_are_rejected() {
    let types = nested_types();
    for oid in [OWN_BASE, MOODS, HSTORE, TAGS] {
        String::from_binary(oid, b"happy", &types).unwrap_err();
        <&str>::from_binary(oid, b"happy", &types).unwrap_err();
        let mut buf = b"xy".to_vec();
        let error = "happy".encode(oid, &mut buf, &types).unwrap_err();
        assert!(
            matches!(
                error,
                ValueEncodeError {
                    rust_type: "str",
                    reason: ConversionReason::TypeMismatch(_),
                    ..
                }
            ),
            "{error:?}"
        );
        assert_eq!(buf, b"xy");
    }
}
