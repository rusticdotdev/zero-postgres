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
        typelem: 0,
        typbasetype: 0,
        range_subtype: None,
        range_of_multirange: None,
        typsend_is_textsend: false,
        attribute_names: None,
        attribute_type_oids: None,
    }
}

fn registry_from_catalog_rows(rows: Vec<CatalogRow>) -> Result<TypeRegistry> {
    rows.into_iter().map(PgType::try_from).collect()
}

#[test]
fn empty_has_no_types() {
    assert!(TypeRegistry::default().get(oid::TEXT).is_none());
    assert!(TypeRegistry::default().get(20084).is_none());
    assert_eq!(TypeRegistry::default().wire_oid(20084), 20084);
}

#[test]
fn collect_keeps_lookup_by_oid() {
    let types: TypeRegistry = [
        pg_type(20090, "c", PgTypeKind::Base, None),
        pg_type(20084, "a", PgTypeKind::Enum, None),
        pg_type(20087, "b", PgTypeKind::Base, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.get(20084).unwrap().name, "a");
    assert_eq!(types.get(20087).unwrap().name, "b");
    assert_eq!(types.get(20090).unwrap().name, "c");
    assert!(types.get(20085).is_none());
}

#[test]
fn collect_keeps_the_last_of_the_same_oid() {
    let types: TypeRegistry = [
        pg_type(20090, "other", PgTypeKind::Base, None),
        pg_type(20084, "old", PgTypeKind::Base, None),
        pg_type(20084, "new", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    let kept = types.get(20084).unwrap();
    assert_eq!(kept.name, "new");
    assert_eq!(kept.kind, PgTypeKind::Enum);
    assert_eq!(types.wire_oid(20084), oid::TEXT);
    assert_eq!(types.get(20090).unwrap().name, "other");
}

#[test]
fn is_named_compares_the_name_without_schema() {
    let types: TypeRegistry = [pg_type(20084, "mood", PgTypeKind::Enum, None)]
        .into_iter()
        .collect();

    assert!(types.is_named(20084, "mood"));
    assert!(!types.is_named(20084, "public.mood"));
    assert!(!types.is_named(20085, "mood"));
}

#[test]
fn wire_oid_follows_domains_and_same_wire_format() {
    let types: TypeRegistry = [
        pg_type(20084, "citext", PgTypeKind::Base, Some(oid::TEXT)),
        pg_type(20085, "email", PgTypeKind::Domain { base: 20084 }, None),
        pg_type(
            20086,
            "work_email",
            PgTypeKind::Domain { base: 20085 },
            None,
        ),
        pg_type(
            20087,
            "positive",
            PgTypeKind::Domain { base: oid::INT4 },
            None,
        ),
        pg_type(20088, "mood", PgTypeKind::Enum, None),
        pg_type(
            20089,
            "mood_domain",
            PgTypeKind::Domain { base: 20088 },
            None,
        ),
        pg_type(20090, "hstore", PgTypeKind::Base, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(20084), oid::TEXT);
    assert_eq!(types.wire_oid(20085), oid::TEXT);
    assert_eq!(types.wire_oid(20086), oid::TEXT);
    assert_eq!(types.wire_oid(20087), oid::INT4);
    assert_eq!(types.wire_oid(20088), oid::TEXT);
    assert_eq!(types.wire_oid(20089), oid::TEXT);
    assert_eq!(types.wire_oid(20090), 20090);
    assert_eq!(types.wire_oid(29999), 29999);
    assert_eq!(types.wire_oid(oid::INT8), oid::INT8);
}

#[test]
fn wire_oid_of_a_cycle_is_unchanged() {
    let types: TypeRegistry = [
        pg_type(20084, "a", PgTypeKind::Base, Some(20085)),
        pg_type(20085, "b", PgTypeKind::Base, Some(20084)),
        pg_type(20086, "c", PgTypeKind::Enum, None),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.wire_oid(20084), 20084);
    assert_eq!(types.wire_oid(20085), 20085);
}

#[test]
fn from_catalog_rows_maps_kinds() {
    let mut domain = catalog_row(20085, "email", b'd', b'S');
    domain.typbasetype = oid::TEXT;
    let mut array = catalog_row(20086, "_mood", b'b', b'A');
    array.typelem = 20084;
    let mut range = catalog_row(20087, "floatrange", b'r', b'R');
    range.range_subtype = Some(oid::FLOAT8);
    let mut multirange = catalog_row(20088, "floatmultirange", b'm', b'R');
    multirange.range_of_multirange = Some(20087);
    let mut composite = catalog_row(20089, "point3", b'c', b'C');
    composite.attribute_names =
        Some(PgArray::new(&[2], &[1], vec!["x".to_owned(), "tag".to_owned()]).unwrap());
    composite.attribute_type_oids = Some(PgArray::new(&[2], &[1], vec![oid::INT4, 20084]).unwrap());
    let mut citext_row = catalog_row(20090, "citext", b'b', b'S');
    citext_row.typsend_is_textsend = true;
    let hstore_row = catalog_row(20091, "hstore", b'b', b'U');
    let mut text_domain_send = catalog_row(20092, "label", b'd', b'S');
    text_domain_send.typbasetype = 20090;
    text_domain_send.typsend_is_textsend = true;

    let types = registry_from_catalog_rows(vec![
        hstore_row,
        catalog_row(20084, "mood", b'e', b'E'),
        domain,
        array,
        range,
        multirange,
        composite,
        citext_row,
        text_domain_send,
        catalog_row(20093, "empty_row", b'c', b'C'),
    ])
    .unwrap();

    let mood = types.get(20084).unwrap();
    assert_eq!(mood.kind, PgTypeKind::Enum);
    assert_eq!(mood.schema, "public");
    assert_eq!(mood.name, "mood");
    assert_eq!(mood.same_wire_format_as, None);
    assert_eq!(
        types.get(20085).unwrap().kind,
        PgTypeKind::Domain { base: oid::TEXT }
    );
    assert_eq!(
        types.get(20086).unwrap().kind,
        PgTypeKind::Array { element: 20084 }
    );
    assert_eq!(
        types.get(20087).unwrap().kind,
        PgTypeKind::Range {
            subtype: oid::FLOAT8
        }
    );
    assert_eq!(
        types.get(20088).unwrap().kind,
        PgTypeKind::Multirange { range: 20087 }
    );
    assert_eq!(
        types.get(20089).unwrap().kind,
        PgTypeKind::Composite {
            fields: vec![("x".to_owned(), oid::INT4), ("tag".to_owned(), 20084)]
        }
    );
    let citext = types.get(20090).unwrap();
    assert_eq!(citext.kind, PgTypeKind::Base);
    assert_eq!(citext.same_wire_format_as, Some(oid::TEXT));
    let hstore = types.get(20091).unwrap();
    assert_eq!(hstore.kind, PgTypeKind::Base);
    assert_eq!(hstore.same_wire_format_as, None);
    assert_eq!(types.get(20092).unwrap().same_wire_format_as, None);
    assert_eq!(types.wire_oid(20092), oid::TEXT);
    assert_eq!(
        types.get(20093).unwrap().kind,
        PgTypeKind::Composite { fields: Vec::new() }
    );
}

#[test]
fn from_catalog_rows_rejects_a_range_without_subtype() {
    registry_from_catalog_rows(vec![catalog_row(20087, "floatrange", b'r', b'R')]).unwrap_err();
    registry_from_catalog_rows(vec![catalog_row(20088, "floatmultirange", b'm', b'R')])
        .unwrap_err();
}

#[test]
fn oid_by_name_finds_a_unique_name() {
    let mut other_schema = pg_type(20086, "mood", PgTypeKind::Enum, None);
    other_schema.schema = "other".into();
    let types: TypeRegistry = [
        pg_type(20090, "vector", PgTypeKind::Base, None),
        pg_type(20084, "mood", PgTypeKind::Enum, None),
        other_schema,
        pg_type(20087, "citext", PgTypeKind::Base, Some(oid::TEXT)),
    ]
    .into_iter()
    .collect();

    assert_eq!(types.oid_by_name("vector"), Some(20090));
    assert_eq!(types.oid_by_name("citext"), Some(20087));
    assert_eq!(types.oid_by_name("mood"), None);
    assert_eq!(types.oid_by_name("absent"), None);
    assert_eq!(types.oid_by_name(""), None);
    assert_eq!(TypeRegistry::default().oid_by_name("vector"), None);
}
