#![cfg(all(feature = "sync", feature = "with-jiff", feature = "with-time"))]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::civil::{DateTime, date};
use jiff::{Timestamp, ZonedDateTime};
use zero_postgres::conversion::PgArray;
use zero_postgres::protocol::types::{Oid, oid};
use zero_postgres::sync::Conn;
use zero_postgres::{ConversionReason, Error, ParamsEncodeError, RowDecodeError};

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

// ─── Session ────────────────────────────────────────────────────────────────

const SESSION_TIME_ZONES: [&str; 3] = ["Asia/Seoul", "America/New_York", "Australia/Lord_Howe"];

fn sql_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn set_time_zone(conn: &mut Conn, time_zone: &str) -> Result<(), Error> {
    conn.query_drop(&format!("SET TimeZone = {}", sql_literal(time_zone)))?;
    let row: Option<(String,)> = conn.query_first("SHOW TimeZone")?;
    assert_eq!(row, Some((time_zone.to_string(),)));
    assert_eq!(conn.server_params().time_zone.as_deref(), Some(time_zone));
    Ok(())
}

fn get_conn_in(time_zone: &str) -> Result<Conn, Error> {
    let mut conn = get_conn()?;
    set_time_zone(&mut conn, time_zone)?;
    Ok(conn)
}

fn assert_conn_usable(conn: &mut Conn) -> Result<(), Error> {
    let row: Option<(i32,)> = conn.exec_first("SELECT $1::int4 + 1", (41_i32,))?;
    assert_eq!(row, Some((42,)), "connection unusable after an error");
    let row: Option<(String,)> = conn.query_first("SELECT 'ok'")?;
    assert_eq!(
        row,
        Some(("ok".to_string(),)),
        "connection unusable after an error"
    );
    Ok(())
}

fn assert_encode_type_mismatch<Rejecting, T: std::fmt::Debug>(
    conn: &mut Conn,
    result: Result<T, Error>,
    index: usize,
    target_oid: Oid,
) -> Result<(), Error> {
    assert!(
        matches!(
            &result,
            Err(Error::Encode(ParamsEncodeError::Parameter { index: error_index, source }))
                if *error_index == index
                    && matches!(source.reason, ConversionReason::TypeMismatch("type mismatch"))
                    && source.target_oid == target_oid
                    && source.rust_type == std::any::type_name::<Rejecting>()
        ),
        "{result:?}"
    );
    assert!(!conn.is_broken());
    assert_conn_usable(conn)
}

fn assert_decode_type_mismatch<Rejecting, T: std::fmt::Debug>(
    conn: &mut Conn,
    result: Result<T, Error>,
    index: usize,
    oid: Oid,
) -> Result<(), Error> {
    assert!(
        matches!(
            &result,
            Err(Error::Decode(RowDecodeError::Column { index: error_index, source }))
                if *error_index == index
                    && matches!(source.reason, ConversionReason::TypeMismatch("type mismatch"))
                    && source.oid == oid
                    && source.rust_type == std::any::type_name::<Rejecting>()
        ),
        "{result:?}"
    );
    assert!(!conn.is_broken());
    assert_conn_usable(conn)
}

// ─── Values ─────────────────────────────────────────────────────────────────

fn civil_datetimes() -> Vec<DateTime> {
    vec![
        date(2024, 1, 15).at(10, 30, 45, 0),
        date(2024, 7, 15).at(23, 59, 59, 999_999_000),
        date(2000, 1, 1).at(0, 0, 0, 0),
        date(1999, 12, 31).at(23, 59, 59, 999_999_000),
        date(1969, 7, 20).at(20, 17, 40, 1_000),
        date(1900, 1, 1).at(0, 0, 0, 0),
        date(1908, 4, 1).at(0, 15, 0, 0),
        date(1988, 5, 8).at(2, 30, 0, 0),
        date(1988, 10, 9).at(2, 30, 0, 0),
        date(2024, 3, 10).at(2, 30, 0, 0),
        date(2024, 11, 3).at(1, 30, 0, 0),
        date(2024, 4, 7).at(1, 45, 0, 0),
        date(2024, 10, 6).at(2, 15, 0, 0),
        date(1, 1, 1).at(0, 0, 0, 0),
        date(9999, 12, 30).at(21, 59, 59, 999_999_000),
    ]
}

fn utc_timestamp(datetime: DateTime) -> Timestamp {
    datetime
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn primitive_datetime(datetime: DateTime) -> time::PrimitiveDateTime {
    let date = time::Date::from_calendar_date(
        i32::from(datetime.year()),
        time::Month::try_from(datetime.month() as u8).unwrap(),
        datetime.day() as u8,
    )
    .unwrap();
    let time = time::Time::from_hms_nano(
        datetime.hour() as u8,
        datetime.minute() as u8,
        datetime.second() as u8,
        datetime.subsec_nanosecond() as u32,
    )
    .unwrap();
    time::PrimitiveDateTime::new(date, time)
}

fn offset_datetime(timestamp: Timestamp) -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp_nanos(timestamp.as_nanosecond()).unwrap()
}

fn system_time(timestamp: Timestamp) -> Option<SystemTime> {
    let since_epoch = timestamp.as_duration();
    let magnitude = Duration::new(
        since_epoch.as_secs().unsigned_abs(),
        since_epoch.subsec_nanos().unsigned_abs(),
    );
    let system_time = match since_epoch.is_negative() {
        true => UNIX_EPOCH.checked_sub(magnitude),
        false => UNIX_EPOCH.checked_add(magnitude),
    };
    assert!(system_time.is_some() || cfg!(windows), "{timestamp}");
    system_time
}

// ─── Prepared Statement Encode ──────────────────────────────────────────────

#[test]
fn prepared_timestamptz_parameter_rejects_civil_datetime() -> Result<(), Error> {
    for time_zone in SESSION_TIME_ZONES {
        let mut conn = get_conn_in(time_zone)?;
        let stmt = conn.prepare("SELECT ($1::timestamptz)::text")?;
        assert_eq!(stmt.param_oids, [oid::TIMESTAMPTZ]);
        for datetime in civil_datetimes() {
            let result = conn.exec_first::<(String,), _, _>(&stmt, (datetime,));
            assert_encode_type_mismatch::<DateTime, _>(&mut conn, result, 0, oid::TIMESTAMPTZ)?;
            let result = conn.exec_first::<(String,), _, _>(&stmt, (Some(datetime),));
            assert_encode_type_mismatch::<DateTime, _>(&mut conn, result, 0, oid::TIMESTAMPTZ)?;
            let result = conn.exec_drop(&stmt, (primitive_datetime(datetime),));
            assert_encode_type_mismatch::<time::PrimitiveDateTime, _>(
                &mut conn,
                result,
                0,
                oid::TIMESTAMPTZ,
            )?;

            let timestamp = utc_timestamp(datetime);
            let server: Option<(String,)> = conn.query_first(&format!(
                "SELECT ({}::timestamptz)::text",
                sql_literal(&timestamp.to_string())
            ))?;
            let client: Option<(String,)> = conn.exec_first(&stmt, (timestamp,))?;
            assert_eq!(client, server, "{time_zone} {timestamp}");
        }

        let sub_microsecond = date(2024, 1, 15).at(10, 30, 45, 1);
        let result = conn.exec_first::<(String,), _, _>(&stmt, (sub_microsecond,));
        assert_encode_type_mismatch::<DateTime, _>(&mut conn, result, 0, oid::TIMESTAMPTZ)?;
        let result =
            conn.exec_first::<(String,), _, _>(&stmt, (primitive_datetime(sub_microsecond),));
        assert_encode_type_mismatch::<time::PrimitiveDateTime, _>(
            &mut conn,
            result,
            0,
            oid::TIMESTAMPTZ,
        )?;

        let none: Option<(Option<String>,)> = conn.exec_first(&stmt, (None::<DateTime>,))?;
        assert_eq!(none, Some((None,)));
    }
    Ok(())
}

#[test]
fn prepared_timestamp_parameter_rejects_absolute_time() -> Result<(), Error> {
    for time_zone in SESSION_TIME_ZONES {
        let mut conn = get_conn_in(time_zone)?;
        let stmt = conn.prepare("SELECT ($1::timestamp)::text")?;
        assert_eq!(stmt.param_oids, [oid::TIMESTAMP]);
        for datetime in civil_datetimes() {
            let timestamp = utc_timestamp(datetime);
            let result = conn.exec_first::<(String,), _, _>(&stmt, (timestamp,));
            assert_encode_type_mismatch::<Timestamp, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
            let result = conn.exec_drop(&stmt, (offset_datetime(timestamp),));
            assert_encode_type_mismatch::<time::OffsetDateTime, _>(
                &mut conn,
                result,
                0,
                oid::TIMESTAMP,
            )?;
            let result = conn.exec_collect::<(String,), _, _>(
                &stmt,
                (timestamp.to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::offset(9))),),
            );
            assert_encode_type_mismatch::<ZonedDateTime, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
            if let Some(system_time) = system_time(timestamp) {
                let result = conn.exec_first::<(String,), _, _>(&stmt, (system_time,));
                assert_encode_type_mismatch::<SystemTime, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
            }

            let server: Option<(String,)> = conn.query_first(&format!(
                "SELECT ({}::timestamp)::text",
                sql_literal(&datetime.to_string())
            ))?;
            let client: Option<(String,)> = conn.exec_first(&stmt, (datetime,))?;
            assert_eq!(client, server, "{time_zone} {datetime}");
            let client: Option<(String,)> =
                conn.exec_first(&stmt, (primitive_datetime(datetime),))?;
            assert_eq!(client, server, "{time_zone} {datetime}");
        }

        let sub_microsecond = Timestamp::new(1_700_000_000, 1).unwrap();
        let result = conn.exec_first::<(String,), _, _>(&stmt, (sub_microsecond,));
        assert_encode_type_mismatch::<Timestamp, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
        let result = conn.exec_first::<(String,), _, _>(&stmt, (offset_datetime(sub_microsecond),));
        assert_encode_type_mismatch::<time::OffsetDateTime, _>(
            &mut conn,
            result,
            0,
            oid::TIMESTAMP,
        )?;
    }
    Ok(())
}

#[test]
fn prepared_rejection_reports_parameter_index_and_keeps_transaction() -> Result<(), Error> {
    let mut conn = get_conn_in("Asia/Seoul")?;
    conn.query_drop("CREATE TEMP TABLE crossing (civil timestamp, absolute timestamptz)")?;
    let insert = conn.prepare("INSERT INTO crossing VALUES ($1, $2)")?;
    assert_eq!(insert.param_oids, [oid::TIMESTAMP, oid::TIMESTAMPTZ]);
    let datetime = date(2024, 1, 15).at(10, 30, 45, 123_456_000);
    let timestamp = utc_timestamp(datetime);

    conn.query_drop("BEGIN")?;
    conn.exec_drop(&insert, (datetime, timestamp))?;
    let result = conn.exec_drop(&insert, (datetime, datetime));
    assert_encode_type_mismatch::<DateTime, _>(&mut conn, result, 1, oid::TIMESTAMPTZ)?;
    let result = conn.exec_drop(&insert, (timestamp, timestamp));
    assert_encode_type_mismatch::<Timestamp, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
    let result = conn.exec_batch_drop(
        &insert,
        &[
            (primitive_datetime(datetime), offset_datetime(timestamp)),
            (primitive_datetime(datetime), offset_datetime(timestamp)),
        ],
    );
    assert!(result.is_ok(), "{result:?}");
    let result = conn.exec_batch_drop(&insert, &[(datetime, datetime), (datetime, datetime)]);
    assert_encode_type_mismatch::<DateTime, _>(&mut conn, result, 1, oid::TIMESTAMPTZ)?;
    assert!(conn.in_transaction());
    conn.query_drop("COMMIT")?;

    let rows: Vec<(DateTime, Timestamp)> =
        conn.exec_collect("SELECT civil, absolute FROM crossing", ())?;
    assert_eq!(rows, vec![(datetime, timestamp); 3]);
    let rows: Vec<(DateTime, Timestamp)> =
        conn.query_collect("SELECT civil, absolute FROM crossing")?;
    assert_eq!(rows, vec![(datetime, timestamp); 3]);
    Ok(())
}

#[test]
fn prepared_array_parameter_rejects_crossing() -> Result<(), Error> {
    let mut conn = get_conn_in("Asia/Seoul")?;
    let stmt = conn.prepare("SELECT ($1::timestamptz[])::text")?;
    let datetimes = PgArray::new(&[1], &[1], vec![date(2024, 1, 15).at(10, 30, 45, 0)]).unwrap();
    let result = conn.exec_first::<(String,), _, _>(&stmt, (&datetimes,));
    assert_encode_type_mismatch::<DateTime, _>(&mut conn, result, 0, oid::TIMESTAMPTZ)?;
    let stmt = conn.prepare("SELECT ($1::timestamp[])::text")?;
    let timestamps = PgArray::new(&[1], &[1], vec![Timestamp::UNIX_EPOCH]).unwrap();
    let result = conn.exec_first::<(String,), _, _>(&stmt, (&timestamps,));
    assert_encode_type_mismatch::<Timestamp, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
    let row: Option<(String,)> = conn.exec_first(&stmt, (&datetimes,))?;
    assert_eq!(row, Some(("{\"2024-01-15 10:30:45\"}".to_string(),)));
    Ok(())
}

// ─── Column Decode ──────────────────────────────────────────────────────────

#[test]
fn timestamptz_column_rejects_civil_datetime() -> Result<(), Error> {
    for time_zone in SESSION_TIME_ZONES {
        let mut conn = get_conn_in(time_zone)?;
        for datetime in civil_datetimes() {
            let sql = format!(
                "SELECT 1::int4, {}::timestamptz",
                sql_literal(&utc_timestamp(datetime).to_string())
            );

            let result = conn.exec_first::<(i32, DateTime), _, _>(sql.as_str(), ());
            assert_decode_type_mismatch::<DateTime, _>(&mut conn, result, 1, oid::TIMESTAMPTZ)?;
            let result = conn.query_first::<(i32, DateTime)>(&sql);
            assert_decode_type_mismatch::<DateTime, _>(&mut conn, result, 1, oid::TIMESTAMPTZ)?;
            let result =
                conn.exec_collect::<(i32, Option<time::PrimitiveDateTime>), _, _>(sql.as_str(), ());
            assert_decode_type_mismatch::<time::PrimitiveDateTime, _>(
                &mut conn,
                result,
                1,
                oid::TIMESTAMPTZ,
            )?;
            let result = conn.query_collect::<(i32, time::PrimitiveDateTime)>(&sql);
            assert_decode_type_mismatch::<time::PrimitiveDateTime, _>(
                &mut conn,
                result,
                1,
                oid::TIMESTAMPTZ,
            )?;

            let binary: Option<(i32, Timestamp)> = conn.exec_first(sql.as_str(), ())?;
            let text: Option<(i32, Timestamp)> = conn.query_first(&sql)?;
            assert_eq!(binary, Some((1, utc_timestamp(datetime))), "{time_zone}");
            assert_eq!(text, binary, "{time_zone}");
        }

        for sql in [
            "SELECT 'infinity'::timestamptz",
            "SELECT '-infinity'::timestamptz",
        ] {
            let result = conn.exec_first::<(DateTime,), _, _>(sql, ());
            assert_decode_type_mismatch::<DateTime, _>(&mut conn, result, 0, oid::TIMESTAMPTZ)?;
            let result = conn.query_first::<(time::PrimitiveDateTime,)>(sql);
            assert_decode_type_mismatch::<time::PrimitiveDateTime, _>(
                &mut conn,
                result,
                0,
                oid::TIMESTAMPTZ,
            )?;
        }
    }
    Ok(())
}

#[test]
fn timestamp_column_rejects_absolute_time() -> Result<(), Error> {
    let mut conn = get_conn_in("Asia/Seoul")?;
    for datetime in civil_datetimes() {
        let sql = format!("SELECT {}::timestamp", sql_literal(&datetime.to_string()));
        let result = conn.exec_first::<(Timestamp,), _, _>(sql.as_str(), ());
        assert_decode_type_mismatch::<Timestamp, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
        let result = conn.query_first::<(Timestamp,)>(&sql);
        assert_decode_type_mismatch::<Timestamp, _>(&mut conn, result, 0, oid::TIMESTAMP)?;
        let result = conn.exec_first::<(time::OffsetDateTime,), _, _>(sql.as_str(), ());
        assert_decode_type_mismatch::<time::OffsetDateTime, _>(
            &mut conn,
            result,
            0,
            oid::TIMESTAMP,
        )?;
        let result = conn.query_first::<(time::OffsetDateTime,)>(&sql);
        assert_decode_type_mismatch::<time::OffsetDateTime, _>(
            &mut conn,
            result,
            0,
            oid::TIMESTAMP,
        )?;

        let binary: Option<(DateTime,)> = conn.exec_first(sql.as_str(), ())?;
        let text: Option<(DateTime,)> = conn.query_first(&sql)?;
        assert_eq!(binary, Some((datetime,)));
        assert_eq!(text, binary);
    }
    Ok(())
}

#[test]
fn timestamptz_array_column_rejects_civil_datetime() -> Result<(), Error> {
    let mut conn = get_conn_in("Asia/Seoul")?;
    let sql = "SELECT ARRAY['2024-01-15 10:30:45+00', NULL]::timestamptz[]";
    let result = conn.exec_first::<(PgArray<Option<DateTime>>,), _, _>(sql, ());
    assert_decode_type_mismatch::<DateTime, _>(&mut conn, result, 0, oid::TIMESTAMPTZ)?;
    let result = conn.query_first::<(PgArray<Option<time::PrimitiveDateTime>>,)>(sql);
    assert_decode_type_mismatch::<time::PrimitiveDateTime, _>(
        &mut conn,
        result,
        0,
        oid::TIMESTAMPTZ,
    )?;

    let expected = Some(utc_timestamp(date(2024, 1, 15).at(10, 30, 45, 0)));
    let binary: Option<(PgArray<Option<Timestamp>>,)> = conn.exec_first(sql, ())?;
    let text: Option<(PgArray<Option<Timestamp>>,)> = conn.query_first(sql)?;
    assert_eq!(
        binary.map(|(array,)| array.into_elements()),
        Some(vec![expected, None])
    );
    assert_eq!(
        text.map(|(array,)| array.into_elements()),
        Some(vec![expected, None])
    );
    Ok(())
}

// ─── Raw SQL Cast ───────────────────────────────────────────────────────────

#[test]
fn raw_sql_casts_in_session_time_zone() -> Result<(), Error> {
    for time_zone in SESSION_TIME_ZONES {
        let mut conn = get_conn_in(time_zone)?;
        for datetime in civil_datetimes() {
            let server: Option<(String,)> = conn.query_first(&format!(
                "SELECT ({}::timestamp::timestamptz)::text",
                sql_literal(&datetime.to_string())
            ))?;
            let client: Option<(String,)> =
                conn.exec_first("SELECT ($1::timestamptz)::text", (datetime,))?;
            assert_eq!(client, server, "{time_zone} {datetime} as timestamptz");
            let client: Option<(String,)> = conn.exec_first(
                "SELECT ($1::timestamptz)::text",
                (primitive_datetime(datetime),),
            )?;
            assert_eq!(client, server, "{time_zone} {datetime} as timestamptz");

            let timestamp = utc_timestamp(datetime);
            let server: Option<(String,)> = conn.query_first(&format!(
                "SELECT ({}::timestamptz::timestamp)::text",
                sql_literal(&timestamp.to_string())
            ))?;
            let client: Option<(String,)> =
                conn.exec_first("SELECT ($1::timestamp)::text", (timestamp,))?;
            assert_eq!(client, server, "{time_zone} {timestamp} as timestamp");
            let client: Option<(String,)> = conn.exec_first(
                "SELECT ($1::timestamp)::text",
                (offset_datetime(timestamp),),
            )?;
            assert_eq!(client, server, "{time_zone} {timestamp} as timestamp");
            if let Some(system_time) = system_time(timestamp) {
                let client: Option<(String,)> =
                    conn.exec_first("SELECT ($1::timestamp)::text", (system_time,))?;
                assert_eq!(client, server, "{time_zone} {timestamp} as timestamp");
            }
        }
    }
    Ok(())
}

// ─── Same Kind Round Trip ───────────────────────────────────────────────────

#[test]
fn same_kind_round_trips_in_session_time_zone() -> Result<(), Error> {
    for time_zone in SESSION_TIME_ZONES {
        let mut conn = get_conn_in(time_zone)?;
        let civil = conn.prepare("SELECT $1::timestamp")?;
        let absolute = conn.prepare("SELECT $1::timestamptz")?;
        for datetime in civil_datetimes() {
            let row: Option<(DateTime,)> = conn.exec_first(&civil, (datetime,))?;
            assert_eq!(row, Some((datetime,)), "{time_zone}");
            let row: Option<(DateTime,)> = conn.exec_first("SELECT $1", (datetime,))?;
            assert_eq!(row, Some((datetime,)), "{time_zone}");
            let row: Option<(time::PrimitiveDateTime,)> =
                conn.exec_first(&civil, (primitive_datetime(datetime),))?;
            assert_eq!(row, Some((primitive_datetime(datetime),)), "{time_zone}");

            let timestamp = utc_timestamp(datetime);
            let row: Option<(Timestamp,)> = conn.exec_first(&absolute, (timestamp,))?;
            assert_eq!(row, Some((timestamp,)), "{time_zone}");
            let row: Option<(Timestamp,)> = conn.exec_first("SELECT $1", (timestamp,))?;
            assert_eq!(row, Some((timestamp,)), "{time_zone}");
            let zoned = timestamp.to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::offset(9)));
            let row: Option<(Timestamp,)> = conn.exec_first(&absolute, (zoned,))?;
            assert_eq!(row, Some((timestamp,)), "{time_zone}");
            let row: Option<(time::OffsetDateTime,)> =
                conn.exec_first(&absolute, (offset_datetime(timestamp),))?;
            assert_eq!(row, Some((offset_datetime(timestamp),)), "{time_zone}");
            let sql = format!(
                "SELECT {}::timestamptz",
                sql_literal(&timestamp.to_string())
            );
            let text: Option<(Timestamp, time::OffsetDateTime)> = conn.query_first(&format!(
                "SELECT {0}::timestamptz, {0}::timestamptz",
                sql_literal(&timestamp.to_string())
            ))?;
            assert_eq!(
                text,
                Some((timestamp, offset_datetime(timestamp))),
                "{time_zone}"
            );
            if let Some(system_time) = system_time(timestamp) {
                let row: Option<(SystemTime,)> = conn.exec_first(&absolute, (system_time,))?;
                assert_eq!(row, Some((system_time,)), "{time_zone}");
                let text: Option<(SystemTime,)> = conn.query_first(&sql)?;
                assert_eq!(text, Some((system_time,)), "{time_zone}");
            }
            let text: Option<(ZonedDateTime,)> = conn.query_first(&sql)?;
            assert_eq!(
                text.map(|(zoned,)| zoned.timestamp()),
                Some(timestamp),
                "{time_zone}"
            );
        }
    }
    Ok(())
}
