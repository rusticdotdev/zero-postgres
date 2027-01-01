#![allow(clippy::panic, clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use core::ops::Bound;
use std::env;
use std::sync::Arc;

use zero_postgres::conversion::{PgArray, PgRange};
use zero_postgres::r#macro::PgEnum;
use zero_postgres::protocol::types::{Oid, oid};
use zero_postgres::sync::Conn;
use zero_postgres::{Error, PgType, PgTypeKind, TypeRegistry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "round_trip_mood", case = "lowercase")]
enum Mood {
    Sad,
    Ok,
    Happy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "element_mood", case = "lowercase")]
enum ElementMood {
    Sad,
    Ok,
    Happy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "named_round_trip_mood", case = "lowercase")]
enum NamedMood {
    Sad,
    Ok,
    Happy,
}

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

fn conn_in_new_schema(schema: &str) -> Result<Conn, Error> {
    let mut conn = get_conn()?;
    conn.query_drop(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))?;
    conn.query_drop(&format!("CREATE SCHEMA {schema}"))?;
    conn.query_drop(&format!("SET search_path = {schema}, public"))?;
    Ok(conn)
}

fn conn_in_schema(schema: &str) -> Result<Conn, Error> {
    let mut conn = get_conn()?;
    conn.query_drop(&format!("SET search_path = {schema}, public"))?;
    Ok(conn)
}

fn load_and_set_type_registry(conn: &mut Conn) -> Result<Arc<TypeRegistry>, Error> {
    let registry = Arc::new(conn.load_all_types()?);
    conn.set_type_registry(Arc::clone(&registry));
    Ok(registry)
}

fn type_in_schema<'a>(
    registry: &'a TypeRegistry,
    schema: &str,
    name: &str,
    oid: Oid,
) -> Result<&'a PgType, Error> {
    let pg_type = registry
        .get(oid)
        .unwrap_or_else(|| panic!("type {schema}.{name} with oid {oid} is not in the registry"));
    assert_eq!(pg_type.oid, oid);
    assert_eq!(pg_type.schema, schema);
    assert_eq!(pg_type.name, name);
    Ok(pg_type)
}

fn oid_of(conn: &mut Conn, type_name: &str) -> Result<Oid, Error> {
    let row: Option<(Oid,)> = conn.exec_first("SELECT $1::text::regtype::oid", (type_name,))?;
    Ok(row.map_or(Oid::new(0), |(oid,)| oid))
}

#[test]
fn load_maps_each_kind() -> Result<(), Error> {
    let schema = "zero_postgres_registry_kinds";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')")?;
    conn.query_drop("CREATE DOMAIN email AS text CHECK (VALUE LIKE '%@%')")?;
    conn.query_drop("CREATE DOMAIN work_email AS email")?;
    conn.query_drop("CREATE DOMAIN best_mood AS mood")?;
    conn.query_drop("CREATE DOMAIN moods AS mood[]")?;
    conn.query_drop("CREATE TYPE floatrange AS RANGE (subtype = float8)")?;
    conn.query_drop("CREATE TYPE item AS (name text, dropped int4, feeling mood, price numeric)")?;
    conn.query_drop("ALTER TYPE item DROP ATTRIBUTE dropped")?;
    conn.query_drop("CREATE TYPE nothing AS ()")?;
    conn.query_drop("CREATE TABLE stock (id int4)")?;

    let registry = conn.load_all_types()?;

    let mood_oid = oid_of(&mut conn, "mood")?;
    let mood = type_in_schema(&registry, schema, "mood", mood_oid)?;
    assert_eq!(mood.kind, PgTypeKind::Enum);
    assert_eq!(mood.same_wire_format_as, None);
    assert_eq!(registry.root_oid(mood_oid), mood_oid);

    let mood_array_oid = oid_of(&mut conn, "mood[]")?;
    assert_eq!(
        type_in_schema(&registry, schema, "_mood", mood_array_oid)?.kind,
        PgTypeKind::Array {
            element: mood_oid,
            delimiter: b','
        }
    );
    assert_eq!(registry.root_oid(mood_array_oid), mood_array_oid);

    let email_oid = oid_of(&mut conn, "email")?;
    assert_eq!(
        type_in_schema(&registry, schema, "email", email_oid)?.kind,
        PgTypeKind::Domain { base: oid::TEXT }
    );
    let work_email_oid = oid_of(&mut conn, "work_email")?;
    assert_eq!(
        type_in_schema(&registry, schema, "work_email", work_email_oid)?.kind,
        PgTypeKind::Domain { base: email_oid }
    );
    assert_eq!(registry.root_oid(work_email_oid), oid::TEXT);
    let best_mood_oid = oid_of(&mut conn, "best_mood")?;
    assert_eq!(
        type_in_schema(&registry, schema, "best_mood", best_mood_oid)?.kind,
        PgTypeKind::Domain { base: mood_oid }
    );
    assert_eq!(registry.root_oid(best_mood_oid), mood_oid);
    let moods_oid = oid_of(&mut conn, "moods")?;
    assert_eq!(
        type_in_schema(&registry, schema, "moods", moods_oid)?.kind,
        PgTypeKind::Domain {
            base: mood_array_oid
        }
    );
    assert_eq!(registry.root_oid(moods_oid), mood_array_oid);

    let floatrange_oid = oid_of(&mut conn, "floatrange")?;
    assert_eq!(
        type_in_schema(&registry, schema, "floatrange", floatrange_oid)?.kind,
        PgTypeKind::Range {
            subtype: oid::FLOAT8
        }
    );
    let floatmultirange_oid = oid_of(&mut conn, "floatmultirange")?;
    assert_eq!(
        type_in_schema(&registry, schema, "floatmultirange", floatmultirange_oid)?.kind,
        PgTypeKind::Multirange {
            range: floatrange_oid
        }
    );
    let floatrange_array_oid = oid_of(&mut conn, "floatrange[]")?;
    assert_eq!(
        type_in_schema(&registry, schema, "_floatrange", floatrange_array_oid)?.kind,
        PgTypeKind::Array {
            element: floatrange_oid,
            delimiter: b','
        }
    );

    let item_oid = oid_of(&mut conn, "item")?;
    assert_eq!(
        type_in_schema(&registry, schema, "item", item_oid)?.kind,
        PgTypeKind::Composite {
            fields: vec![
                ("name".to_owned(), oid::TEXT),
                ("feeling".to_owned(), mood_oid),
                ("price".to_owned(), oid::NUMERIC),
            ]
        }
    );
    let item_array_oid = oid_of(&mut conn, "item[]")?;
    assert_eq!(
        type_in_schema(&registry, schema, "_item", item_array_oid)?.kind,
        PgTypeKind::Array {
            element: item_oid,
            delimiter: b','
        }
    );
    let nothing_oid = oid_of(&mut conn, "nothing")?;
    assert_eq!(
        type_in_schema(&registry, schema, "nothing", nothing_oid)?.kind,
        PgTypeKind::Composite { fields: Vec::new() }
    );

    let stock_oid = oid_of(&mut conn, "stock")?;
    let stock_array_oid = oid_of(&mut conn, "stock[]")?;
    assert_ne!(stock_oid, Oid::new(0));
    assert_ne!(stock_array_oid, Oid::new(0));
    assert!(registry.get(stock_oid).is_none());
    assert!(registry.get(stock_array_oid).is_none());

    assert!(registry.get(oid::TEXT).is_none());
    assert!(registry.get(oid::INT4RANGE).is_none());
    Ok(())
}

#[test]
fn load_sees_types_created_later_only_after_reload() -> Result<(), Error> {
    let schema = "zero_postgres_registry_reload";
    let mut conn = conn_in_new_schema(schema)?;
    let before = conn.load_all_types()?;
    conn.query_drop("CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')")?;
    let mood_oid = oid_of(&mut conn, "mood")?;

    assert!(before.get(mood_oid).is_none());
    assert!(conn.type_registry().get(mood_oid).is_none());
    let after = load_and_set_type_registry(&mut conn)?;
    assert!(after.is_named(mood_oid, "mood"));
    assert!(conn.type_registry().is_named(mood_oid, "mood"));

    conn.query_drop("DROP TYPE mood")?;
    assert!(conn.type_registry().is_named(mood_oid, "mood"));
    assert!(conn.load_all_types()?.get(mood_oid).is_none());
    Ok(())
}

#[test]
fn load_types_follows_references_of_the_named_types() -> Result<(), Error> {
    let schema = "zero_postgres_registry_named";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE TYPE named_mood AS ENUM ('sad', 'ok', 'happy')")?;
    conn.query_drop("CREATE DOMAIN named_best_mood AS named_mood CHECK (VALUE <> 'sad')")?;
    conn.query_drop("CREATE TYPE named_unrelated AS ENUM ('a', 'b')")?;
    conn.query_drop("CREATE TYPE named_floatrange AS RANGE (subtype = float8)")?;
    conn.query_drop(
        "CREATE TYPE named_item AS (name text, feeling named_best_mood, spans named_floatrange[])",
    )?;
    conn.query_drop("CREATE TABLE named_stock (id int4)")?;

    let mood_oid = oid_of(&mut conn, "named_mood")?;
    let mood_array_oid = oid_of(&mut conn, "named_mood[]")?;
    let best_mood_oid = oid_of(&mut conn, "named_best_mood")?;
    let best_mood_array_oid = oid_of(&mut conn, "named_best_mood[]")?;
    let unrelated_oid = oid_of(&mut conn, "named_unrelated")?;
    let unrelated_array_oid = oid_of(&mut conn, "named_unrelated[]")?;
    let floatrange_oid = oid_of(&mut conn, "named_floatrange")?;
    let floatrange_array_oid = oid_of(&mut conn, "named_floatrange[]")?;
    let floatmultirange_oid = oid_of(&mut conn, "named_floatmultirange")?;
    let floatmultirange_array_oid = oid_of(&mut conn, "named_floatmultirange[]")?;
    let item_oid = oid_of(&mut conn, "named_item")?;
    let item_array_oid = oid_of(&mut conn, "named_item[]")?;
    let stock_oid = oid_of(&mut conn, "named_stock")?;
    let every_oid = [
        mood_oid,
        mood_array_oid,
        best_mood_oid,
        best_mood_array_oid,
        unrelated_oid,
        unrelated_array_oid,
        floatrange_oid,
        floatrange_array_oid,
        floatmultirange_oid,
        floatmultirange_array_oid,
        item_oid,
        item_array_oid,
        stock_oid,
    ];
    assert!(every_oid.iter().all(|oid| *oid != Oid::new(0)));

    let all = conn.load_all_types()?;
    let mut assert_loads = |names: &[&str], loaded_oids: &[Oid]| -> Result<(), Error> {
        let registry = conn.load_types(names)?;
        for oid in every_oid {
            let expected = loaded_oids.contains(&oid).then(|| all.get(oid)).flatten();
            assert_eq!(registry.get(oid), expected, "{names:?} oid {oid}");
            if expected.is_some() {
                assert_eq!(
                    registry.root_oid(oid),
                    all.root_oid(oid),
                    "{names:?} oid {oid}"
                );
            }
        }
        Ok(())
    };

    assert_loads(&[], &[])?;
    assert_loads(&["named_absent"], &[])?;
    assert_loads(&["named_stock", "int4", "text"], &[])?;
    assert_loads(&["named_mood"], &[mood_oid, mood_array_oid])?;
    assert_loads(&["_named_mood"], &[mood_oid, mood_array_oid])?;
    assert_loads(
        &["named_best_mood"],
        &[mood_oid, mood_array_oid, best_mood_oid, best_mood_array_oid],
    )?;
    let range_oids = [
        floatrange_oid,
        floatrange_array_oid,
        floatmultirange_oid,
        floatmultirange_array_oid,
    ];
    assert_loads(&["named_floatrange"], &range_oids)?;
    assert_loads(&["named_floatmultirange"], &range_oids)?;
    assert_loads(
        &["named_unrelated", "named_mood", "named_absent"],
        &[unrelated_oid, unrelated_array_oid, mood_oid, mood_array_oid],
    )?;
    assert_loads(
        &["named_item"],
        &[
            mood_oid,
            mood_array_oid,
            best_mood_oid,
            best_mood_array_oid,
            floatrange_oid,
            floatrange_array_oid,
            floatmultirange_oid,
            floatmultirange_array_oid,
            item_oid,
            item_array_oid,
        ],
    )?;

    let registry = conn.load_types(&["named_best_mood"])?;
    assert_eq!(registry.root_oid(best_mood_oid), mood_oid);
    assert_eq!(
        type_in_schema(&registry, schema, "named_best_mood", best_mood_oid)?.kind,
        PgTypeKind::Domain { base: mood_oid }
    );
    Ok(())
}

#[test]
fn enum_round_trip_with_named_types() -> Result<(), Error> {
    let schema = "zero_postgres_registry_named_enum";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE TYPE named_round_trip_mood AS ENUM ('sad', 'ok', 'happy')")?;
    let registry = Arc::new(conn.load_types(&["named_round_trip_mood"])?);
    conn.set_type_registry(registry);

    let row: Option<(NamedMood, String)> =
        conn.exec_first("SELECT $1, $1::text", (NamedMood::Happy,))?;
    assert_eq!(row, Some((NamedMood::Happy, "happy".to_owned())));

    let moods = PgArray::new(&[2], &[1], vec![NamedMood::Ok, NamedMood::Sad])?;
    let stmt = conn.prepare("SELECT $1::named_round_trip_mood[]")?;
    let row: Option<(PgArray<NamedMood>,)> = conn.exec_first(&stmt, (&moods,))?;
    assert_eq!(
        row.map(|(returned,)| returned.into_elements()),
        Some(moods.elements().to_vec())
    );
    Ok(())
}

#[test]
fn enum_round_trip_needs_the_registry() -> Result<(), Error> {
    let schema = "zero_postgres_registry_enum";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE TYPE round_trip_mood AS ENUM ('sad', 'ok', 'happy')")?;
    conn.query_drop("CREATE DOMAIN best_mood AS round_trip_mood CHECK (VALUE <> 'sad')")?;

    let without_registry: Result<Option<(Mood,)>, Error> =
        conn_in_schema(schema)?.exec_first("SELECT 'happy'::round_trip_mood", ());
    assert!(
        matches!(without_registry, Err(Error::Decode(_))),
        "{without_registry:?}"
    );
    let without_registry: Result<Option<(String,)>, Error> =
        conn_in_schema(schema)?.exec_first("SELECT 'happy'::round_trip_mood", ());
    assert!(
        matches!(without_registry, Err(Error::Decode(_))),
        "{without_registry:?}"
    );
    let text_format: Vec<(String,)> = conn.query_collect("SELECT 'happy'::round_trip_mood")?;
    assert_eq!(text_format, [("happy".to_owned(),)]);
    let without_registry: Result<Option<(Mood,)>, Error> =
        conn.exec_first("SELECT $1", (Mood::Happy,));
    assert!(matches!(without_registry, Err(Error::Encode(_))));

    load_and_set_type_registry(&mut conn)?;

    let row: Option<(Mood, Option<Mood>, String)> =
        conn.exec_first("SELECT $1, $2, $1::text", (Mood::Happy, None::<Mood>))?;
    assert_eq!(row, Some((Mood::Happy, None, "happy".to_owned())));

    let row: Option<(Mood, String)> =
        conn.exec_first("SELECT 'ok'::round_trip_mood, 'sad'::round_trip_mood", ())?;
    assert_eq!(row, Some((Mood::Ok, "sad".to_owned())));

    let rows: Vec<(Mood,)> =
        conn.query_collect("SELECT unnest(enum_range(NULL::round_trip_mood))")?;
    assert_eq!(rows, [(Mood::Sad,), (Mood::Ok,), (Mood::Happy,)]);

    let stmt = conn.prepare("SELECT $1::round_trip_mood, $2::round_trip_mood = 'ok'")?;
    let row: Option<(Mood, bool)> = conn.exec_first(&stmt, ("sad", Mood::Ok))?;
    assert_eq!(row, Some((Mood::Sad, true)));

    let stmt = conn.prepare("SELECT $1::best_mood")?;
    let row: Option<(Mood,)> = conn.exec_first(&stmt, ("happy",))?;
    assert_eq!(row, Some((Mood::Happy,)));
    let rejected: Result<Option<(Mood,)>, Error> = conn.exec_first(&stmt, ("sad",));
    assert!(matches!(rejected, Err(Error::Server(_))), "{rejected:?}");

    let stmt = conn.prepare("SELECT $1::round_trip_mood")?;
    let rejected: Result<Option<(Mood,)>, Error> = conn.exec_first(&stmt, ("joyful",));
    assert!(matches!(rejected, Err(Error::Server(_))), "{rejected:?}");

    let other_schema = "zero_postgres_registry_enum_other";
    conn.query_drop(&format!("DROP SCHEMA IF EXISTS {other_schema} CASCADE"))?;
    conn.query_drop(&format!("CREATE SCHEMA {other_schema}"))?;
    conn.query_drop(&format!(
        "CREATE TYPE {other_schema}.round_trip_mood AS ENUM ('sad', 'ok', 'happy')"
    ))?;
    load_and_set_type_registry(&mut conn)?;
    let ambiguous: Result<Option<(Mood,)>, Error> = conn.exec_first("SELECT $1", (Mood::Ok,));
    assert!(matches!(ambiguous, Err(Error::Encode(_))), "{ambiguous:?}");
    let row: Option<(Mood,)> = conn.exec_first(&stmt, (Mood::Ok,))?;
    assert_eq!(row, Some((Mood::Ok,)));
    let stmt = conn.prepare(&format!("SELECT $1::{other_schema}.round_trip_mood"))?;
    let row: Option<(Mood,)> = conn.exec_first(&stmt, (Mood::Sad,))?;
    assert_eq!(row, Some((Mood::Sad,)));
    conn.query_drop(&format!("DROP SCHEMA {other_schema} CASCADE"))?;
    Ok(())
}

#[test]
fn enum_array_round_trip() -> Result<(), Error> {
    let schema = "zero_postgres_registry_enum_array";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE TYPE element_mood AS ENUM ('sad', 'ok', 'happy')")?;
    load_and_set_type_registry(&mut conn)?;

    let stmt = conn.prepare("SELECT $1::element_mood[], array_length($1::element_mood[], 1)")?;
    let moods = PgArray::new(
        &[3],
        &[1],
        vec![Some(ElementMood::Happy), None, Some(ElementMood::Sad)],
    )?;
    let row: Option<(PgArray<Option<ElementMood>>, i32)> = conn.exec_first(&stmt, (&moods,))?;
    assert_eq!(
        row.map(|(returned, length)| (returned.into_elements(), length)),
        Some((moods.elements().to_vec(), 3))
    );

    let row: Option<(PgArray<ElementMood>,)> =
        conn.exec_first("SELECT '{}'::element_mood[]", ())?;
    assert_eq!(row.map(|(array,)| array.into_elements()), Some(Vec::new()));

    let row: Option<(PgArray<String>,)> =
        conn.exec_first("SELECT ARRAY['ok', 'sad']::element_mood[]", ())?;
    assert_eq!(
        row.map(|(array,)| array.into_elements()),
        Some(vec!["ok".to_owned(), "sad".to_owned()])
    );

    let rows: Vec<(PgArray<ElementMood>,)> =
        conn.query_collect("SELECT ARRAY['happy', 'ok']::element_mood[]")?;
    assert_eq!(
        rows.into_iter()
            .map(|(array,)| array.into_elements())
            .collect::<Vec<_>>(),
        [vec![ElementMood::Happy, ElementMood::Ok]]
    );
    Ok(())
}

#[test]
fn domain_columns_decode_as_their_base_type() -> Result<(), Error> {
    let schema = "zero_postgres_registry_domain";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE DOMAIN email AS text CHECK (VALUE LIKE '%@%')")?;
    conn.query_drop("CREATE DOMAIN positive AS int4 CHECK (VALUE > 0)")?;
    conn.query_drop("CREATE DOMAIN settings AS jsonb")?;
    conn.query_drop("CREATE TABLE account (address email, visits positive, options settings)")?;
    conn.query_drop("INSERT INTO account VALUES ('a@b.c', 7, '{\"dark\": true}')")?;

    let row: Option<(String, i32, String)> =
        conn.exec_first("SELECT address, visits, options FROM account", ())?;
    assert_eq!(
        row,
        Some(("a@b.c".to_owned(), 7, "{\"dark\": true}".to_owned()))
    );

    let stmt = conn.prepare("SELECT $1::email, $2::settings ->> 'a'")?;
    let without_registry: Result<Option<(String, String)>, Error> =
        conn.exec_first(&stmt, ("a@b.c", "{\"a\": \"b\"}"));
    assert!(matches!(without_registry, Err(Error::Encode(_))));

    load_and_set_type_registry(&mut conn)?;
    let row: Option<(String, String)> = conn.exec_first(&stmt, ("a@b.c", "{\"a\": \"b\"}"))?;
    assert_eq!(row, Some(("a@b.c".to_owned(), "b".to_owned())));
    Ok(())
}

#[test]
fn domains_inside_parameters_arrays_and_ranges_use_their_root_type() -> Result<(), Error> {
    let schema = "zero_postgres_registry_domain_root";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE DOMAIN positive AS int4 CHECK (VALUE > 0)")?;
    conn.query_drop("CREATE DOMAIN small_positive AS positive CHECK (VALUE < 100)")?;
    conn.query_drop("CREATE DOMAIN span AS int4range")?;
    conn.query_drop("CREATE DOMAIN numbers AS int4[]")?;
    conn.query_drop("CREATE TYPE element_mood AS ENUM ('sad', 'ok', 'happy')")?;
    conn.query_drop("CREATE DOMAIN best_mood AS element_mood")?;
    conn.query_drop("CREATE TYPE positiverange AS RANGE (subtype = positive)")?;
    load_and_set_type_registry(&mut conn)?;
    let array = PgArray::new(&[2], &[1], vec![Some(7), None])?;
    let range = PgRange::NonEmpty {
        lower: Bound::Included(1),
        upper: Bound::Excluded(3),
    };

    let stmt = conn.prepare("SELECT $1::small_positive, $2::span, $3::numbers, $4::best_mood")?;
    let row: Option<(i32, PgRange<i32>, PgArray<Option<i32>>, ElementMood)> =
        conn.exec_first(&stmt, (7, 1..3, &array, ElementMood::Happy))?;
    assert_eq!(row, Some((7, range, array.clone(), ElementMood::Happy)));
    let rejected = conn.exec_drop(&stmt, (100, 1..3, &array, ElementMood::Happy));
    assert!(matches!(rejected, Err(Error::Server(_))), "{rejected:?}");

    let stmt = conn.prepare("SELECT $1::small_positive[], $2::positiverange, $3::best_mood[]")?;
    let moods = PgArray::new(&[1], &[1], vec![ElementMood::Sad])?;
    let row: Option<(PgArray<Option<i32>>, PgRange<i32>, PgArray<ElementMood>)> =
        conn.exec_first(&stmt, (&array, 1..3, &moods))?;
    assert_eq!(row, Some((array.clone(), range, moods)));

    let rows: Vec<(PgArray<Option<i32>>, PgRange<i32>)> =
        conn.query_collect("SELECT '{7,NULL}'::small_positive[], '[1,3)'::positiverange")?;
    assert_eq!(rows, [(array, range)]);
    Ok(())
}

#[test]
fn copy_out_decodes_domain_oids_as_their_root_type() -> Result<(), Error> {
    let schema = "zero_postgres_registry_domain_copy";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE DOMAIN positive AS int4")?;
    conn.query_drop("CREATE DOMAIN email AS text")?;
    load_and_set_type_registry(&mut conn)?;
    let oids = [oid_of(&mut conn, "positive")?, oid_of(&mut conn, "email")?];

    let mut rows: Vec<(i32, String)> = Vec::new();
    conn.copy_out(
        "COPY (SELECT 7::positive, 'a@b.c'::email) TO STDOUT (FORMAT binary)",
        |copy| {
            copy.set_oids(&oids)?;
            while let Some(row) = copy.read_row()? {
                rows.push(row);
            }
            Ok::<_, Error>(())
        },
    )?;
    assert_eq!(rows, [(7, "a@b.c".to_owned())]);
    Ok(())
}

#[test]
fn text_like_extension_type_round_trip() -> Result<(), Error> {
    let schema = "zero_postgres_registry_citext";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE EXTENSION IF NOT EXISTS citext")?;
    conn.query_drop("CREATE DOMAIN nickname AS citext")?;

    let without_registry: Result<Option<(String,)>, Error> =
        conn_in_schema(schema)?.exec_first("SELECT 'Alice'::citext", ());
    assert!(
        matches!(without_registry, Err(Error::Decode(_))),
        "{without_registry:?}"
    );

    let registry = load_and_set_type_registry(&mut conn)?;
    let citext_oid = oid_of(&mut conn, "citext")?;
    let citext = registry
        .get(citext_oid)
        .unwrap_or_else(|| panic!("citext is not in the registry"));
    assert_eq!(citext.name, "citext");
    assert_eq!(citext.kind, PgTypeKind::Base);
    assert_eq!(citext.same_wire_format_as, Some(oid::TEXT));
    assert_eq!(registry.root_oid(citext_oid), citext_oid);
    assert_eq!(
        registry.root_oid(oid_of(&mut conn, "nickname")?),
        citext_oid
    );

    let row: Option<(String,)> = conn.exec_first("SELECT 'Alice'::citext", ())?;
    assert_eq!(row, Some(("Alice".to_owned(),)));

    let stmt = conn.prepare("SELECT $1::citext = 'ALICE', $2::nickname")?;
    let row: Option<(bool, String)> = conn.exec_first(&stmt, ("alice", "Bob"))?;
    assert_eq!(row, Some((true, "Bob".to_owned())));

    let row: Option<(PgArray<String>,)> =
        conn.exec_first("SELECT ARRAY['a', 'B']::citext[]", ())?;
    assert_eq!(
        row.map(|(array,)| array.into_elements()),
        Some(vec!["a".to_owned(), "B".to_owned()])
    );
    Ok(())
}

#[test]
fn registered_range_round_trip() -> Result<(), Error> {
    let schema = "zero_postgres_registry_range";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE TYPE floatrange AS RANGE (subtype = float8)")?;

    let without_registry: Result<Option<(PgRange<f64>,)>, Error> =
        conn_in_schema(schema)?.exec_first("SELECT '[1.5,2.5)'::floatrange", ());
    assert!(
        matches!(without_registry, Err(Error::Decode(_))),
        "{without_registry:?}"
    );

    load_and_set_type_registry(&mut conn)?;
    let float_range = PgRange::NonEmpty {
        lower: Bound::Included(1.5),
        upper: Bound::Excluded(2.5),
    };
    let row: Option<(PgRange<f64>,)> = conn.exec_first("SELECT '[1.5,2.5)'::floatrange", ())?;
    assert_eq!(row, Some((float_range,)));

    let stmt = conn.prepare("SELECT $1::floatrange, $1::floatrange @> 2.0::float8")?;
    let row: Option<(PgRange<f64>, bool)> = conn.exec_first(&stmt, (1.5..2.5,))?;
    assert_eq!(row, Some((float_range, true)));

    let row: Option<(PgRange<f64>,)> = conn.exec_first("SELECT 'empty'::floatrange", ())?;
    assert_eq!(row, Some((PgRange::Empty,)));
    Ok(())
}

#[test]
fn str_binds_to_a_domain_over_xml() -> Result<(), Error> {
    let schema = "zero_postgres_registry_xml";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE DOMAIN fragment AS xml")?;
    load_and_set_type_registry(&mut conn)?;

    let stmt = conn.prepare("SELECT $1::fragment::text")?;
    let row: Option<(String,)> = conn.exec_first(&stmt, ("<a/>",))?;
    assert_eq!(row, Some(("<a/>".to_owned(),)));
    Ok(())
}

#[test]
fn str_binds_to_a_domain_over_numeric() -> Result<(), Error> {
    let schema = "zero_postgres_registry_numeric";
    let mut conn = conn_in_new_schema(schema)?;
    conn.query_drop("CREATE DOMAIN price AS numeric(10, 2)")?;
    conn.query_drop("CREATE DOMAIN discounted_price AS price")?;
    load_and_set_type_registry(&mut conn)?;

    let stmt = conn.prepare("SELECT ($1::price + 1)::text")?;
    let row: Option<(String,)> = conn.exec_first(&stmt, ("12.50",))?;
    assert_eq!(row, Some(("13.50".to_owned(),)));

    let stmt = conn.prepare("SELECT ($1::discounted_price + 1)::text")?;
    let row: Option<(String,)> = conn.exec_first(&stmt, ("12.50",))?;
    assert_eq!(row, Some(("13.50".to_owned(),)));
    Ok(())
}
