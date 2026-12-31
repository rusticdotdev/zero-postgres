#![cfg(all(feature = "sync", feature = "with-rust-decimal"))]
#![allow(clippy::panic_in_result_fn)]

use std::env;

use rust_decimal::Decimal;
use zero_postgres::sync::Conn;
use zero_postgres::{ConversionReason, Error, RowDecodeError};

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

const REPRESENTABLE: &str = "\
    WITH literals AS ( \
        SELECT (sign || rpad('1', integer_length, digit) \
            || CASE scale WHEN 0 THEN '' ELSE '.' || lpad('1', scale, digit) END)::numeric AS value \
        FROM unnest(ARRAY['', '-']) AS sign, unnest(ARRAY['0', '9', '1']) AS digit, \
            generate_series(1, 14) AS integer_length, generate_series(0, 14) AS scale \
        UNION ALL SELECT ('0.' || lpad(tail, scale, '0'))::numeric \
        FROM unnest(ARRAY['0', '1', '10']) AS tail, generate_series(2, 28) AS scale \
        UNION ALL SELECT unnest(ARRAY[0, 79228162514264337593543950335, -79228162514264337593543950335, \
            7.9228162514264337593543950335, 79200000000::numeric(38,18), 1.5::numeric(10,2), \
            12345::numeric(5,-2), 1.50 * 2.00, 1.0 / 3, sqrt(2.0), round(2.50, 1), trunc(-0.9), \
            1e20, 1.5e-10, -0.0]) \
    ) SELECT value, value::text FROM literals";

const PRECISION_LOSS: [&str; 7] = [
    "79228162514264337593543950336",
    "-79228162514264337593543950336",
    "79228162514264337593543950335.0",
    "1e131071",
    "100000000000::numeric(38,18)",
    "0::numeric(38,29)",
    "1::numeric(38,18) * 1::numeric(38,18)",
];

const OUT_OF_RANGE: [&str; 3] = [
    "'NaN'::numeric",
    "'Infinity'::numeric",
    "'-Infinity'::numeric",
];

fn assert_text_and_binary_fail(
    conn: &mut Conn,
    value: &str,
    is_expected: fn(&ConversionReason) -> bool,
) {
    let sql = format!("SELECT {value}");
    let text: Result<Option<(Decimal,)>, Error> = conn.query_first(&sql);
    let binary: Result<Option<(Decimal,)>, Error> = conn.exec_first(sql.as_str(), ());
    for result in [text, binary] {
        assert!(
            matches!(
                &result,
                Err(Error::Decode(RowDecodeError::Column { source, .. }))
                    if is_expected(&source.reason)
            ),
            "{sql}: {result:?}"
        );
    }
}

#[test]
fn decimal_text_and_binary_equal_server_text() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let text: Vec<(Decimal, String)> = conn.query_collect(REPRESENTABLE)?;
    let binary: Vec<(Decimal, String)> = conn.exec_collect(REPRESENTABLE, ())?;
    assert_eq!(text.len(), 1356);
    assert_eq!(binary.len(), text.len());
    for (decimal, server_text) in text.iter().chain(&binary) {
        assert_eq!(decimal.to_string(), *server_text);
    }
    Ok(())
}

#[test]
fn decimal_text_and_binary_reject_unrepresentable_values() -> Result<(), Error> {
    let mut conn = get_conn()?;
    for value in PRECISION_LOSS {
        assert_text_and_binary_fail(&mut conn, value, |reason| {
            matches!(reason, ConversionReason::PrecisionLoss(_))
        });
    }
    for value in OUT_OF_RANGE {
        assert_text_and_binary_fail(&mut conn, value, |reason| {
            matches!(reason, ConversionReason::OutOfRange(_))
        });
    }
    Ok(())
}
