#![cfg(all(feature = "sync", feature = "with-jiff", feature = "with-time"))]
#![allow(clippy::panic_in_result_fn)]

use core::fmt::Debug;
use std::env;
use std::time::SystemTime;

use zero_postgres::conversion::{FromWireValue, Interval, PgArray, PgRange, ToWireValue};
use zero_postgres::sync::Conn;
use zero_postgres::{ConversionReason, Error, RowDecodeError};

const LARGE_DATES: bool = time::Date::MAX.year() > 9999;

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

fn assert_server_receives_the_same_values<T>(
    conn: &mut Conn,
    sql: &str,
    array_type: &str,
) -> Result<(), Error>
where
    T: Debug + for<'a> FromWireValue<'a> + ToWireValue,
{
    let rows: Vec<(T,)> = conn.exec_collect(sql, ())?;
    assert!(!rows.is_empty(), "{sql}");
    let values = PgArray::new(
        &[rows.len()],
        &[1],
        rows.into_iter().map(|(value,)| value).collect(),
    )?;
    let received: Option<(bool,)> = conn.exec_first(
        format!("SELECT $1::{array_type}::text = ARRAY({sql})::text"),
        (&values,),
    )?;
    assert_eq!(received, Some((true,)), "{sql}");
    Ok(())
}

fn assert_converts_in_both_directions<T>(
    conn: &mut Conn,
    sql: &str,
    array_type: &str,
) -> Result<(), Error>
where
    T: Debug + PartialEq + for<'a> FromWireValue<'a> + ToWireValue,
{
    assert_text_equals_binary::<T>(conn, sql)?;
    assert_server_receives_the_same_values::<T>(conn, sql, array_type)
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

fn dates(step: u32) -> String {
    format!(
        "SELECT date '4714-11-24 BC' + day FROM generate_series(0, 5373484, {step}) AS day \
         UNION ALL SELECT date '9999-12-31'"
    )
}

const TIMES: &str = "SELECT time FROM unnest(ARRAY['00:00:00', '00:00:00.000001', '12:34:56', \
     '12:34:56.1', '12:34:56.12', '12:34:56.123', '12:34:56.1234', '12:34:56.12345', \
     '12:34:56.123456', '23:59:59.999999']::time[]) AS time";

fn timestamps() -> String {
    format!(
        "SELECT date + time FROM ({}) AS dates(date), ({TIMES}) AS times(time)",
        dates(9973)
    )
}

fn sorted_utc_offset_forms(conn: &mut Conn, sql: &str) -> Result<Vec<String>, Error> {
    let rows: Vec<(String,)> = conn.query_collect(&format!(
        "SELECT DISTINCT regexp_replace(substring(value::text FROM '[+-][0-9:]+(?: BC)?$'), \
             '[0-9]', 'N', 'g') COLLATE \"C\" \
         FROM ({sql}) AS timestamps(value) ORDER BY 1"
    ))?;
    Ok(rows.into_iter().map(|(form,)| form).collect())
}

#[test]
fn date_text_binary_and_parameter_are_equal() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_converts_in_both_directions::<time::Date>(&mut conn, &dates(97), "date[]")?;
    assert_converts_in_both_directions::<jiff::civil::Date>(&mut conn, &dates(97), "date[]")
}

#[test]
fn timestamp_text_binary_and_parameter_are_equal() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_converts_in_both_directions::<time::PrimitiveDateTime>(
        &mut conn,
        &timestamps(),
        "timestamp[]",
    )?;
    assert_converts_in_both_directions::<jiff::civil::DateTime>(
        &mut conn,
        &timestamps(),
        "timestamp[]",
    )
}

#[test]
fn timestamptz_text_binary_and_parameter_are_equal() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let sql = format!(
        "SELECT value::timestamptz FROM ({}) AS timestamps(value) \
         WHERE value BETWEEN '4713-01-01 BC' AND '9999-12-20'",
        timestamps()
    );
    let since_1700 = format!("{sql} AND value >= '1700-01-01'");
    for (time_zone, utc_offset_forms) in [
        ("UTC", &["+NN", "+NN BC"][..]),
        ("Asia/Kolkata", &["+NN:NN", "+NN:NN:NN", "+NN:NN:NN BC"]),
        ("America/New_York", &["-NN", "-NN:NN:NN", "-NN:NN:NN BC"]),
        ("100", &["+NNN", "+NNN BC"]),
        ("-100.5", &["-NNN:NN", "-NNN:NN BC"]),
        ("America/St_Johns", &["-NN:NN", "-NN:NN:NN", "-NN:NN:NN BC"]),
    ] {
        conn.query_drop(&format!("SET TimeZone = '{time_zone}'"))?;
        assert_eq!(sorted_utc_offset_forms(&mut conn, &sql)?, utc_offset_forms);
        assert_converts_in_both_directions::<time::OffsetDateTime>(
            &mut conn,
            &sql,
            "timestamptz[]",
        )?;
        assert_converts_in_both_directions::<jiff::Timestamp>(&mut conn, &sql, "timestamptz[]")?;
        assert_converts_in_both_directions::<SystemTime>(&mut conn, &since_1700, "timestamptz[]")?;
    }
    Ok(())
}

#[test]
fn time_text_binary_and_parameter_are_equal() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_converts_in_both_directions::<time::Time>(&mut conn, TIMES, "time[]")?;
    assert_converts_in_both_directions::<jiff::civil::Time>(&mut conn, TIMES, "time[]")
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
fn interval_binary_and_parameter_are_equal() -> Result<(), Error> {
    let mut conn = get_conn()?;
    assert_server_receives_the_same_values::<Interval>(
        &mut conn,
        "SELECT interval FROM unnest(ARRAY['00:00:00', '1 year 2 mons 3 days 04:05:06.789', \
         '-1 years -2 mons +3 days -04:05:06.000001', '1 mon -1 days', \
         '178956970 years 7 mons 2147483647 days 2562047788:00:54.775806', \
         '-178956970 years -8 mons -2147483648 days']::interval[]) AS interval",
        "interval[]",
    )
}

#[test]
fn out_of_range_text_and_binary() -> Result<(), Error> {
    let mut conn = get_conn()?;
    for value in ["infinity", "-infinity", "10000-01-01", "5874897-12-31"] {
        let sql = format!("SELECT date '{value}'");
        if LARGE_DATES && value == "10000-01-01" {
            assert_converts_in_both_directions::<time::Date>(&mut conn, &sql, "date[]")?;
        } else {
            assert_out_of_range::<time::Date>(conn.query_first(&sql), &sql);
            assert_out_of_range::<time::Date>(conn.exec_first(&sql, ()), &sql);
        }
        assert_out_of_range::<jiff::civil::Date>(conn.query_first(&sql), &sql);
        assert_out_of_range::<jiff::civil::Date>(conn.exec_first(&sql, ()), &sql);
    }
    for value in ["infinity", "-infinity", "294276-12-31 23:59:59.999999"] {
        let sql = format!("SELECT timestamp '{value}'");
        if LARGE_DATES && !value.ends_with("infinity") {
            assert_converts_in_both_directions::<time::PrimitiveDateTime>(
                &mut conn,
                &sql,
                "timestamp[]",
            )?;
        } else {
            assert_out_of_range::<time::PrimitiveDateTime>(conn.query_first(&sql), &sql);
            assert_out_of_range::<time::PrimitiveDateTime>(conn.exec_first(&sql, ()), &sql);
        }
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

#[test]
fn server_rejects_parameters_before_4714_bc() -> Result<(), Error> {
    fn assert_rejected<T: ToWireValue>(conn: &mut Conn, sql: &str, value: &T) {
        let result: Result<Option<(String,)>, Error> = conn.exec_first(sql, (value,));
        assert!(result.is_err(), "{sql}: {result:?}");
    }

    let mut conn = get_conn()?;
    assert_rejected(&mut conn, "SELECT $1::date::text", &time::Date::MIN);
    assert_rejected(&mut conn, "SELECT $1::date::text", &jiff::civil::Date::MIN);
    let timestamp = "SELECT $1::timestamp::text";
    assert_rejected(&mut conn, timestamp, &time::PrimitiveDateTime::MIN);
    assert_rejected(&mut conn, timestamp, &jiff::civil::DateTime::MIN);
    let timestamptz = "SELECT $1::timestamptz::text";
    assert_rejected(
        &mut conn,
        timestamptz,
        &time::PrimitiveDateTime::MIN.assume_utc(),
    );
    assert_rejected(&mut conn, timestamptz, &jiff::Timestamp::MIN);
    Ok(())
}
