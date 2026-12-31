#![cfg(feature = "sync")]
#![allow(clippy::panic_in_result_fn)]

use std::env;

use zero_postgres::Error;
use zero_postgres::conversion::PgArray;
use zero_postgres::sync::Conn;

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

const NUMERIC_VALUES: &str = "\
    WITH integers AS ( \
        SELECT '0' AS integer \
        UNION SELECT rpad('1', length, digit) \
        FROM generate_series(1, 13) AS length, unnest(ARRAY['0', '1', '9']) AS digit \
    ), fractions AS ( \
        SELECT '' AS fraction \
        UNION SELECT '.' || repeat('0', scale) FROM generate_series(1, 13) AS scale \
        UNION SELECT '.' || lpad('1', scale, digit) \
        FROM generate_series(1, 13) AS scale, unnest(ARRAY['0', '1', '9']) AS digit \
        UNION SELECT '.' || rpad('1', scale, digit) \
        FROM generate_series(1, 13) AS scale, unnest(ARRAY['0', '1', '9']) AS digit \
    ), numerics AS ( \
        SELECT (sign || integer || fraction)::numeric AS value \
        FROM unnest(ARRAY['', '-']) AS sign, integers, fractions \
        UNION ALL SELECT unnest(ARRAY['NaN', 'Infinity', '-Infinity', '1e131071', '-1e131071', \
            '1e-16383', '-1e-16383', '0e-16383', '10000000000000000.00000000000000001'])::numeric \
        UNION ALL SELECT 12345::numeric(5, -2) \
    )";

#[test]
fn numeric_binary_as_string_equals_server_text() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let sql = format!("{NUMERIC_VALUES} SELECT value, value::text FROM numerics");
    let rows: Vec<(String, String)> = conn.exec_collect(sql.as_str(), ())?;
    assert!(rows.len() > 1000);
    for (decoded, server_text) in &rows {
        assert_eq!(decoded, server_text);
    }
    Ok(())
}

#[test]
fn numeric_array_and_null_as_string() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let row: Option<(PgArray<Option<String>>, Option<String>)> = conn.exec_first(
        "SELECT ARRAY[1.50, NULL, 'NaN', -0.001]::numeric[], NULL::numeric",
        (),
    )?;
    let (array, null) = row.unwrap();
    assert_eq!(
        array.into_elements(),
        [Some("1.50"), None, Some("NaN"), Some("-0.001")].map(|text| text.map(str::to_owned))
    );
    assert_eq!(null, None);
    Ok(())
}
