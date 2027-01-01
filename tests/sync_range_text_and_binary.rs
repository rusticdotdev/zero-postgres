#![cfg(feature = "sync")]
#![allow(clippy::panic_in_result_fn)]

use core::fmt::Debug;
use std::env;
use std::sync::Arc;

use zero_postgres::Error;
use zero_postgres::conversion::{FromWireValue, PgArray, PgRange};
use zero_postgres::sync::Conn;

fn conn_with_range_types(schema: &str) -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    let mut conn = Conn::new(db_url.as_str())?;
    for sql in [
        format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
        format!("CREATE SCHEMA {schema}"),
        format!("SET search_path = {schema}"),
        "CREATE TYPE range_of_text AS RANGE (subtype = text, collation = \"C\")".to_owned(),
        "CREATE TYPE range_of_range AS RANGE (subtype = range_of_text)".to_owned(),
        "CREATE TYPE range_of_array AS RANGE (subtype = text[], collation = \"C\")".to_owned(),
    ] {
        conn.query_drop(&sql)?;
    }
    let registry = conn.load_types(&["range_of_range", "range_of_array"])?;
    conn.set_type_registry(Arc::new(registry));
    Ok(conn)
}

fn assert_text_equals_binary<T>(
    conn: &mut Conn,
    sql: &str,
    row_count: usize,
) -> Result<Vec<T>, Error>
where
    T: Debug + PartialEq + for<'a> FromWireValue<'a>,
{
    let text: Vec<(T,)> = conn.query_collect(sql)?;
    let binary: Vec<(T,)> = conn.exec_collect(sql, ())?;
    assert_eq!(text, binary, "{sql}");
    assert_eq!(text.len(), row_count, "{sql}");
    Ok(text.into_iter().map(|(value,)| value).collect())
}

const VALUE_COUNT: usize = 1 + 10 + 10 * 10 + 10 * 10 * 10 + 127 * 3 + 100 * 2 + 9;

const RANGE_COUNT: usize = VALUE_COUNT * 9;

const RANGES_OF_EVERY_FORM: &str = r#"WITH alphabet(character) AS (
    SELECT unnest(ARRAY[',', '"', '\', '(', ')', '[', ']', ' ', 'a', U&'\D55C'])
), values(value) AS (
    SELECT ''
    UNION ALL SELECT character FROM alphabet
    UNION ALL SELECT a.character || b.character FROM alphabet a, alphabet b
    UNION ALL SELECT a.character || b.character || c.character
        FROM alphabet a, alphabet b, alphabet c
    UNION ALL SELECT format(pattern, chr(code))
        FROM generate_series(1, 127) AS code, unnest(ARRAY['%s', 'a%s', '%sa']) AS pattern
    UNION ALL SELECT repeat('\', n) || repeat('x', n) || repeat('"x', n)
        FROM generate_series(1, 100) AS n
    UNION ALL SELECT repeat('x', n) FROM generate_series(1, 100) AS n
    UNION ALL SELECT unnest(ARRAY['empty', 'null', 'NULL', '{', '}', U&'\00E0', U&'\0085',
        U&'\00A0', U&'\3000'])
), ranges(range) AS (
    SELECT range_of_text(value, value || '"\', bounds)
        FROM values, unnest(ARRAY['[)', '[]', '(]', '()']) AS bounds
    UNION ALL SELECT range_of_text(value, NULL, bounds)
        FROM values, unnest(ARRAY['[]', '()']) AS bounds
    UNION ALL SELECT range_of_text(NULL, value, bounds)
        FROM values, unnest(ARRAY['[]', '()']) AS bounds
    UNION ALL SELECT range_of_text(value, value, '[)') FROM values
)"#;

#[test]
fn range_of_text() -> Result<(), Error> {
    let mut conn = conn_with_range_types("zero_postgres_range_of_text")?;
    let ranges = assert_text_equals_binary::<PgRange<String>>(
        &mut conn,
        &format!("{RANGES_OF_EVERY_FORM} SELECT range FROM ranges"),
        RANGE_COUNT,
    )?;
    let empty_count = ranges
        .iter()
        .filter(|range| matches!(range, PgRange::Empty))
        .count();
    assert_eq!(empty_count, VALUE_COUNT);
    assert_text_equals_binary::<PgArray<PgRange<String>>>(
        &mut conn,
        &format!("{RANGES_OF_EVERY_FORM} SELECT array_agg(range) FROM ranges"),
        1,
    )?;
    conn.query_drop("DROP SCHEMA zero_postgres_range_of_text CASCADE")?;
    Ok(())
}

#[test]
fn range_of_nested_types() -> Result<(), Error> {
    let mut conn = conn_with_range_types("zero_postgres_range_of_nested_types")?;
    assert_text_equals_binary::<PgRange<PgRange<String>>>(
        &mut conn,
        &format!(
            "{RANGES_OF_EVERY_FORM} \
             SELECT range_of_range(range, NULL, '[]') FROM ranges \
             UNION ALL SELECT range_of_range(NULL, range, '[]') FROM ranges"
        ),
        RANGE_COUNT * 2,
    )?;
    assert_text_equals_binary::<PgRange<PgArray<Option<String>>>>(
        &mut conn,
        &format!(
            "{RANGES_OF_EVERY_FORM} \
             SELECT range_of_array(ARRAY[value], ARRAY[value, NULL, value]) FROM values"
        ),
        VALUE_COUNT,
    )?;
    conn.query_drop("DROP SCHEMA zero_postgres_range_of_nested_types CASCADE")?;
    Ok(())
}

#[test]
fn range_of_integers() -> Result<(), Error> {
    let mut conn = conn_with_range_types("zero_postgres_range_of_integers")?;
    let bounds = "unnest(ARRAY['[)', '[]', '(]', '()']) AS bounds";
    assert_text_equals_binary::<PgRange<i32>>(
        &mut conn,
        &format!(
            "SELECT int4range(lower, upper, bounds) FROM {bounds}, \
             unnest(ARRAY[NULL, -2147483648, -1, 0]::int4[]) AS lower, \
             unnest(ARRAY[NULL, 0, 1, 2147483646]::int4[]) AS upper"
        ),
        64,
    )?;
    assert_text_equals_binary::<PgRange<i64>>(
        &mut conn,
        &format!(
            "SELECT int8range(lower, upper, bounds) FROM {bounds}, \
             unnest(ARRAY[NULL, -9223372036854775808, -1, 0]::int8[]) AS lower, \
             unnest(ARRAY[NULL, 0, 1, 9223372036854775806]::int8[]) AS upper"
        ),
        64,
    )?;
    conn.query_drop("DROP SCHEMA zero_postgres_range_of_integers CASCADE")?;
    Ok(())
}
