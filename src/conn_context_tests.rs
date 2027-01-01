use super::*;
use crate::error::Error;
use crate::protocol::types::{Oid, oid};
use crate::type_registry::CatalogRow;

fn server_params_with_version(server_version: Option<&str>) -> ReportedParameters {
    ReportedParameters {
        server_version: server_version.map(String::from),
        ..ReportedParameters::default()
    }
}

fn context_with_version(server_version: Option<&str>) -> ConnContext {
    ConnContext::new(
        Arc::clone(&EMPTY_TYPE_REGISTRY),
        server_params_with_version(server_version),
    )
}

fn mood_registry() -> TypeRegistry {
    TypeRegistry::from_catalog(vec![CatalogRow {
        oid: Oid::new(20085),
        schema: "public".into(),
        name: "mood".into(),
        typtype: i32::from(b'e'),
        typcategory: i32::from(b'E'),
        typdelim: i32::from(b','),
        typelem: Oid::new(0),
        typbasetype: Oid::new(0),
        range_subtype: None,
        range_of_multirange: None,
        typsend_is_textsend: false,
        attribute_names: None,
        attribute_type_oids: None,
    }])
    .unwrap()
}

#[test]
fn server_major_version_from_server_version() {
    let cases = [
        ("15.4", Some(15)),
        ("16.0", Some(16)),
        ("18.1", Some(18)),
        ("9.6.24", Some(9)),
        ("19devel", Some(19)),
        ("17beta1", Some(17)),
        ("16rc1", Some(16)),
        ("15.6 (Debian 15.6-1.pgdg120+2)", Some(15)),
        ("16.2 (Ubuntu 16.2-1.pgdg22.04+1)", Some(16)),
        ("15", Some(15)),
        ("015.1", Some(15)),
        ("", None),
        ("devel", None),
        (" 15.4", None),
        ("+15", None),
        ("-15", None),
        (".15", None),
        ("v15.4", None),
        ("\u{663}15", None),
        ("\u{ff11}5", None),
        ("99999999999.0", None),
    ];
    for (server_version, expected) in cases {
        assert_eq!(
            context_with_version(Some(server_version)).server_major_version(),
            expected,
            "{server_version:?}"
        );
    }
    assert_eq!(context_with_version(None).server_major_version(), None);
}

#[test]
fn server_major_version_keeps_server_params() {
    let context = context_with_version(Some("15.4"));
    assert_eq!(
        context.server_params(),
        &server_params_with_version(Some("15.4"))
    );
}

#[test]
fn set_server_param_updates_server_major_version() {
    let mut context = context_with_version(Some("15.4"));
    context.set_server_param("server_version", "16.2").unwrap();
    assert_eq!(context.server_major_version(), Some(16));
    assert_eq!(
        context.server_params().server_version.as_deref(),
        Some("16.2")
    );

    context
        .set_server_param(String::from("server_version"), String::from("19devel"))
        .unwrap();
    assert_eq!(context.server_major_version(), Some(19));

    context.set_server_param("server_version", "devel").unwrap();
    assert_eq!(context.server_major_version(), None);

    context.set_server_param("server_version", "").unwrap();
    assert_eq!(context.server_major_version(), None);

    context.set_server_param("server_version", "14.11").unwrap();
    assert_eq!(context.server_major_version(), Some(14));

    let mut default_context = ConnContext::default();
    default_context
        .set_server_param("server_version", "17beta1")
        .unwrap();
    assert_eq!(default_context.server_major_version(), Some(17));
}

#[test]
fn set_server_param_unrelated_keeps_server_major_version() {
    let mut context = context_with_version(Some("15.4"));
    for (name, value) in [
        ("application_name", "16"),
        ("TimeZone", "UTC"),
        ("integer_datetimes", "on"),
        ("Server_Version", "16.0"),
        ("server_version_num", "160000"),
        ("custom_param", "16.0"),
    ] {
        context.set_server_param(name, value).unwrap();
        assert_eq!(context.server_major_version(), Some(15), "{name}");
    }
    assert_eq!(
        context.server_params().server_version.as_deref(),
        Some("15.4")
    );
    assert_eq!(
        context.server_params().unknowns,
        [
            ("Server_Version".to_owned(), "16.0".to_owned()),
            ("server_version_num".to_owned(), "160000".to_owned()),
            ("custom_param".to_owned(), "16.0".to_owned()),
        ]
    );

    let mut default_context = ConnContext::default();
    default_context
        .set_server_param("application_name", "15.4")
        .unwrap();
    assert_eq!(default_context.server_major_version(), None);
}

#[test]
fn default_has_no_server_major_version_and_empty_registry() {
    let context = ConnContext::default();
    assert_eq!(context.server_major_version(), None);
    assert_eq!(context.server_params(), &ReportedParameters::default());
    assert!(context.registry().get(oid::TEXT).is_none());
    assert_eq!(context.registry().oid_by_name("mood"), None);
    assert!(std::ptr::eq(context.registry(), &**EMPTY_TYPE_REGISTRY));
}

#[test]
fn set_registry_replaces_registry() {
    let mut context = context_with_version(Some("16.0"));
    context.set_registry(Arc::new(mood_registry()));
    assert_eq!(
        context.registry().oid_by_name("mood"),
        Some(Oid::new(20085))
    );
    assert_eq!(
        context.registry().get(Oid::new(20085)).unwrap().name,
        "mood"
    );
    assert_eq!(context.server_major_version(), Some(16));

    let registry = Arc::new(TypeRegistry::default());
    context.set_registry(Arc::clone(&registry));
    assert_eq!(context.registry().oid_by_name("mood"), None);
    assert!(std::ptr::eq(context.registry(), &*registry));
    assert_eq!(context.server_major_version(), Some(16));
}

#[test]
fn clone_keeps_server_major_version_and_registry() {
    let mut context = context_with_version(Some("15.4"));
    context.set_registry(Arc::new(mood_registry()));
    let mut cloned = context.clone();
    assert_eq!(cloned.server_major_version(), Some(15));
    assert_eq!(cloned.registry().oid_by_name("mood"), Some(Oid::new(20085)));

    cloned.set_server_param("server_version", "16.0").unwrap();
    assert_eq!(cloned.server_major_version(), Some(16));
    assert_eq!(context.server_major_version(), Some(15));
}

#[test]
fn set_server_param_rejection_keeps_server_major_version() {
    let mut context = context_with_version(Some("15.4"));
    context.set_server_param("DateStyle", "ISO, MDY").unwrap();
    context.set_server_param("client_encoding", "UTF8").unwrap();
    for (name, value) in [
        ("DateStyle", "German, DMY"),
        ("DateStyle", "SQL, MDY"),
        ("client_encoding", "LATIN1"),
        ("client_encoding", "SQL_ASCII"),
    ] {
        let result = context.set_server_param(name, value);
        let expected = format!("{name} {value}");
        assert!(
            matches!(&result, Err(Error::Unsupported(message)) if *message == expected),
            "{result:?}"
        );
        assert_eq!(context.server_major_version(), Some(15), "{name}");
        assert_eq!(
            context.server_params(),
            &ReportedParameters {
                client_encoding: Some("UTF8".to_owned()),
                date_style: Some("ISO, MDY".to_owned()),
                server_version: Some("15.4".to_owned()),
                ..ReportedParameters::default()
            },
            "{name}"
        );
    }

    context.set_server_param("server_version", "16.2").unwrap();
    assert_eq!(context.server_major_version(), Some(16));
}
