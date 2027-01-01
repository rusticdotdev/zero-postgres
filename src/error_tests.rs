use super::*;

const KOREAN_ERROR: &str = "\u{c624}\u{b958}";
const UKRAINIAN_ERROR: &str = "\u{41f}\u{41e}\u{41c}\u{418}\u{41b}\u{41a}\u{410}";
const KOREAN_MESSAGE: &str = "\u{c911}\u{bcf5}\u{b41c} \u{d0a4} \u{1f6ab}";
const KOREAN_DETAIL: &str = "\u{c0c1}\u{c138} \u{2713}";
const KOREAN_HINT: &str = "\u{d78c}\u{d2b8}";

const ALL_SEVERITIES: [(&str, Severity); 8] = [
    ("ERROR", Severity::Error),
    ("FATAL", Severity::Fatal),
    ("PANIC", Severity::Panic),
    ("WARNING", Severity::Warning),
    ("NOTICE", Severity::Notice),
    ("DEBUG", Severity::Debug),
    ("INFO", Severity::Info),
    ("LOG", Severity::Log),
];

fn payload(fields: &[(u8, &str)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (code, value) in fields {
        bytes.push(*code);
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
    }
    bytes.push(0);
    bytes
}

fn parse(fields: &[(u8, &str)]) -> ServerError {
    ServerError::parse(&payload(fields)).unwrap()
}

fn assert_protocol_bug(bytes: &[u8]) {
    let result = ServerError::parse(bytes);
    assert!(
        matches!(result, Err(Error::ProtocolBug(_))),
        "{bytes:?} -> {result:?}"
    );
}

fn full_payload_error() -> ServerError {
    parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "23505"),
        (b'M', "duplicate key value violates unique constraint"),
        (b'D', "Key (id)=(1) already exists."),
        (b'H', "Use another id."),
        (b'P', "15"),
        (b'p', "7"),
        (b'q', "SELECT 1"),
        (b'W', "PL/pgSQL function f() line 3"),
        (b's', "public"),
        (b't', "users"),
        (b'c', "id"),
        (b'd', "int4"),
        (b'n', "users_pkey"),
        (b'F', "nbtinsert.c"),
        (b'L', "664"),
        (b'R', "_bt_check_unique"),
    ])
}

#[test]
fn parse_example_payload() {
    let error = ServerError::parse(
        b"SERROR\0VERROR\0C23505\0Mduplicate key\0DKey (id)=(1) already exists.\0\0",
    )
    .unwrap();
    assert_eq!(error.severity(), Severity::Error);
    assert_eq!(error.severity_localized(), "ERROR");
    assert_eq!(error.sqlstate_code(), "23505");
    assert_eq!(error.message(), "duplicate key");
    assert_eq!(error.detail(), Some("Key (id)=(1) already exists."));
    assert_eq!(error.hint(), None);
}

#[test]
fn full_payload_accessors() {
    let error = full_payload_error();
    assert_eq!(error.severity(), Severity::Error);
    assert_eq!(error.severity_localized(), "ERROR");
    assert_eq!(error.sqlstate_code(), "23505");
    assert_eq!(
        error.message(),
        "duplicate key value violates unique constraint"
    );
    assert_eq!(error.detail(), Some("Key (id)=(1) already exists."));
    assert_eq!(error.hint(), Some("Use another id."));
    assert_eq!(error.position(), Some(15));
    assert_eq!(error.internal_position(), Some(7));
    assert_eq!(error.internal_query(), Some("SELECT 1"));
    assert_eq!(error.where_(), Some("PL/pgSQL function f() line 3"));
    assert_eq!(error.schema(), Some("public"));
    assert_eq!(error.table(), Some("users"));
    assert_eq!(error.column(), Some("id"));
    assert_eq!(error.data_type(), Some("int4"));
    assert_eq!(error.constraint(), Some("users_pkey"));
    assert_eq!(error.file(), Some("nbtinsert.c"));
    assert_eq!(error.line(), Some(664));
    assert_eq!(error.routine(), Some("_bt_check_unique"));
}

#[test]
fn debug_shows_field_values() {
    let error = parse(&[
        (b'S', KOREAN_ERROR),
        (b'V', "ERROR"),
        (b'C', "42P01"),
        (b'M', "relation \"t\"\ndoes not exist"),
    ]);
    assert_eq!(
        format!("{error:?}"),
        format!(
            r#"ServerError {{ severity: Error, sqlstate_code: "42P01", severity_localized: "{KOREAN_ERROR}", message: "relation \"t\"\ndoes not exist", payload: "S{KOREAN_ERROR}\0VERROR\0C42P01\0Mrelation \"t\"\ndoes not exist\0\0" }}"#
        )
    );
}

#[test]
fn full_payload_get() {
    let error = full_payload_error();
    assert_eq!(error.get(field_code::SEVERITY), Some("ERROR"));
    assert_eq!(error.get(field_code::SEVERITY_V), Some("ERROR"));
    assert_eq!(error.get(field_code::SQLSTATE_CODE), Some("23505"));
    assert_eq!(
        error.get(field_code::MESSAGE),
        Some("duplicate key value violates unique constraint")
    );
    assert_eq!(error.get(field_code::POSITION), Some("15"));
    assert_eq!(error.get(field_code::INTERNAL_POSITION), Some("7"));
    assert_eq!(error.get(field_code::LINE), Some("664"));
    assert_eq!(error.get(field_code::ROUTINE), Some("_bt_check_unique"));
    assert_eq!(error.get(b'X'), None);
    assert_eq!(error.get(0), None);
}

#[test]
fn optional_accessors_absent() {
    let error = parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "42000"),
        (b'M', "m"),
    ]);
    assert_eq!(error.detail(), None);
    assert_eq!(error.hint(), None);
    assert_eq!(error.position(), None);
    assert_eq!(error.internal_position(), None);
    assert_eq!(error.internal_query(), None);
    assert_eq!(error.where_(), None);
    assert_eq!(error.schema(), None);
    assert_eq!(error.table(), None);
    assert_eq!(error.column(), None);
    assert_eq!(error.data_type(), None);
    assert_eq!(error.constraint(), None);
    assert_eq!(error.file(), None);
    assert_eq!(error.line(), None);
    assert_eq!(error.routine(), None);
    assert_eq!(error.get(field_code::DETAIL), None);
}

#[test]
fn numeric_accessors_non_numeric() {
    let error = parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "42000"),
        (b'M', "m"),
        (b'P', "abc"),
        (b'p', "-1"),
        (b'L', "4294967296"),
    ]);
    assert_eq!(error.position(), None);
    assert_eq!(error.internal_position(), None);
    assert_eq!(error.line(), None);
    assert_eq!(error.get(field_code::POSITION), Some("abc"));
    assert_eq!(error.get(field_code::LINE), Some("4294967296"));
}

#[test]
fn parse_fields_out_of_order() {
    let message_first = parse(&[
        (b'M', "message first"),
        (b'D', "detail"),
        (b'C', "22012"),
        (b'H', "hint"),
        (b'S', "ERROR"),
        (b'W', "where"),
        (b'V', "ERROR"),
    ]);
    assert_eq!(message_first.message(), "message first");
    assert_eq!(message_first.severity_localized(), "ERROR");
    assert_eq!(message_first.severity(), Severity::Error);
    assert_eq!(message_first.sqlstate_code(), "22012");
    assert_eq!(message_first.detail(), Some("detail"));
    assert_eq!(message_first.hint(), Some("hint"));
    assert_eq!(message_first.where_(), Some("where"));

    let severity_last = parse(&[
        (b'R', "routine"),
        (b'V', "NOTICE"),
        (b'M', "second"),
        (b'C', "00000"),
        (b'S', "NOTICE"),
    ]);
    assert_eq!(severity_last.message(), "second");
    assert_eq!(severity_last.severity_localized(), "NOTICE");
    assert_eq!(severity_last.severity(), Severity::Notice);
    assert_eq!(severity_last.routine(), Some("routine"));
}

#[test]
fn parse_multibyte_utf8() {
    let korean = parse(&[
        (b'D', KOREAN_DETAIL),
        (b'S', KOREAN_ERROR),
        (b'V', "ERROR"),
        (b'C', "23505"),
        (b'M', KOREAN_MESSAGE),
        (b'H', KOREAN_HINT),
    ]);
    assert_eq!(korean.severity_localized(), KOREAN_ERROR);
    assert_eq!(korean.message(), KOREAN_MESSAGE);
    assert_eq!(korean.detail(), Some(KOREAN_DETAIL));
    assert_eq!(korean.hint(), Some(KOREAN_HINT));
    assert_eq!(korean.get(field_code::SEVERITY), Some(KOREAN_ERROR));
    assert_eq!(korean.get(field_code::MESSAGE), Some(KOREAN_MESSAGE));

    let ukrainian = parse(&[
        (b'M', "\u{e9}"),
        (b'W', "\u{fc}\u{2192}\u{e4}"),
        (b'S', UKRAINIAN_ERROR),
        (b'V', "ERROR"),
        (b'C', "XX000"),
        (b't', "\u{8868}"),
    ]);
    assert_eq!(ukrainian.message(), "\u{e9}");
    assert_eq!(ukrainian.severity_localized(), UKRAINIAN_ERROR);
    assert_eq!(ukrainian.where_(), Some("\u{fc}\u{2192}\u{e4}"));
    assert_eq!(ukrainian.table(), Some("\u{8868}"));
}

#[test]
fn parse_without_v_is_protocol_bug() {
    assert_protocol_bug(&payload(&[
        (b'S', "FATAL"),
        (b'C', "08P01"),
        (b'M', "no more connections"),
    ]));
    for (text, _severity) in ALL_SEVERITIES {
        assert_protocol_bug(&payload(&[(b'S', text), (b'C', "00000"), (b'M', "m")]));
    }
}

#[test]
fn parse_v_wins_over_localized_s() {
    let localized = parse(&[
        (b'S', KOREAN_ERROR),
        (b'V', "ERROR"),
        (b'C', "42601"),
        (b'M', "m"),
    ]);
    assert_eq!(localized.severity(), Severity::Error);
    assert_eq!(localized.severity_localized(), KOREAN_ERROR);

    let disagreeing = parse(&[
        (b'S', "ERROR"),
        (b'V', "FATAL"),
        (b'C', "42601"),
        (b'M', "m"),
    ]);
    assert_eq!(disagreeing.severity(), Severity::Fatal);
    assert_eq!(disagreeing.severity_localized(), "ERROR");
}

#[test]
fn parse_all_severities_from_v() {
    for (text, severity) in ALL_SEVERITIES {
        let error = parse(&[(b'S', "x"), (b'V', text), (b'C', "00000"), (b'M', "m")]);
        assert_eq!(error.severity(), severity, "{text}");
        assert_eq!(error.severity_localized(), "x");
    }
}

#[test]
fn parse_missing_required_field() {
    assert_protocol_bug(&payload(&[(b'V', "ERROR"), (b'C', "42000"), (b'M', "m")]));
    assert_protocol_bug(&payload(&[(b'S', "ERROR"), (b'V', "ERROR"), (b'M', "m")]));
    assert_protocol_bug(&payload(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "42000"),
    ]));
    assert_protocol_bug(b"");
    assert_protocol_bug(b"\0");
    assert_protocol_bug(b"\0SERROR\0VERROR\0C42000\0Mm\0\0");
}

#[test]
fn parse_unknown_severity() {
    for unknown in ["SEVERE", "error", "", "ERROR ", KOREAN_ERROR] {
        assert_protocol_bug(&payload(&[
            (b'S', "ERROR"),
            (b'V', unknown),
            (b'C', "42000"),
            (b'M', "m"),
        ]));
    }
}

#[test]
fn parse_invalid_sqlstate_code_length() {
    for code in ["", "4200", "420000", KOREAN_ERROR, "4200\u{e9}"] {
        assert_protocol_bug(&payload(&[
            (b'S', "ERROR"),
            (b'V', "ERROR"),
            (b'C', code),
            (b'M', "m"),
        ]));
    }
}

#[test]
fn parse_replaces_invalid_utf8() {
    for (bytes, message, detail) in [
        (
            &b"SERROR\0VERROR\0C42000\0M\xff\xfe\0\0"[..],
            "\u{fffd}\u{fffd}",
            None,
        ),
        (b"SERROR\0VERROR\0C42000\0M\xc3\0\0", "\u{fffd}", None),
        (
            b"SERROR\0VERROR\0C42000\0Mm\0D\xed\xa0\x80\0\0",
            "m",
            Some("\u{fffd}\u{fffd}\u{fffd}"),
        ),
    ] {
        let error = ServerError::parse(bytes).unwrap();
        assert_eq!(error.severity(), Severity::Error, "{bytes:?}");
        assert_eq!(error.sqlstate_code(), "42000", "{bytes:?}");
        assert_eq!(error.message(), message, "{bytes:?}");
        assert_eq!(error.detail(), detail, "{bytes:?}");
    }
}

#[test]
fn parse_euc_kr_keeps_ascii_fields() {
    let error = ServerError::parse(
        b"S\xc4\xa1\xb8\xed\xc0\xfb\xbf\xc0\xb7\xf9\0VFATAL\0C28P01\0M\xbb\xe7\xbf\xeb\xc0\xda \"app\"\0H\xc8\0Fauth.c\0L329\0Rauth_failed\0\0",
    )
    .unwrap();
    assert_eq!(error.severity(), Severity::Fatal);
    assert_eq!(error.sqlstate_code(), "28P01");
    assert!(error.severity_localized().contains('\u{fffd}'));
    assert_eq!(
        error.message(),
        "\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd} \"app\""
    );
    assert_eq!(error.hint(), Some("\u{fffd}"));
    assert_eq!(error.file(), Some("auth.c"));
    assert_eq!(error.line(), Some(329));
    assert_eq!(error.routine(), Some("auth_failed"));
    assert!(Error::Server(error).is_connection_broken());
}

#[test]
fn parse_invalid_utf8_field_code_is_not_severity() {
    assert_protocol_bug(b"\xe9SERROR\0VERROR\0C42000\0Mm\0\0");
}

#[test]
fn parse_ignores_unknown_field_code() {
    let error = parse(&[
        (b'S', "ERROR"),
        (b'Z', "unknown"),
        (b'V', "ERROR"),
        (b'C', "42000"),
        (b'!', "bang"),
        (b'M', "m"),
        (0x7f, "del"),
    ]);
    assert_eq!(error.severity(), Severity::Error);
    assert_eq!(error.severity_localized(), "ERROR");
    assert_eq!(error.sqlstate_code(), "42000");
    assert_eq!(error.message(), "m");
    assert_eq!(error.get(b'Z'), Some("unknown"));
    assert_eq!(error.get(b'!'), Some("bang"));
    assert_eq!(error.get(0x7f), Some("del"));
    assert_eq!(error.detail(), None);
}

#[test]
fn parse_repeated_field_first_wins() {
    let repeated = parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "23505"),
        (b'M', "first"),
        (b'S', "FATAL"),
        (b'V', "FATAL"),
        (b'C', "08P01"),
        (b'M', "second"),
        (b'D', "detail first"),
        (b'D', "detail second"),
    ]);
    assert_eq!(repeated.severity(), Severity::Error);
    assert_eq!(repeated.severity_localized(), "ERROR");
    assert_eq!(repeated.sqlstate_code(), "23505");
    assert_eq!(repeated.message(), "first");
    assert_eq!(repeated.detail(), Some("detail first"));
    assert_eq!(repeated.get(field_code::SEVERITY), Some("ERROR"));
    assert_eq!(repeated.get(field_code::SEVERITY_V), Some("ERROR"));
    assert_eq!(repeated.get(field_code::SQLSTATE_CODE), Some("23505"));
    assert_eq!(repeated.get(field_code::MESSAGE), Some("first"));

    let invalid_repeat = parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "23505"),
        (b'M', "m"),
        (b'V', "UNKNOWN"),
        (b'C', "bad"),
    ]);
    assert_eq!(invalid_repeat.severity(), Severity::Error);
    assert_eq!(invalid_repeat.sqlstate_code(), "23505");
}

#[test]
fn parse_empty_values() {
    let empty_message = parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "42000"),
        (b'M', ""),
    ]);
    assert_eq!(empty_message.message(), "");
    assert_eq!(empty_message.get(field_code::MESSAGE), Some(""));

    let empty_first = parse(&[
        (b'M', ""),
        (b'S', ""),
        (b'D', ""),
        (b'V', "ERROR"),
        (b'C', "42000"),
        (b'H', ""),
    ]);
    assert_eq!(empty_first.message(), "");
    assert_eq!(empty_first.severity_localized(), "");
    assert_eq!(empty_first.severity(), Severity::Error);
    assert_eq!(empty_first.detail(), Some(""));
    assert_eq!(empty_first.hint(), Some(""));
    assert_eq!(empty_first.get(field_code::MESSAGE), Some(""));
    assert_eq!(empty_first.get(field_code::SEVERITY), Some(""));
    assert_eq!(empty_first.get(field_code::WHERE), None);
    assert_eq!(
        empty_first.to_string(),
        ":  (SQLSTATE 42000)\nDETAIL: \nHINT: "
    );
}

#[test]
fn parse_stops_at_terminator() {
    let error = ServerError::parse(b"SERROR\0VERROR\0C42000\0Mm\0\0Dafter\0\0").unwrap();
    assert_eq!(error.message(), "m");
    assert_eq!(error.detail(), None);
    assert_eq!(error.get(field_code::DETAIL), None);

    assert_protocol_bug(b"SERROR\0VERROR\0C42000\0\0Mm\0\0");
}

#[test]
fn display_format() {
    let plain = parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "42P01"),
        (b'M', "relation \"t\" does not exist"),
    ]);
    assert_eq!(
        plain.to_string(),
        "ERROR: relation \"t\" does not exist (SQLSTATE 42P01)"
    );

    let with_detail = parse(&[
        (b'S', KOREAN_ERROR),
        (b'V', "ERROR"),
        (b'C', "23505"),
        (b'M', "duplicate key"),
        (b'D', "Key (id)=(1) already exists."),
    ]);
    assert_eq!(
        with_detail.to_string(),
        format!(
            "{KOREAN_ERROR}: duplicate key (SQLSTATE 23505)\nDETAIL: Key (id)=(1) already exists."
        )
    );

    let with_hint = parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "42883"),
        (b'M', "function f() does not exist"),
        (b'H', "Add explicit casts."),
    ]);
    assert_eq!(
        with_hint.to_string(),
        "ERROR: function f() does not exist (SQLSTATE 42883)\nHINT: Add explicit casts."
    );

    let with_both = parse(&[
        (b'H', "hint"),
        (b'S', "FATAL"),
        (b'V', "FATAL"),
        (b'D', "detail"),
        (b'C', "08P01"),
        (b'M', "message"),
    ]);
    assert_eq!(
        with_both.to_string(),
        "FATAL: message (SQLSTATE 08P01)\nDETAIL: detail\nHINT: hint"
    );
    assert_eq!(
        Error::Server(with_both).to_string(),
        "PostgreSQL error: FATAL: message (SQLSTATE 08P01)\nDETAIL: detail\nHINT: hint"
    );
}

#[test]
fn error_is_connection_broken_by_severity() {
    for (text, severity) in ALL_SEVERITIES {
        let broken = matches!(severity, Severity::Fatal | Severity::Panic);
        let with_v = Error::Server(parse(&[
            (b'S', "x"),
            (b'V', text),
            (b'C', "00000"),
            (b'M', "m"),
        ]));
        assert_eq!(with_v.is_connection_broken(), broken, "{text}");
    }
}

#[test]
fn error_sqlstate_code() {
    let with_v = Error::Server(parse(&[
        (b'S', "ERROR"),
        (b'V', "ERROR"),
        (b'C', "40001"),
        (b'M', "m"),
    ]));
    assert_eq!(with_v.sqlstate_code(), Some("40001"));

    assert_eq!(Error::ProtocolBug("x".to_string()).sqlstate_code(), None);
    assert_eq!(Error::PipelineAborted.sqlstate_code(), None);
    assert_eq!(Error::ConnectionBroken.sqlstate_code(), None);
    assert_eq!(Error::InvalidUsage("x".to_string()).sqlstate_code(), None);
}
