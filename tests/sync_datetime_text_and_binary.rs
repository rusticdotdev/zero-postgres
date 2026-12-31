#![cfg(all(feature = "sync", feature = "with-jiff", feature = "with-time"))]
#![allow(clippy::panic_in_result_fn)]

use core::fmt::Debug;
use std::env;

use zero_postgres::conversion::{FromWireValue, PgArray, PgRange};
use zero_postgres::sync::Conn;
use zero_postgres::{ConversionReason, Error, RowDecodeError};

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

fn assert_text_equals_binary<T>(conn: &mut Conn, sql: &str) -> Result<(), Error>
where
    T: Debug + PartialEq + for<'a> FromWireValue<'a>,
{
    let text: Vec<(T,)> = conn.query_collect(sql)?;
    let binary: Vec<(T,)> = conn.exec_collect(sql, ())?;
    assert!(!text.is_empty(), "{sql}");
    assert_eq!(text, binary, "{sql}");
    Ok(())
}

fn assert_out_of_range<T: Debug>(result: Result<Option<(T,)>, Error>, sql: &str) {
    assert!(
        matches!(
            &result,
            Err(Error::Decode(RowDecodeError::Column { source, .. }))
                if matches!(source.reason, ConversionReason::OutOfRange(_))
        ),
        "{sql}: {result:?}"
    );
}

const DATES: &str = "SELECT date '4714-11-24 BC' + day \
     FROM generate_series(0, 5373484, 997) AS day \
     UNION ALL SELECT date '0005-02-29 BC' + day FROM generate_series(-800, 2000) AS day \
     UNION ALL SELECT date '9999-12-31'";

const TIMESTAMPS: &str = "SELECT timestamp '4714-11-24 00:00:00 BC' \
         + day * interval '1 day' + day * interval '12345.678901 seconds' \
     FROM generate_series(0, 4600000, 997) AS day \
     UNION ALL SELECT timestamp '0001-12-31 23:59:58 BC' + step * interval '0.25 seconds' \
     FROM generate_series(0, 12) AS step";

const TIMES: &str = "SELECT time '00:00:00' + step * interval '0.864001 seconds' \
     FROM generate_series(0, 99999, 7) AS step \
     UNION ALL SELECT time '23:59:59.999999'";

#[test]
fn date_text_equals_binary() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_text_equals_binary::<time::Date>(&mut conn, DATES)?;
    assert_text_equals_binary::<jiff::civil::Date>(&mut conn, DATES)
}

#[test]
fn timestamp_text_equals_binary() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_text_equals_binary::<time::PrimitiveDateTime>(&mut conn, TIMESTAMPS)?;
    assert_text_equals_binary::<jiff::civil::DateTime>(&mut conn, TIMESTAMPS)
}

#[test]
fn time_text_equals_binary() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_text_equals_binary::<time::Time>(&mut conn, TIMES)?;
    assert_text_equals_binary::<jiff::civil::Time>(&mut conn, TIMES)
}

#[test]
fn bc_array_and_range_text_equals_binary() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let dates = "SELECT ARRAY[date '0044-03-15 BC', date '2024-01-15']";
    assert_text_equals_binary::<PgArray<time::Date>>(&mut conn, dates)?;
    assert_text_equals_binary::<PgArray<jiff::civil::Date>>(&mut conn, dates)?;
    let date_range = "SELECT daterange('0044-03-15 BC', '2024-01-15')";
    assert_text_equals_binary::<PgRange<time::Date>>(&mut conn, date_range)?;
    assert_text_equals_binary::<PgRange<jiff::civil::Date>>(&mut conn, date_range)?;
    let timestamp_range = "SELECT tsrange('0044-03-15 12:00:00 BC', '2024-01-15 10:30:45.5')";
    assert_text_equals_binary::<PgRange<time::PrimitiveDateTime>>(&mut conn, timestamp_range)?;
    assert_text_equals_binary::<PgRange<jiff::civil::DateTime>>(&mut conn, timestamp_range)
}

#[test]
fn out_of_range_text_and_binary() -> Result<(), Error> {
    let mut conn = get_conn()?;
    for value in ["infinity", "-infinity", "10000-01-01", "5874897-12-31"] {
        let sql = format!("SELECT date '{value}'");
        assert_out_of_range::<time::Date>(conn.query_first(&sql), &sql);
        assert_out_of_range::<time::Date>(conn.exec_first(&sql, ()), &sql);
        assert_out_of_range::<jiff::civil::Date>(conn.query_first(&sql), &sql);
        assert_out_of_range::<jiff::civil::Date>(conn.exec_first(&sql, ()), &sql);
    }
    for value in ["infinity", "-infinity", "294276-12-31 23:59:59.999999"] {
        let sql = format!("SELECT timestamp '{value}'");
        assert_out_of_range::<time::PrimitiveDateTime>(conn.query_first(&sql), &sql);
        assert_out_of_range::<time::PrimitiveDateTime>(conn.exec_first(&sql, ()), &sql);
        assert_out_of_range::<jiff::civil::DateTime>(conn.query_first(&sql), &sql);
        assert_out_of_range::<jiff::civil::DateTime>(conn.exec_first(&sql, ()), &sql);
    }
    let sql = "SELECT time '24:00:00'";
    assert_out_of_range::<time::Time>(conn.query_first(sql), sql);
    assert_out_of_range::<time::Time>(conn.exec_first(sql, ()), sql);
    assert_out_of_range::<jiff::civil::Time>(conn.query_first(sql), sql);
    assert_out_of_range::<jiff::civil::Time>(conn.exec_first(sql, ()), sql);
    Ok(())
}
