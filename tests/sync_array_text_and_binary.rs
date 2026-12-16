#![allow(clippy::panic_in_result_fn)]

use core::fmt::Debug;
use std::env;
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

#[test]
fn text_array() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let elements = assert_text_equals_binary::<Option<String>>(
        &mut conn,
        r#"SELECT ARRAY['"', '\', '\\\', 'a"b', '"a"', 'a\', 'NULL', NULL, '', 'plain', 'a b', '{",\"}', E'\n\t"', U&'\D55C"\AE00']"#,
        14,
    )?;
    let expected = [
        Some("\""),
        Some("\\"),
        Some("\\\\\\"),
        Some("a\"b"),
        Some("\"a\""),
        Some("a\\"),
        Some("NULL"),
        None,
        Some(""),
        Some("plain"),
        Some("a b"),
        Some("{\",\\\"}"),
        Some("\n\t\""),
        Some("\u{d55c}\"\u{ae00}"),
    ];
    assert_eq!(
        elements.iter().map(Option::as_deref).collect::<Vec<_>>(),
        expected
    );

    assert_text_equals_binary::<String>(
        &mut conn,
        r#"SELECT ARRAY[['a"', 'b'], ['\', '{c}']]"#,
        4,
    )?;
    assert_text_equals_binary::<String>(
        &mut conn,
        r#"SELECT '[0:1][-3:-2]={{"a\"",b},{"\\","{c}"}}'::text[]"#,
        4,
    )?;
    assert_text_equals_binary::<String>(
        &mut conn,
        r"SELECT array_agg(repeat('\', n) || repeat('x', n) || repeat('\x', n)) FROM generate_series(0, 200) AS n",
        201,
    )?;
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
