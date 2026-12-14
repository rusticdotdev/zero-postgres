use super::*;

fn is_unsupported(result: &Result<()>, expected: &str) -> bool {
    matches!(result, Err(Error::Unsupported(message)) if message == expected)
}

#[test]
fn set_accepts_utf8_client_encoding() {
    let mut server_params = ReportedParameters::default();
    server_params.set("client_encoding", "UTF8").unwrap();
    assert_eq!(server_params.client_encoding.as_deref(), Some("UTF8"));

    server_params
        .set(String::from("client_encoding"), String::from("UNICODE"))
        .unwrap();
    assert_eq!(server_params.client_encoding.as_deref(), Some("UNICODE"));

    server_params.set("client_encoding", "UTF8").unwrap();
    assert_eq!(server_params.client_encoding.as_deref(), Some("UTF8"));
    assert_eq!(
        server_params,
        ReportedParameters {
            client_encoding: Some("UTF8".to_owned()),
            ..ReportedParameters::default()
        }
    );
}

#[test]
fn set_rejects_other_client_encodings() {
    for client_encoding in [
        "LATIN1",
        "SQL_ASCII",
        "EUC_KR",
        "WIN1252",
        "utf8",
        "utf-8",
        "UTF-8",
        "Unicode",
        "unicode",
        " UTF8",
        "UTF8 ",
        "UTF8\u{0}",
        "",
    ] {
        let mut server_params = ReportedParameters::default();
        server_params.set("application_name", "app").unwrap();
        server_params.set("client_encoding", "UTF8").unwrap();
        let result = server_params.set("client_encoding", client_encoding);
        assert!(
            is_unsupported(&result, &format!("client_encoding {client_encoding}")),
            "{client_encoding:?}: {result:?}"
        );
        assert!(
            result.as_ref().is_err_and(Error::is_connection_broken),
            "{client_encoding:?}"
        );
        assert_eq!(
            server_params,
            ReportedParameters {
                application_name: Some("app".to_owned()),
                client_encoding: Some("UTF8".to_owned()),
                ..ReportedParameters::default()
            },
            "{client_encoding:?}"
        );
    }
}

#[test]
fn set_rejected_client_encoding_on_default_stays_unset() {
    let mut server_params = ReportedParameters::default();
    let result = server_params.set(String::from("client_encoding"), String::from("LATIN1"));
    assert!(
        is_unsupported(&result, "client_encoding LATIN1"),
        "{result:?}"
    );
    assert_eq!(server_params, ReportedParameters::default());
}

#[test]
fn set_accepts_iso_date_style_with_any_order() {
    let mut server_params = ReportedParameters::default();
    for date_style in ["ISO, MDY", "ISO, DMY", "ISO, YMD", "ISO,MDY"] {
        server_params.set("DateStyle", date_style).unwrap();
        assert_eq!(server_params.date_style.as_deref(), Some(date_style));
    }
    assert_eq!(
        server_params,
        ReportedParameters {
            date_style: Some("ISO,MDY".to_owned()),
            ..ReportedParameters::default()
        }
    );
}

#[test]
fn set_rejects_other_date_styles() {
    for date_style in [
        "SQL, DMY",
        "SQL, MDY",
        "German, DMY",
        "Postgres, MDY",
        "Postgres, DMY",
        "ISO",
        "iso, MDY",
        " ISO, MDY",
        "ISO , MDY",
        "MDY, ISO",
        "",
        ",",
    ] {
        let mut server_params = ReportedParameters::default();
        server_params.set("DateStyle", "ISO, MDY").unwrap();
        server_params.set("TimeZone", "UTC").unwrap();
        let result = server_params.set("DateStyle", date_style);
        assert!(
            is_unsupported(&result, &format!("DateStyle {date_style}")),
            "{date_style:?}: {result:?}"
        );
        assert!(
            result.as_ref().is_err_and(Error::is_connection_broken),
            "{date_style:?}"
        );
        assert_eq!(
            server_params,
            ReportedParameters {
                date_style: Some("ISO, MDY".to_owned()),
                time_zone: Some("UTC".to_owned()),
                ..ReportedParameters::default()
            },
            "{date_style:?}"
        );
    }
}

#[test]
fn set_rejected_date_style_on_default_stays_unset() {
    let mut server_params = ReportedParameters::default();
    let result = server_params.set(String::from("DateStyle"), String::from("German, DMY"));
    assert!(
        is_unsupported(&result, "DateStyle German, DMY"),
        "{result:?}"
    );
    assert_eq!(server_params, ReportedParameters::default());
}

#[test]
fn set_rejection_keeps_later_parameters_settable() {
    let mut server_params = ReportedParameters::default();
    server_params.set("DateStyle", "SQL, DMY").unwrap_err();
    server_params.set("client_encoding", "LATIN1").unwrap_err();
    server_params.set("server_version", "16.2").unwrap();
    server_params.set("integer_datetimes", "on").unwrap();
    server_params.set("DateStyle", "ISO, DMY").unwrap();
    server_params.set("client_encoding", "UNICODE").unwrap();
    assert_eq!(
        server_params,
        ReportedParameters {
            client_encoding: Some("UNICODE".to_owned()),
            date_style: Some("ISO, DMY".to_owned()),
            integer_datetimes: Some(true),
            server_version: Some("16.2".to_owned()),
            ..ReportedParameters::default()
        }
    );
}

#[test]
fn set_matches_names_case_sensitively() {
    let mut server_params = ReportedParameters::default();
    server_params.set("datestyle", "German, DMY").unwrap();
    server_params.set("CLIENT_ENCODING", "LATIN1").unwrap();
    server_params.set("Client_Encoding", "SQL_ASCII").unwrap();
    assert_eq!(server_params.date_style, None);
    assert_eq!(server_params.client_encoding, None);
    assert_eq!(
        server_params.unknowns,
        [
            ("datestyle".to_owned(), "German, DMY".to_owned()),
            ("CLIENT_ENCODING".to_owned(), "LATIN1".to_owned()),
            ("Client_Encoding".to_owned(), "SQL_ASCII".to_owned()),
        ]
    );
}

#[test]
fn set_other_parameters_unaffected() {
    let mut server_params = ReportedParameters::default();
    for (name, value) in [
        ("application_name", "LATIN1"),
        ("server_encoding", "LATIN1"),
        ("IntervalStyle", "sql_standard"),
        ("TimeZone", "German, DMY"),
        ("search_path", "SQL, DMY"),
        ("standard_conforming_strings", "on"),
        ("custom_param", "LATIN1"),
    ] {
        server_params.set(name, value).unwrap();
    }
    assert_eq!(
        server_params,
        ReportedParameters {
            application_name: Some("LATIN1".to_owned()),
            interval_style: Some("sql_standard".to_owned()),
            search_path: Some("SQL, DMY".to_owned()),
            server_encoding: Some("LATIN1".to_owned()),
            standard_conforming_strings: Some(true),
            time_zone: Some("German, DMY".to_owned()),
            unknowns: vec![("custom_param".to_owned(), "LATIN1".to_owned())],
            ..ReportedParameters::default()
        }
    );
}
