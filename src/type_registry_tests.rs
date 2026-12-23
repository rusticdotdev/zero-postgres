use super::*;

fn pg_type(oid: Oid, name: &str, kind: PgTypeKind, same_wire_format_as: Option<Oid>) -> PgType {
    PgType {
        oid,
        schema: "public".into(),
        name: name.into(),
        kind,
        same_wire_format_as,
    }
}

fn catalog_row(oid: Oid, name: &str, typtype: u8, typcategory: u8) -> CatalogRow {
    CatalogRow {
        oid,
        schema: "public".into(),
        name: name.into(),
        typtype: i32::from(typtype),
        typcategory: i32::from(typcategory),
        typelem: Oid::new(0),
        typbasetype: Oid::new(0),
        range_subtype: None,
        range_of_multirange: None,
        typsend_is_textsend: false,
        attribute_names: None,
        attribute_type_oids: None,
    }
}

fn registry_from_catalog_rows(rows: Vec<CatalogRow>) -> Result<TypeRegistry, Error> {
    TypeRegistry::from_catalog(rows)
}

#[test]
fn empty_has_no_types() {
    assert!(TypeRegistry::default().get(oid::TEXT).is_none());
    assert!(TypeRegistry::default().get(Oid::new(20084)).is_none());
    assert_eq!(
        TypeRegistry::default().wire_oid(Oid::new(20084)),
        Oid::new(20084)
    );
}

#[test]
fn collect_keeps_lookup_by_oid() {
    let types: TypeRegistry = [
        pg_type(Oid::new(20090), "c", PgTypeKind::Base, None),
        pg_type(Oid::new(20084), "a", PgTypeKind::Enum, None),
        pg_type(Oid::new(20087), "b", PgTypeKind::Base, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.get(Oid::new(20084)).unwrap().name, "a");
    assert_eq!(types.get(Oid::new(20087)).unwrap().name, "b");
    assert_eq!(types.get(Oid::new(20090)).unwrap().name, "c");
    assert!(types.get(Oid::new(20085)).is_none());
}

#[test]
fn collect_keeps_the_last_of_the_same_oid() {
    let types: TypeRegistry = [
        pg_type(Oid::new(20090), "other", PgTypeKind::Base, None),
        pg_type(Oid::new(20084), "old", PgTypeKind::Base, None),
        pg_type(Oid::new(20084), "new", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    let kept = types.get(Oid::new(20084)).unwrap();
    assert_eq!(kept.name, "new");
    assert_eq!(kept.kind, PgTypeKind::Enum);
    assert_eq!(types.wire_oid(Oid::new(20084)), oid::TEXT);
    assert_eq!(types.get(Oid::new(20090)).unwrap().name, "other");
}

#[test]
fn is_named_compares_the_name_without_schema() {
    let types: TypeRegistry = [pg_type(Oid::new(20084), "mood", PgTypeKind::Enum, None)]
        .into_iter()
        .collect();

    assert!(types.is_named(Oid::new(20084), "mood"));
    assert!(!types.is_named(Oid::new(20084), "public.mood"));
    assert!(!types.is_named(Oid::new(20085), "mood"));
}

#[test]
fn wire_oid_follows_domains_and_same_wire_format() {
    let types: TypeRegistry = [
        pg_type(Oid::new(20084), "citext", PgTypeKind::Base, Some(oid::TEXT)),
        pg_type(
            Oid::new(20085),
            "email",
            PgTypeKind::Domain {
                base: Oid::new(20084),
            },
            None,
        ),
        pg_type(
            Oid::new(20086),
            "work_email",
            PgTypeKind::Domain {
                base: Oid::new(20085),
            },
            None,
        ),
        pg_type(
            Oid::new(20087),
            "positive",
            PgTypeKind::Domain { base: oid::INT4 },
            None,
        ),
        pg_type(Oid::new(20088), "mood", PgTypeKind::Enum, None),
        pg_type(
            Oid::new(20089),
            "mood_domain",
            PgTypeKind::Domain {
                base: Oid::new(20088),
            },
            None,
        ),
        pg_type(Oid::new(20090), "hstore", PgTypeKind::Base, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(Oid::new(20084)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20085)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20086)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20087)), oid::INT4);
    assert_eq!(types.wire_oid(Oid::new(20088)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20089)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20090)), Oid::new(20090));
    assert_eq!(types.wire_oid(Oid::new(29999)), Oid::new(29999));
    assert_eq!(types.wire_oid(oid::INT8), oid::INT8);
}

#[test]
fn wire_oid_of_a_cycle_is_unchanged() {
    let types: TypeRegistry = [
        pg_type(
            Oid::new(20084),
            "a",
            PgTypeKind::Base,
            Some(Oid::new(20085)),
        ),
        pg_type(
            Oid::new(20085),
            "b",
            PgTypeKind::Base,
            Some(Oid::new(20084)),
        ),
        pg_type(Oid::new(20086), "c", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(Oid::new(20084)), Oid::new(20084));
    assert_eq!(types.wire_oid(Oid::new(20085)), Oid::new(20085));
}

#[test]
fn from_catalog_rows_maps_kinds() {
    let mut domain = catalog_row(Oid::new(20085), "email", b'd', b'S');
    domain.typbasetype = oid::TEXT;
    let mut array = catalog_row(Oid::new(20086), "_mood", b'b', b'A');
    array.typelem = Oid::new(20084);
    let mut range = catalog_row(Oid::new(20087), "floatrange", b'r', b'R');
    range.range_subtype = Some(oid::FLOAT8);
    let mut multirange = catalog_row(Oid::new(20088), "floatmultirange", b'm', b'R');
    multirange.range_of_multirange = Some(Oid::new(20087));
    let mut composite = catalog_row(Oid::new(20089), "point3", b'c', b'C');
    composite.attribute_names =
        Some(PgArray::new(&[2], &[1], vec!["x".to_owned(), "tag".to_owned()]).unwrap());
    composite.attribute_type_oids =
        Some(PgArray::new(&[2], &[1], vec![oid::INT4, Oid::new(20084)]).unwrap());
    let mut citext_row = catalog_row(Oid::new(20090), "citext", b'b', b'S');
    citext_row.typsend_is_textsend = true;
    let hstore_row = catalog_row(Oid::new(20091), "hstore", b'b', b'U');
    let mut text_domain_send = catalog_row(Oid::new(20092), "label", b'd', b'S');
    text_domain_send.typbasetype = Oid::new(20090);
    text_domain_send.typsend_is_textsend = true;

    let types = registry_from_catalog_rows(vec![
        hstore_row,
        catalog_row(Oid::new(20084), "mood", b'e', b'E'),
        domain,
        array,
        range,
        multirange,
        composite,
        citext_row,
        text_domain_send,
        catalog_row(Oid::new(20093), "empty_row", b'c', b'C'),
    ])
    .unwrap();

    let mood = types.get(Oid::new(20084)).unwrap();
    assert_eq!(mood.kind, PgTypeKind::Enum);
    assert_eq!(mood.schema, "public");
    assert_eq!(mood.name, "mood");
    assert_eq!(mood.same_wire_format_as, None);
    assert_eq!(
        types.get(Oid::new(20085)).unwrap().kind,
        PgTypeKind::Domain { base: oid::TEXT }
    );
    assert_eq!(
        types.get(Oid::new(20086)).unwrap().kind,
        PgTypeKind::Array {
            element: Oid::new(20084)
        }
    );
    assert_eq!(
        types.get(Oid::new(20087)).unwrap().kind,
        PgTypeKind::Range {
            subtype: oid::FLOAT8
        }
    );
    assert_eq!(
        types.get(Oid::new(20088)).unwrap().kind,
        PgTypeKind::Multirange {
            range: Oid::new(20087)
        }
    );
    assert_eq!(
        types.get(Oid::new(20089)).unwrap().kind,
        PgTypeKind::Composite {
            fields: vec![
                ("x".to_owned(), oid::INT4),
                ("tag".to_owned(), Oid::new(20084))
            ]
        }
    );
    let citext = types.get(Oid::new(20090)).unwrap();
    assert_eq!(citext.kind, PgTypeKind::Base);
    assert_eq!(citext.same_wire_format_as, Some(oid::TEXT));
    let hstore = types.get(Oid::new(20091)).unwrap();
    assert_eq!(hstore.kind, PgTypeKind::Base);
    assert_eq!(hstore.same_wire_format_as, None);
    assert_eq!(
        types.get(Oid::new(20092)).unwrap().same_wire_format_as,
        None
    );
    assert_eq!(types.wire_oid(Oid::new(20092)), oid::TEXT);
    assert_eq!(
        types.get(Oid::new(20093)).unwrap().kind,
        PgTypeKind::Composite { fields: Vec::new() }
    );
}

#[test]
fn from_catalog_rows_rejects_a_range_without_subtype() {
    registry_from_catalog_rows(vec![catalog_row(Oid::new(20087), "floatrange", b'r', b'R')])
        .unwrap_err();
    registry_from_catalog_rows(vec![catalog_row(
        Oid::new(20088),
        "floatmultirange",
        b'm',
        b'R',
    )])
    .unwrap_err();
}

#[test]
fn oid_by_name_finds_a_unique_name() {
    let mut other_schema = pg_type(Oid::new(20086), "mood", PgTypeKind::Enum, None);
    other_schema.schema = "other".into();
    let types: TypeRegistry = [
        pg_type(Oid::new(20090), "vector", PgTypeKind::Base, None),
        pg_type(Oid::new(20084), "mood", PgTypeKind::Enum, None),
        other_schema,
        pg_type(Oid::new(20087), "citext", PgTypeKind::Base, Some(oid::TEXT)),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.oid_by_name("vector"), Some(Oid::new(20090)));
    assert_eq!(types.oid_by_name("citext"), Some(Oid::new(20087)));
    assert_eq!(types.oid_by_name("mood"), None);
    assert_eq!(types.oid_by_name("absent"), None);
    assert_eq!(types.oid_by_name(""), None);
    assert_eq!(TypeRegistry::default().oid_by_name("vector"), None);
}

#[test]
fn collect_keeps_the_last_of_many_with_the_same_oid() {
    let types: TypeRegistry = [
        pg_type(Oid::new(20084), "first", PgTypeKind::Base, None),
        pg_type(Oid::new(20090), "other", PgTypeKind::Base, None),
        pg_type(
            Oid::new(20084),
            "second",
            PgTypeKind::Domain { base: oid::INT4 },
            None,
        ),
        pg_type(
            Oid::new(20091),
            "alias",
            PgTypeKind::Domain {
                base: Oid::new(20084),
            },
            None,
        ),
        pg_type(Oid::new(20080), "lowest", PgTypeKind::Base, None),
        pg_type(Oid::new(20084), "third", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    let kept = types.get(Oid::new(20084)).unwrap();
    assert_eq!(kept.name, "third");
    assert_eq!(kept.kind, PgTypeKind::Enum);
    assert_eq!(types.wire_oid(Oid::new(20084)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20091)), oid::TEXT);
    assert_eq!(types.oid_by_name("first"), None);
    assert_eq!(types.oid_by_name("second"), None);
    assert_eq!(types.oid_by_name("third"), Some(Oid::new(20084)));
    assert!(!types.is_named(Oid::new(20084), "first"));
    assert_eq!(types.oid_by_name("lowest"), Some(Oid::new(20080)));
    assert_eq!(types.oid_by_name("other"), Some(Oid::new(20090)));
    assert_eq!(types.oid_by_name("alias"), Some(Oid::new(20091)));
}

#[test]
fn collect_of_the_same_oid_makes_a_shared_name_unique() {
    let types: TypeRegistry = [
        pg_type(Oid::new(20084), "mood", PgTypeKind::Enum, None),
        pg_type(Oid::new(20085), "mood", PgTypeKind::Enum, None),
        pg_type(Oid::new(20085), "weather", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.oid_by_name("mood"), Some(Oid::new(20084)));
    assert_eq!(types.oid_by_name("weather"), Some(Oid::new(20085)));
}

#[test]
fn collect_accepts_the_extreme_oids() {
    let types: TypeRegistry = [
        pg_type(Oid::new(u32::MAX), "highest", PgTypeKind::Enum, None),
        pg_type(Oid::new(0), "zero", PgTypeKind::Base, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.get(Oid::new(0)).unwrap().name, "zero");
    assert_eq!(types.get(Oid::new(u32::MAX)).unwrap().name, "highest");
    assert_eq!(types.wire_oid(Oid::new(u32::MAX)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(0)), Oid::new(0));
    assert!(types.get(Oid::new(1)).is_none());
    assert!(types.get(Oid::new(u32::MAX - 1)).is_none());
}

#[test]
fn is_named_is_true_for_each_schema_with_the_name() {
    let mut other_schema = pg_type(Oid::new(20086), "mood", PgTypeKind::Enum, None);
    other_schema.schema = "other".into();
    let types: TypeRegistry = [
        pg_type(Oid::new(20084), "mood", PgTypeKind::Enum, None),
        other_schema,
        pg_type(Oid::new(20085), "weather", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    assert!(types.is_named(Oid::new(20084), "mood"));
    assert!(types.is_named(Oid::new(20086), "mood"));
    assert!(!types.is_named(Oid::new(20085), "mood"));
    assert!(!types.is_named(Oid::new(20084), "weather"));
    assert!(!types.is_named(Oid::new(20084), ""));
    assert!(!types.is_named(Oid::new(20084), "Mood"));
    assert!(!types.is_named(Oid::new(20084), "moo"));
    assert!(!types.is_named(Oid::new(20084), "moods"));
    assert!(!TypeRegistry::default().is_named(Oid::new(20084), "mood"));
    assert!(!TypeRegistry::default().is_named(oid::TEXT, "text"));
}

#[test]
fn oid_by_name_matches_the_whole_name_with_case() {
    let types: TypeRegistry = [
        pg_type(Oid::new(20084), "mood", PgTypeKind::Enum, None),
        pg_type(Oid::new(20085), "moo", PgTypeKind::Enum, None),
        pg_type(Oid::new(20086), "moods", PgTypeKind::Enum, None),
        pg_type(Oid::new(20087), "Mood", PgTypeKind::Enum, None),
        pg_type(
            Oid::new(20088),
            "_mood",
            PgTypeKind::Array {
                element: Oid::new(20084),
            },
            None,
        ),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.oid_by_name("mood"), Some(Oid::new(20084)));
    assert_eq!(types.oid_by_name("moo"), Some(Oid::new(20085)));
    assert_eq!(types.oid_by_name("moods"), Some(Oid::new(20086)));
    assert_eq!(types.oid_by_name("Mood"), Some(Oid::new(20087)));
    assert_eq!(types.oid_by_name("_mood"), Some(Oid::new(20088)));
    assert_eq!(types.oid_by_name("MOOD"), None);
    assert_eq!(types.oid_by_name("mo"), None);
    assert_eq!(types.oid_by_name("mood "), None);
    assert_eq!(types.oid_by_name("public.mood"), None);
    assert_eq!(types.oid_by_name("zzz"), None);
    assert_eq!(types.oid_by_name("A"), None);
}

#[test]
fn oid_by_name_of_a_name_shared_by_many_is_none() {
    let types: TypeRegistry = [
        pg_type(Oid::new(20084), "b", PgTypeKind::Enum, None),
        pg_type(Oid::new(20085), "c", PgTypeKind::Enum, None),
        pg_type(Oid::new(20086), "b", PgTypeKind::Base, None),
        pg_type(Oid::new(20087), "a", PgTypeKind::Enum, None),
        pg_type(
            Oid::new(20088),
            "b",
            PgTypeKind::Domain { base: oid::INT4 },
            None,
        ),
        pg_type(Oid::new(20089), "c", PgTypeKind::Enum, None),
        pg_type(Oid::new(20090), "d", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.oid_by_name("a"), Some(Oid::new(20087)));
    assert_eq!(types.oid_by_name("b"), None);
    assert_eq!(types.oid_by_name("c"), None);
    assert_eq!(types.oid_by_name("d"), Some(Oid::new(20090)));
}

#[test]
fn wire_oid_of_other_kinds_is_unchanged() {
    let types: TypeRegistry = [
        pg_type(
            Oid::new(20084),
            "_mood",
            PgTypeKind::Array {
                element: Oid::new(20090),
            },
            None,
        ),
        pg_type(
            Oid::new(20085),
            "floatrange",
            PgTypeKind::Range {
                subtype: oid::FLOAT8,
            },
            None,
        ),
        pg_type(
            Oid::new(20086),
            "floatmultirange",
            PgTypeKind::Multirange {
                range: Oid::new(20085),
            },
            None,
        ),
        pg_type(
            Oid::new(20087),
            "point3",
            PgTypeKind::Composite {
                fields: vec![("x".to_owned(), oid::INT4)],
            },
            None,
        ),
        pg_type(
            Oid::new(20088),
            "moods",
            PgTypeKind::Domain {
                base: Oid::new(20084),
            },
            None,
        ),
        pg_type(
            Oid::new(20089),
            "span",
            PgTypeKind::Domain {
                base: Oid::new(20085),
            },
            None,
        ),
        pg_type(Oid::new(20090), "mood", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(Oid::new(20084)), Oid::new(20084));
    assert_eq!(types.wire_oid(Oid::new(20085)), Oid::new(20085));
    assert_eq!(types.wire_oid(Oid::new(20086)), Oid::new(20086));
    assert_eq!(types.wire_oid(Oid::new(20087)), Oid::new(20087));
    assert_eq!(types.wire_oid(Oid::new(20088)), Oid::new(20084));
    assert_eq!(types.wire_oid(Oid::new(20089)), Oid::new(20085));
}

#[test]
fn wire_oid_of_a_domain_over_an_unregistered_type_is_the_base() {
    let types: TypeRegistry = [
        pg_type(
            Oid::new(20084),
            "over_absent",
            PgTypeKind::Domain {
                base: Oid::new(29999),
            },
            None,
        ),
        pg_type(Oid::new(20085), "hstore", PgTypeKind::Base, None),
        pg_type(
            Oid::new(20086),
            "tags",
            PgTypeKind::Domain {
                base: Oid::new(20085),
            },
            None,
        ),
        pg_type(
            Oid::new(20087),
            "tag_set",
            PgTypeKind::Domain {
                base: Oid::new(20086),
            },
            None,
        ),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(Oid::new(20084)), Oid::new(29999));
    assert_eq!(types.wire_oid(Oid::new(20086)), Oid::new(20085));
    assert_eq!(types.wire_oid(Oid::new(20087)), Oid::new(20085));
}

#[test]
fn wire_oid_prefers_the_domain_base_then_the_same_wire_format() {
    let types: TypeRegistry = [
        pg_type(
            Oid::new(20084),
            "positive",
            PgTypeKind::Domain { base: oid::INT4 },
            Some(oid::TEXT),
        ),
        pg_type(
            Oid::new(20085),
            "label",
            PgTypeKind::Enum,
            Some(oid::VARCHAR),
        ),
        pg_type(Oid::new(20086), "mood", PgTypeKind::Enum, None),
        pg_type(
            Oid::new(20087),
            "mood_like",
            PgTypeKind::Base,
            Some(Oid::new(20086)),
        ),
        pg_type(
            Oid::new(20088),
            "positive_like",
            PgTypeKind::Base,
            Some(Oid::new(20084)),
        ),
        pg_type(
            Oid::new(20089),
            "absent_like",
            PgTypeKind::Base,
            Some(Oid::new(29999)),
        ),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(Oid::new(20084)), oid::INT4);
    assert_eq!(types.wire_oid(Oid::new(20085)), oid::VARCHAR);
    assert_eq!(types.wire_oid(Oid::new(20087)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20088)), oid::INT4);
    assert_eq!(types.wire_oid(Oid::new(20089)), Oid::new(29999));
}

#[test]
fn wire_oid_follows_a_chain_through_every_type() {
    let domains_over_int4: TypeRegistry = [
        pg_type(
            Oid::new(20084),
            "d0",
            PgTypeKind::Domain {
                base: Oid::new(20085),
            },
            None,
        ),
        pg_type(
            Oid::new(20085),
            "d1",
            PgTypeKind::Domain {
                base: Oid::new(20086),
            },
            None,
        ),
        pg_type(
            Oid::new(20086),
            "d2",
            PgTypeKind::Domain {
                base: Oid::new(20087),
            },
            None,
        ),
        pg_type(
            Oid::new(20087),
            "d3",
            PgTypeKind::Domain { base: oid::INT4 },
            None,
        ),
    ]
    .into_iter()
    .collect();
    for oid in (20084..=20087).map(Oid::new) {
        assert_eq!(domains_over_int4.wire_oid(oid), oid::INT4);
    }

    let domains_over_enum: TypeRegistry = [
        pg_type(Oid::new(20084), "mood", PgTypeKind::Enum, None),
        pg_type(
            Oid::new(20085),
            "d1",
            PgTypeKind::Domain {
                base: Oid::new(20084),
            },
            None,
        ),
        pg_type(
            Oid::new(20086),
            "d2",
            PgTypeKind::Domain {
                base: Oid::new(20085),
            },
            None,
        ),
        pg_type(
            Oid::new(20087),
            "d3",
            PgTypeKind::Domain {
                base: Oid::new(20086),
            },
            None,
        ),
    ]
    .into_iter()
    .collect();
    for oid in (20084..=20087).map(Oid::new) {
        assert_eq!(domains_over_enum.wire_oid(oid), oid::TEXT);
    }

    let one_domain: TypeRegistry = [pg_type(
        Oid::new(20084),
        "positive",
        PgTypeKind::Domain { base: oid::INT4 },
        None,
    )]
    .into_iter()
    .collect();
    assert_eq!(one_domain.wire_oid(Oid::new(20084)), oid::INT4);
}

#[test]
fn wire_oid_of_a_type_leading_into_a_cycle_is_unchanged() {
    let types: TypeRegistry = [
        pg_type(
            Oid::new(20084),
            "own_base",
            PgTypeKind::Domain {
                base: Oid::new(20084),
            },
            None,
        ),
        pg_type(
            Oid::new(20085),
            "own_format",
            PgTypeKind::Base,
            Some(Oid::new(20085)),
        ),
        pg_type(
            Oid::new(20086),
            "a",
            PgTypeKind::Domain {
                base: Oid::new(20087),
            },
            None,
        ),
        pg_type(
            Oid::new(20087),
            "b",
            PgTypeKind::Domain {
                base: Oid::new(20086),
            },
            None,
        ),
        pg_type(
            Oid::new(20088),
            "into_cycle",
            PgTypeKind::Domain {
                base: Oid::new(20086),
            },
            None,
        ),
        pg_type(
            Oid::new(20089),
            "positive",
            PgTypeKind::Domain { base: oid::INT4 },
            None,
        ),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(Oid::new(20084)), Oid::new(20084));
    assert_eq!(types.wire_oid(Oid::new(20085)), Oid::new(20085));
    assert_eq!(types.wire_oid(Oid::new(20086)), Oid::new(20086));
    assert_eq!(types.wire_oid(Oid::new(20087)), Oid::new(20087));
    assert_eq!(types.wire_oid(Oid::new(20088)), Oid::new(20088));
    assert_eq!(types.wire_oid(Oid::new(20089)), oid::INT4);
}

#[test]
fn from_catalog_rows_maps_other_typtypes_to_base() {
    let mut pseudo = catalog_row(Oid::new(20084), "pseudo", b'p', b'P');
    pseudo.typelem = oid::INT4;
    pseudo.typbasetype = oid::INT4;
    pseudo.range_subtype = Some(oid::INT4);
    pseudo.range_of_multirange = Some(Oid::new(20087));
    let mut negative = catalog_row(Oid::new(20085), "negative", b'b', b'U');
    negative.typtype = -1;
    let mut empty = catalog_row(Oid::new(20086), "empty", b'b', b'U');
    empty.typtype = 0;
    empty.typcategory = 0;
    let mut beyond_a_byte = catalog_row(Oid::new(20087), "beyond_a_byte", b'b', b'U');
    beyond_a_byte.typtype = i32::from(b'e') + 256;
    let mut subscripted = catalog_row(Oid::new(20088), "pair", b'b', b'G');
    subscripted.typelem = oid::FLOAT8;
    let mut array_category_beyond_a_byte = catalog_row(Oid::new(20089), "list", b'b', b'A');
    array_category_beyond_a_byte.typcategory = i32::from(b'A') + 256;
    array_category_beyond_a_byte.typelem = oid::INT4;

    let types = registry_from_catalog_rows(vec![
        pseudo,
        negative,
        empty,
        beyond_a_byte,
        subscripted,
        array_category_beyond_a_byte,
    ])
    .unwrap();

    for oid in (20084..=20089).map(Oid::new) {
        let pg_type = types.get(oid).unwrap();
        assert_eq!(pg_type.kind, PgTypeKind::Base, "{oid}");
        assert_eq!(pg_type.same_wire_format_as, None, "{oid}");
        assert_eq!(types.wire_oid(oid), oid);
    }
}

#[test]
fn from_catalog_rows_prefers_typtype_over_typcategory() {
    let mut domain_over_array = catalog_row(Oid::new(20084), "moods", b'd', b'A');
    domain_over_array.typbasetype = Oid::new(20090);
    domain_over_array.typelem = Oid::new(20091);
    let enum_in_array_category = catalog_row(Oid::new(20085), "mood", b'e', b'A');
    let mut range = catalog_row(Oid::new(20086), "span", b'r', b'A');
    range.range_subtype = Some(oid::INT4);
    range.typelem = oid::INT4;
    let mut multirange = catalog_row(Oid::new(20087), "spans", b'm', b'A');
    multirange.range_of_multirange = Some(Oid::new(20086));
    multirange.range_subtype = Some(oid::INT8);
    let composite = catalog_row(Oid::new(20088), "pair", b'c', b'A');

    let types = registry_from_catalog_rows(vec![
        domain_over_array,
        enum_in_array_category,
        range,
        multirange,
        composite,
    ])
    .unwrap();

    assert_eq!(
        types.get(Oid::new(20084)).unwrap().kind,
        PgTypeKind::Domain {
            base: Oid::new(20090)
        }
    );
    assert_eq!(types.get(Oid::new(20085)).unwrap().kind, PgTypeKind::Enum);
    assert_eq!(
        types.get(Oid::new(20086)).unwrap().kind,
        PgTypeKind::Range { subtype: oid::INT4 }
    );
    assert_eq!(
        types.get(Oid::new(20087)).unwrap().kind,
        PgTypeKind::Multirange {
            range: Oid::new(20086)
        }
    );
    assert_eq!(
        types.get(Oid::new(20088)).unwrap().kind,
        PgTypeKind::Composite { fields: Vec::new() }
    );
}

#[test]
fn from_catalog_rows_keeps_same_wire_format_for_base_only() {
    let mut rows = vec![
        catalog_row(Oid::new(20084), "mood", b'e', b'E'),
        catalog_row(Oid::new(20085), "_citext", b'b', b'A'),
        catalog_row(Oid::new(20086), "span", b'r', b'R'),
        catalog_row(Oid::new(20087), "spans", b'm', b'R'),
        catalog_row(Oid::new(20088), "pair", b'c', b'C'),
        catalog_row(Oid::new(20089), "email", b'd', b'S'),
        catalog_row(Oid::new(20090), "citext", b'b', b'S'),
        catalog_row(Oid::new(20091), "pseudo", b'p', b'P'),
    ];
    for row in &mut rows {
        row.typsend_is_textsend = true;
        row.typelem = Oid::new(20090);
        row.typbasetype = Oid::new(20090);
        row.range_subtype = Some(oid::INT4);
        row.range_of_multirange = Some(Oid::new(20086));
    }

    let types = registry_from_catalog_rows(rows).unwrap();

    for oid in (20084..=20089).map(Oid::new) {
        assert_eq!(types.get(oid).unwrap().same_wire_format_as, None, "{oid}");
    }
    assert_eq!(
        types.get(Oid::new(20090)).unwrap().same_wire_format_as,
        Some(oid::TEXT)
    );
    assert_eq!(
        types.get(Oid::new(20091)).unwrap().same_wire_format_as,
        Some(oid::TEXT)
    );
    assert_eq!(types.wire_oid(Oid::new(20084)), oid::TEXT);
    assert_eq!(types.wire_oid(Oid::new(20085)), Oid::new(20085));
    assert_eq!(types.wire_oid(Oid::new(20089)), oid::TEXT);
}

#[test]
fn from_catalog_rows_pairs_composite_names_with_type_oids() {
    let names = |names: &[&str]| {
        let names: Vec<String> = names.iter().map(|&name| name.to_owned()).collect();
        Some(PgArray::new(&[names.len()], &[1], names).unwrap())
    };
    let type_oids = |oids: &[Oid]| Some(PgArray::new(&[oids.len()], &[1], oids.to_vec()).unwrap());

    let mut one_field = catalog_row(Oid::new(20084), "one_field", b'c', b'C');
    one_field.attribute_names = names(&["only"]);
    one_field.attribute_type_oids = type_oids(&[oid::TEXT]);
    let mut more_names = catalog_row(Oid::new(20085), "more_names", b'c', b'C');
    more_names.attribute_names = names(&["x", "y", "z"]);
    more_names.attribute_type_oids = type_oids(&[oid::INT4, oid::INT8]);
    let mut more_type_oids = catalog_row(Oid::new(20086), "more_type_oids", b'c', b'C');
    more_type_oids.attribute_names = names(&["x"]);
    more_type_oids.attribute_type_oids = type_oids(&[oid::INT4, oid::INT8]);
    let mut names_only = catalog_row(Oid::new(20087), "names_only", b'c', b'C');
    names_only.attribute_names = names(&["x"]);
    let mut type_oids_only = catalog_row(Oid::new(20088), "type_oids_only", b'c', b'C');
    type_oids_only.attribute_type_oids = type_oids(&[oid::INT4]);
    let mut same_names = catalog_row(Oid::new(20089), "same_names", b'c', b'C');
    same_names.attribute_names = names(&["x", "x"]);
    same_names.attribute_type_oids = type_oids(&[Oid::new(20084), Oid::new(20089)]);
    let mut not_composite = catalog_row(Oid::new(20090), "not_composite", b'b', b'U');
    not_composite.attribute_names = names(&["x"]);
    not_composite.attribute_type_oids = type_oids(&[oid::INT4]);

    let types = registry_from_catalog_rows(vec![
        one_field,
        more_names,
        more_type_oids,
        names_only,
        type_oids_only,
        same_names,
        not_composite,
    ])
    .unwrap();
    let fields_of = |oid: Oid| match &types.get(oid).unwrap().kind {
        PgTypeKind::Composite { fields } => fields.clone(),
        other => vec![(format!("{other:?}"), Oid::new(0))],
    };

    assert_eq!(fields_of(Oid::new(20084)), [("only".to_owned(), oid::TEXT)]);
    assert_eq!(
        fields_of(Oid::new(20085)),
        [("x".to_owned(), oid::INT4), ("y".to_owned(), oid::INT8)]
    );
    assert_eq!(fields_of(Oid::new(20086)), [("x".to_owned(), oid::INT4)]);
    assert_eq!(fields_of(Oid::new(20087)), []);
    assert_eq!(fields_of(Oid::new(20088)), []);
    assert_eq!(
        fields_of(Oid::new(20089)),
        [
            ("x".to_owned(), Oid::new(20084)),
            ("x".to_owned(), Oid::new(20089))
        ]
    );
    assert_eq!(types.get(Oid::new(20090)).unwrap().kind, PgTypeKind::Base);
}

#[test]
fn from_catalog_rows_error_names_the_range_oid() {
    let mut range_with_multirange_column = catalog_row(Oid::new(20087), "floatrange", b'r', b'R');
    range_with_multirange_column.range_of_multirange = Some(Oid::new(20088));
    let range_error = PgType::try_from(range_with_multirange_column).unwrap_err();
    assert!(
        matches!(&range_error, Error::ServerInconsistent(message) if message == "range type 20087 has no pg_range row")
    );

    let mut multirange_with_subtype_column =
        catalog_row(Oid::new(20088), "floatmultirange", b'm', b'R');
    multirange_with_subtype_column.range_subtype = Some(oid::FLOAT8);
    let multirange_error = PgType::try_from(multirange_with_subtype_column).unwrap_err();
    assert!(
        matches!(&multirange_error, Error::ServerInconsistent(message) if message == "multirange type 20088 has no pg_range row")
    );

    let mut valid = catalog_row(Oid::new(20086), "mood", b'e', b'E');
    valid.typsend_is_textsend = false;
    registry_from_catalog_rows(vec![
        valid,
        catalog_row(Oid::new(20087), "floatrange", b'r', b'R'),
    ])
    .unwrap_err();
}

#[test]
fn from_catalog_sorts_and_resolves_wire_oids() {
    let mut email = catalog_row(Oid::new(20086), "email", b'd', b'S');
    email.typbasetype = Oid::new(20084);
    let mut citext = catalog_row(Oid::new(20084), "citext", b'b', b'S');
    citext.typsend_is_textsend = true;
    let mood = catalog_row(Oid::new(20085), "mood", b'e', b'E');

    let types = TypeRegistry::from_catalog(vec![email, citext, mood]).unwrap();

    assert_eq!(types.wire_oid(Oid::new(20086)), oid::TEXT);
    assert_eq!(types.oid_by_name("mood"), Some(Oid::new(20085)));
    assert_eq!(types.get(Oid::new(20084)).unwrap().name, "citext");
    assert!(
        TypeRegistry::from_catalog(Vec::new())
            .unwrap()
            .get(Oid::new(20084))
            .is_none()
    );
}

const CATALOG_COLUMN_OIDS: [Oid; 12] = [
    oid::INT8,
    oid::TEXT,
    oid::TEXT,
    oid::INT4,
    oid::INT4,
    oid::INT8,
    oid::INT8,
    oid::INT8,
    oid::INT8,
    oid::BOOL,
    oid::TEXT_ARRAY,
    oid::INT8_ARRAY,
];

fn row_description_payload(column_oids: &[Oid]) -> Vec<u8> {
    let mut payload = (column_oids.len() as u16).to_be_bytes().to_vec();
    for column_oid in column_oids {
        payload.extend_from_slice(b"column\0");
        payload.extend_from_slice(&0_u32.to_be_bytes());
        payload.extend_from_slice(&0_i16.to_be_bytes());
        payload.extend_from_slice(&column_oid.get().to_be_bytes());
        payload.extend_from_slice(&(-1_i16).to_be_bytes());
        payload.extend_from_slice(&(-1_i32).to_be_bytes());
        payload.extend_from_slice(&0_u16.to_be_bytes());
    }
    payload
}

fn data_row_payload(values: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut payload = (values.len() as u16).to_be_bytes().to_vec();
    for value in values {
        match value {
            Some(bytes) => {
                payload.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
                payload.extend_from_slice(bytes);
            }
            None => payload.extend_from_slice(&(-1_i32).to_be_bytes()),
        }
    }
    payload
}

fn binary_value<V: crate::conversion::ToWireValue>(value: V, target_oid: Oid) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    value
        .encode(
            target_oid,
            &mut buf,
            &crate::conn_context::ConnContext::default(),
        )
        .unwrap();
    Some(buf.split_off(4))
}

fn text_value(text: &str) -> Option<Vec<u8>> {
    Some(text.as_bytes().to_vec())
}

fn catalog_type_from_binary_row(values: &[Option<Vec<u8>>]) -> crate::Result<PgType> {
    let description = row_description_payload(&CATALOG_COLUMN_OIDS);
    let description = crate::protocol::backend::query::RowDescription::parse(&description)?;
    let row = data_row_payload(values);
    CatalogRow::from_row_binary(
        description.fields(),
        DataRow::parse(&row)?,
        &crate::conn_context::ConnContext::default(),
    )
    .map_err(crate::Error::from)
    .and_then(PgType::try_from)
}

fn catalog_type_from_text_row(values: &[Option<Vec<u8>>]) -> crate::Result<PgType> {
    let description = row_description_payload(&CATALOG_COLUMN_OIDS);
    let description = crate::protocol::backend::query::RowDescription::parse(&description)?;
    let row = data_row_payload(values);
    CatalogRow::from_row_text(
        description.fields(),
        DataRow::parse(&row)?,
        &crate::conn_context::ConnContext::default(),
    )
    .map_err(crate::Error::from)
    .and_then(PgType::try_from)
}

#[test]
fn catalog_type_from_binary_row_decodes_each_column() {
    let composite = catalog_type_from_binary_row(&[
        binary_value(i64::from(u32::MAX), oid::INT8),
        binary_value("inventory", oid::TEXT),
        binary_value("item", oid::TEXT),
        binary_value(i32::from(b'c'), oid::INT4),
        binary_value(i32::from(b'C'), oid::INT4),
        binary_value(0_i64, oid::INT8),
        binary_value(0_i64, oid::INT8),
        None,
        None,
        binary_value(false, oid::BOOL),
        binary_value(
            PgArray::new(&[2], &[1], vec!["name", "price"]).unwrap(),
            oid::TEXT_ARRAY,
        ),
        binary_value(
            PgArray::new(&[2], &[1], vec![i64::from(oid::TEXT.get()), 3_000_000_000]).unwrap(),
            oid::INT8_ARRAY,
        ),
    ])
    .unwrap();
    assert_eq!(
        composite,
        PgType {
            oid: Oid::new(u32::MAX),
            schema: "inventory".into(),
            name: "item".into(),
            kind: PgTypeKind::Composite {
                fields: vec![
                    ("name".to_owned(), oid::TEXT),
                    ("price".to_owned(), Oid::new(3_000_000_000))
                ]
            },
            same_wire_format_as: None,
        }
    );

    let range = catalog_type_from_binary_row(&[
        binary_value(20087_i64, oid::INT8),
        binary_value("public", oid::TEXT),
        binary_value("floatrange", oid::TEXT),
        binary_value(i32::from(b'r'), oid::INT4),
        binary_value(i32::from(b'R'), oid::INT4),
        binary_value(0_i64, oid::INT8),
        binary_value(0_i64, oid::INT8),
        binary_value(i64::from(oid::FLOAT8.get()), oid::INT8),
        None,
        binary_value(false, oid::BOOL),
        None,
        None,
    ])
    .unwrap();
    assert_eq!(
        range.kind,
        PgTypeKind::Range {
            subtype: oid::FLOAT8
        }
    );

    let text_like = catalog_type_from_binary_row(&[
        binary_value(20090_i64, oid::INT8),
        binary_value("public", oid::TEXT),
        binary_value("citext", oid::TEXT),
        binary_value(i32::from(b'b'), oid::INT4),
        binary_value(i32::from(b'S'), oid::INT4),
        binary_value(0_i64, oid::INT8),
        binary_value(0_i64, oid::INT8),
        None,
        None,
        binary_value(true, oid::BOOL),
        None,
        None,
    ])
    .unwrap();
    assert_eq!(text_like.kind, PgTypeKind::Base);
    assert_eq!(text_like.same_wire_format_as, Some(oid::TEXT));
}

#[test]
fn catalog_type_from_text_row_decodes_each_column() {
    let composite = catalog_type_from_text_row(&[
        text_value("4294967295"),
        text_value("inventory"),
        text_value("item"),
        text_value("99"),
        text_value("67"),
        text_value("0"),
        text_value("0"),
        None,
        None,
        text_value("f"),
        text_value("{name,\"unit price\"}"),
        text_value("{25,3000000000}"),
    ])
    .unwrap();
    assert_eq!(
        composite,
        PgType {
            oid: Oid::new(u32::MAX),
            schema: "inventory".into(),
            name: "item".into(),
            kind: PgTypeKind::Composite {
                fields: vec![
                    ("name".to_owned(), oid::TEXT),
                    ("unit price".to_owned(), Oid::new(3_000_000_000))
                ]
            },
            same_wire_format_as: None,
        }
    );

    let multirange = catalog_type_from_text_row(&[
        text_value("20088"),
        text_value("public"),
        text_value("floatmultirange"),
        text_value("109"),
        text_value("82"),
        text_value("0"),
        text_value("0"),
        None,
        text_value("20087"),
        text_value("f"),
        None,
        None,
    ])
    .unwrap();
    assert_eq!(
        multirange.kind,
        PgTypeKind::Multirange {
            range: Oid::new(20087)
        }
    );

    let domain = catalog_type_from_text_row(&[
        text_value("20085"),
        text_value("public"),
        text_value("email"),
        text_value("100"),
        text_value("83"),
        text_value("0"),
        text_value("25"),
        None,
        None,
        text_value("t"),
        None,
        None,
    ])
    .unwrap();
    assert_eq!(domain.kind, PgTypeKind::Domain { base: oid::TEXT });
    assert_eq!(domain.same_wire_format_as, None);
}

#[test]
fn catalog_type_from_row_rejects_invalid_columns() {
    let enum_row = || {
        vec![
            binary_value(20084_i64, oid::INT8),
            binary_value("public", oid::TEXT),
            binary_value("mood", oid::TEXT),
            binary_value(i32::from(b'e'), oid::INT4),
            binary_value(i32::from(b'E'), oid::INT4),
            binary_value(0_i64, oid::INT8),
            binary_value(0_i64, oid::INT8),
            None,
            None,
            binary_value(false, oid::BOOL),
            None,
            None,
        ]
    };
    assert_eq!(
        catalog_type_from_binary_row(&enum_row()).unwrap().kind,
        PgTypeKind::Enum
    );

    let mut oid_beyond_u32 = enum_row();
    oid_beyond_u32[0] = binary_value(i64::from(u32::MAX) + 1, oid::INT8);
    catalog_type_from_binary_row(&oid_beyond_u32).unwrap_err();

    let mut negative_oid = enum_row();
    negative_oid[0] = binary_value(-1_i64, oid::INT8);
    catalog_type_from_binary_row(&negative_oid).unwrap_err();

    let mut null_oid = enum_row();
    null_oid[0] = None;
    catalog_type_from_binary_row(&null_oid).unwrap_err();

    let mut null_name = enum_row();
    null_name[2] = None;
    catalog_type_from_binary_row(&null_name).unwrap_err();

    let mut null_typsend = enum_row();
    null_typsend[9] = None;
    catalog_type_from_binary_row(&null_typsend).unwrap_err();

    let mut range_without_subtype = enum_row();
    range_without_subtype[3] = binary_value(i32::from(b'r'), oid::INT4);
    catalog_type_from_binary_row(&range_without_subtype).unwrap_err();
}
