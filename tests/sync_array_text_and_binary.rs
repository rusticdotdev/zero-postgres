#![allow(clippy::panic_in_result_fn)]

use core::fmt::Debug;
use std::env;
use std::sync::Arc;
use std::time::SystemTime;

use zero_postgres::Error;
use zero_postgres::conversion::{FromWireValue, PgArray, PgRange};
use zero_postgres::sync::Conn;

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

fn assert_text_equals_binary<T>(
    conn: &mut Conn,
    sql: &str,
    element_count: usize,
) -> Result<Vec<T>, Error>
where
    T: Debug + PartialEq + for<'a> FromWireValue<'a>,
{
    let text: Option<(PgArray<T>,)> = conn.query_first(sql)?;
    let binary: Option<(PgArray<T>,)> = conn.exec_first(sql, ())?;
    assert_eq!(text, binary, "{sql}");
    let elements = text.map_or_else(Vec::new, |(array,)| array.into_elements());
    assert_eq!(elements.len(), element_count, "{sql}");
    Ok(elements)
}

const ELEMENT_COUNT: usize = 1 + 11 + 11 * 11 + 11 * 11 * 11 + 127 * 3 + 200 * 2 + 11;

const ELEMENTS_OF_EVERY_FORM: &str = r#"WITH alphabet(character) AS (
    SELECT unnest(ARRAY[',', ';', ':', '{', '}', '"', '\', ' ', 'a', '[', U&'\D55C'])
), elements(element) AS (
    SELECT ''
    UNION ALL SELECT character FROM alphabet
    UNION ALL SELECT a.character || b.character FROM alphabet a, alphabet b
    UNION ALL SELECT a.character || b.character || c.character
        FROM alphabet a, alphabet b, alphabet c
    UNION ALL SELECT format(pattern, chr(code))
        FROM generate_series(1, 127) AS code, unnest(ARRAY['%s', 'a%s', '%sa']) AS pattern
    UNION ALL SELECT repeat('\', n) || repeat('x', n) || repeat('\x', n)
        FROM generate_series(1, 200) AS n
    UNION ALL SELECT repeat('x', n) FROM generate_series(1, 200) AS n
    UNION ALL SELECT unnest(ARRAY[NULL, 'NULL', 'null', 'nULL', 'nul', 'nulls', ' NULL',
        '"NULL"', U&'\0085', U&'\00A0', U&'\3000'])
)"#;

#[test]
fn text_array() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_text_equals_binary::<Option<String>>(
        &mut conn,
        &format!("{ELEMENTS_OF_EVERY_FORM} SELECT array_agg(element) FROM elements"),
        ELEMENT_COUNT,
    )?;
    let sql = format!("{ELEMENTS_OF_EVERY_FORM} SELECT ARRAY[element] FROM elements");
    let text: Vec<(PgArray<Option<String>>,)> = conn.query_collect(&sql)?;
    let binary: Vec<(PgArray<Option<String>>,)> = conn.exec_collect(sql, ())?;
    assert_eq!(text, binary);
    assert_eq!(text.len(), ELEMENT_COUNT);
    Ok(())
}

#[test]
fn array_shapes_and_bounds() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let mut arrays = vec!["('{}'::text[])".to_owned()];
    for ndim in 1..=6_u32 {
        for shape in 0..3_i32.pow(ndim) {
            let axis_lengths: Vec<i32> = (0..ndim)
                .map(|axis| 1 + shape / 3_i32.pow(axis) % 3)
                .collect();
            for start_index in [i32::MIN, -1, 0, 1, 2, i32::MAX - 3] {
                let varied_axis = shape.cast_unsigned() % ndim;
                let start_indices: Vec<i32> = (0..ndim)
                    .map(|axis| if axis == varied_axis { start_index } else { 1 })
                    .collect();
                arrays.push(format!(
                    "(array_fill('a b'::text, ARRAY{axis_lengths:?}, ARRAY{start_indices:?}))"
                ));
            }
        }
    }
    for values in arrays.chunks(1000) {
        let sql = format!("VALUES {}", values.join(","));
        let text: Vec<(PgArray<String>,)> = conn.query_collect(&sql)?;
        let binary: Vec<(PgArray<String>,)> = conn.exec_collect(sql, ())?;
        assert_eq!(text, binary);
        assert_eq!(text.len(), values.len());
    }
    Ok(())
}

#[test]
fn array_of_type_with_other_delimiter() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let schema = "zero_postgres_array_delimiter";
    conn.query_drop(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))?;
    conn.query_drop(&format!("CREATE SCHEMA {schema}"))?;
    conn.query_drop(&format!("SET search_path = {schema}"))?;
    for (name, delimiter) in [("semicolon_text", ';'), ("colon_text", ':')] {
        for sql in [
            format!("CREATE TYPE {name}"),
            format!(
                "CREATE FUNCTION {name}_in(cstring) RETURNS {name} LANGUAGE internal IMMUTABLE STRICT AS 'textin'"
            ),
            format!(
                "CREATE FUNCTION {name}_out({name}) RETURNS cstring LANGUAGE internal IMMUTABLE STRICT AS 'textout'"
            ),
            format!(
                "CREATE FUNCTION {name}_recv(internal) RETURNS {name} LANGUAGE internal IMMUTABLE STRICT AS 'textrecv'"
            ),
            format!(
                "CREATE FUNCTION {name}_send({name}) RETURNS bytea LANGUAGE internal IMMUTABLE STRICT AS 'textsend'"
            ),
            format!(
                "CREATE TYPE {name} (INPUT = {name}_in, OUTPUT = {name}_out, RECEIVE = {name}_recv, SEND = {name}_send, LIKE = text, DELIMITER = '{delimiter}')"
            ),
            format!("CREATE DOMAIN {name}_domain AS {name}"),
        ] {
            conn.query_drop(&sql)?;
        }
    }
    let registry = conn.load_types(&["semicolon_text_domain", "colon_text_domain"])?;
    conn.set_type_registry(Arc::new(registry));
    for name in [
        "semicolon_text",
        "semicolon_text_domain",
        "colon_text",
        "colon_text_domain",
    ] {
        assert_text_equals_binary::<Option<String>>(
            &mut conn,
            &format!(
                "{ELEMENTS_OF_EVERY_FORM} SELECT array_agg(element::{schema}.{name}) FROM elements"
            ),
            ELEMENT_COUNT,
        )?;
    }
    conn.query_drop(&format!("DROP SCHEMA {schema} CASCADE"))?;
    Ok(())
}

#[test]
fn jsonb_array() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let elements = assert_text_equals_binary::<Option<String>>(
        &mut conn,
        r#"SELECT ARRAY['{"a": 1}', '"text"', '[1, "b", {"c": "d\"e\\f"}]', '1', 'null', NULL, '{}']::jsonb[]"#,
        7,
    )?;
    assert_eq!(
        elements.iter().map(Option::as_deref).collect::<Vec<_>>(),
        [
            Some(r#"{"a": 1}"#),
            Some(r#""text""#),
            Some(r#"[1, "b", {"c": "d\"e\\f"}]"#),
            Some("1"),
            Some("null"),
            None,
            Some("{}"),
        ]
    );
    Ok(())
}

#[test]
fn bytea_array() -> Result<(), Error> {
    let mut conn = get_conn()?;
    for bytea_output in ["hex", "escape"] {
        conn.query_drop(&format!("SET bytea_output = {bytea_output}"))?;
        let elements = assert_text_equals_binary::<Vec<u8>>(
            &mut conn,
            r"SELECT ARRAY['\x', '\x00ff', '\x225c', '\x616263']::bytea[]",
            4,
        )?;
        assert_eq!(
            elements,
            [vec![], vec![0x00, 0xff], vec![b'"', b'\\'], b"abc".to_vec()]
        );
    }
    Ok(())
}

#[cfg(feature = "with-jiff")]
#[test]
fn tsrange_array() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let elements = assert_text_equals_binary::<Option<PgRange<jiff::civil::DateTime>>>(
        &mut conn,
        "SELECT ARRAY[
            tsrange('2024-01-01 01:02:03.456789', '2024-02-01', '[)'),
            tsrange('2024-01-01', '2024-02-01', '(]'),
            tsrange(NULL, '2024-02-01'),
            tsrange('2024-01-01', NULL),
            tsrange(NULL, NULL),
            'empty',
            NULL
        ]",
        7,
    )?;
    assert!(matches!(
        elements.first(),
        Some(Some(PgRange::NonEmpty { .. }))
    ));
    Ok(())
}

#[cfg(feature = "with-time")]
#[test]
fn tsrange_array_of_time_crate() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_text_equals_binary::<PgRange<time::PrimitiveDateTime>>(
        &mut conn,
        "SELECT ARRAY[tsrange('2024-01-01 01:02:03.456789', '2024-02-01'), tsrange(NULL, '2024-02-01', '[]')]",
        2,
    )?;
    Ok(())
}

#[test]
fn tstzrange_array() -> Result<(), Error> {
    let mut conn = get_conn()?;
    for time_zone in ["UTC", "Asia/Seoul", "America/New_York"] {
        conn.query_drop(&format!("SET TimeZone = '{time_zone}'"))?;
        let elements = assert_text_equals_binary::<Option<PgRange<SystemTime>>>(
            &mut conn,
            "SELECT ARRAY[
                tstzrange('2024-01-01 01:02:03.456789+00', '2024-02-01 00:00:00+00', '[)'),
                tstzrange('2024-01-01 00:00:00+00', '2024-02-01 00:00:00+00', '(]'),
                tstzrange(NULL, '2024-02-01 00:00:00+00'),
                tstzrange('2024-01-01 00:00:00+00', NULL),
                tstzrange(NULL, NULL),
                'empty',
                NULL
            ]",
            7,
        )?;
        assert!(matches!(
            elements.first(),
            Some(Some(PgRange::NonEmpty { .. }))
        ));
    }
    Ok(())
}
