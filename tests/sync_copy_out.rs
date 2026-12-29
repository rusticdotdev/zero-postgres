#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use zero_postgres::Error;
use zero_postgres::protocol::types::{Oid, TransactionStatus, oid};
use zero_postgres::sync::{Conn, CopyOut};

const NOT_COPY_OUT: &str = "Conn::copy_out requires a single `COPY .. TO STDOUT` statement";
const DISCARDED_READ_ERROR: &str = "the closure discarded an error returned by CopyOut";
const COPY_CSV: &str = "COPY copy_out_test TO STDOUT (FORMAT csv)";
const COPY_BINARY: &str = "COPY t TO STDOUT (FORMAT binary)";
const READ_ROW_OIDS: [Oid; 3] = [oid::INT4, oid::TEXT, oid::INT8];
const COPY_FAILING_ON_THIRD_ROW: &str =
    "COPY (SELECT 1/(3-i) FROM generate_series(1,5) i) TO STDOUT";

#[derive(Debug)]
enum CopyError {
    Stopped,
    Library(Error),
}

impl From<Error> for CopyError {
    fn from(error: Error) -> Self {
        Self::Library(error)
    }
}

fn get_conn() -> Result<Conn, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

fn get_conn_with_table() -> Result<Conn, Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE copy_out_test (id INT, name TEXT)")?;
    conn.query_drop("INSERT INTO copy_out_test SELECT i, 'x' || i FROM generate_series(1, 5) i")?;
    Ok(conn)
}

fn assert_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    conn.query_drop("SELECT 1")?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,))?;
    assert_eq!(rows, [(7,)]);
    Ok(())
}

fn assert_invalid_usage(result: Result<u64, Error>, expected: &str, context: &str) {
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == expected),
        "{context}: {result:?}"
    );
}

fn assert_server_error(result: &Result<u64, Error>, sqlstate: &str) {
    assert!(
        matches!(result, Err(Error::Server(error)) if error.sqlstate_code() == sqlstate),
        "{result:?}"
    );
}

fn read_all(copy: &mut CopyOut<'_>) -> Result<Vec<Vec<u8>>, Error> {
    let mut chunks = Vec::new();
    while let Some(chunk) = copy.read_row_bytes()? {
        chunks.push(chunk.to_vec());
    }
    Ok(chunks)
}

fn copy_all(conn: &mut Conn, sql: &str) -> Result<(u64, Vec<Vec<u8>>), Error> {
    let mut chunks = Vec::new();
    let rows = conn.copy_out(sql, |copy| {
        chunks = read_all(copy)?;
        Ok::<_, Error>(())
    })?;
    Ok((rows, chunks))
}

#[test]
fn full_read_yields_one_chunk_per_row() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for _ in 0..2 {
        let mut chunks = Vec::new();
        let rows = conn.copy_out(COPY_CSV, |copy| {
            chunks = read_all(copy)?;
            assert_eq!(copy.read_row_bytes()?, None);
            assert_eq!(copy.read_row_bytes()?, None);
            Ok::<_, Error>(())
        })?;
        assert_eq!(rows, 5);
        assert_eq!(
            chunks,
            [b"1,x1\n", b"2,x2\n", b"3,x3\n", b"4,x4\n", b"5,x5\n"]
        );
        assert_usable(&mut conn)?;
    }
    Ok(())
}

#[test]
fn payloads_are_passed_through_unchanged() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let (rows, chunks) = copy_all(&mut conn, "COPY (SELECT 1 WHERE false) TO STDOUT")?;
    assert_eq!(rows, 0);
    assert!(chunks.is_empty(), "{chunks:?}");
    assert_usable(&mut conn)?;

    let (rows, chunks) = copy_all(
        &mut conn,
        "COPY (VALUES (NULL, ''), (E'a\\tb\\nc\\\\', U&'\\D55C')) TO STDOUT",
    )?;
    assert_eq!(rows, 2);
    assert_eq!(
        chunks.concat(),
        "\\N\t\na\\tb\\nc\\\\\t\u{d55c}\n".as_bytes()
    );
    assert_usable(&mut conn)?;

    let (rows, chunks) = copy_all(&mut conn, "COPY (SELECT 1::int4) TO STDOUT (FORMAT binary)")?;
    assert_eq!(rows, 1);
    assert_eq!(
        chunks.concat(),
        b"PGCOPY\n\xff\r\n\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\x04\0\0\0\x01\xff\xff"
    );
    assert_usable(&mut conn)?;

    let (rows, chunks) = copy_all(&mut conn, "COPY (SELECT repeat('x', 1000000)) TO STDOUT")?;
    assert_eq!(rows, 1);
    assert_eq!(chunks.concat().len(), 1_000_001);
    assert_usable(&mut conn)
}

#[test]
fn unread_rows_are_drained() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let rows = conn.copy_out(COPY_CSV, |copy| {
        assert_eq!(copy.read_row_bytes()?, Some(b"1,x1\n".as_slice()));
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 5);
    assert_usable(&mut conn)?;

    let rows = conn.copy_out(COPY_CSV, |_copy| Ok::<_, Error>(()))?;
    assert_eq!(rows, 5);
    assert_usable(&mut conn)
}

#[test]
fn closure_error_is_returned() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let result = conn.copy_out(COPY_CSV, |copy| {
        assert_eq!(copy.read_row_bytes()?, Some(b"1,x1\n".as_slice()));
        Err(CopyError::Stopped)
    });
    assert!(matches!(result, Err(CopyError::Stopped)), "{result:?}");
    assert_usable(&mut conn)?;

    let result = conn.copy_out("COPY nope TO STDOUT", |copy| {
        copy.read_row_bytes()?;
        Err(CopyError::Stopped)
    });
    assert!(
        matches!(&result, Err(CopyError::Library(error)) if error.sqlstate_code() == Some("42P01")),
        "{result:?}"
    );
    assert_usable(&mut conn)
}

#[test]
fn sql_other_than_single_copy_out_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for sql in [
        "SELECT 1",
        "",
        "SET application_name = 'copy_out_test'",
        "COPY copy_out_test FROM STDIN",
        "COPY copy_out_test TO STDOUT; COPY copy_out_test TO STDOUT",
        "COPY copy_out_test TO STDOUT; COPY copy_out_test FROM STDIN",
        "COPY copy_out_test TO STDOUT; SELECT 1",
        "SELECT 1; COPY copy_out_test TO STDOUT",
    ] {
        let result = conn.copy_out(sql, |copy| read_all(copy).map(drop));
        assert_invalid_usage(result, NOT_COPY_OUT, sql);
        assert_usable(&mut conn)?;

        let result = conn.copy_out(sql, |_copy| Ok(()));
        assert_invalid_usage(result, NOT_COPY_OUT, sql);
        assert_usable(&mut conn)?;

        let counts: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM copy_out_test")?;
        assert_eq!(counts, [(5,)], "{sql}");
    }

    let (rows, _) = copy_all(&mut conn, COPY_CSV)?;
    assert_eq!(rows, 5);
    Ok(())
}

#[test]
fn nul_byte_in_sql_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let result = conn.copy_out("COPY copy_out_test\0 TO STDOUT", |_copy| Ok::<_, Error>(()));
    assert!(matches!(result, Err(Error::InvalidUsage(_))), "{result:?}");
    assert_usable(&mut conn)?;

    let (rows, _) = copy_all(&mut conn, COPY_CSV)?;
    assert_eq!(rows, 5);
    Ok(())
}

#[test]
fn missing_table_returns_server_error() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.copy_out("COPY nope TO STDOUT", |copy| read_all(copy).map(drop));
    assert_server_error(&result, "42P01");
    assert_usable(&mut conn)?;

    let result = conn.copy_out("COPY nope TO STDOUT", |_copy| Ok(()));
    assert_server_error(&result, "42P01");
    assert_usable(&mut conn)
}

#[test]
fn server_error_after_some_rows_is_returned() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let result = conn.copy_out(COPY_FAILING_ON_THIRD_ROW, |copy| {
        assert_eq!(copy.read_row_bytes()?, Some(b"0\n".as_slice()));
        assert_eq!(copy.read_row_bytes()?, Some(b"1\n".as_slice()));
        let error = copy
            .read_row_bytes()
            .expect_err("third row divides by zero");
        assert_eq!(error.sqlstate_code(), Some("22012"), "{error}");
        Err(error)
    });
    assert_server_error(&result, "22012");
    assert_usable(&mut conn)?;

    let result = conn.copy_out(COPY_FAILING_ON_THIRD_ROW, |_copy| Ok(()));
    assert_server_error(&result, "22012");
    assert_usable(&mut conn)
}

#[test]
fn discarded_read_error_is_reported() -> Result<(), Error> {
    let mut conn = get_conn()?;

    for reads_after_error in [0, 2] {
        let result = conn.copy_out(COPY_FAILING_ON_THIRD_ROW, |copy| {
            let error = read_all(copy).expect_err("third row divides by zero");
            assert_eq!(error.sqlstate_code(), Some("22012"), "{error}");
            for _ in 0..reads_after_error {
                assert_eq!(copy.read_row_bytes()?, None);
            }
            Ok(())
        });
        assert_invalid_usage(result, DISCARDED_READ_ERROR, COPY_FAILING_ON_THIRD_ROW);
        assert_usable(&mut conn)?;
    }
    Ok(())
}

#[test]
fn large_copy_is_read_completely() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let sql = "COPY (SELECT i FROM generate_series(1, 100000) i) TO STDOUT";

    let mut total_bytes = 0;
    let rows = conn.copy_out(sql, |copy| {
        while let Some(chunk) = copy.read_row_bytes()? {
            total_bytes += chunk.len();
        }
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 100_000);
    assert_eq!(total_bytes, 588_895);
    assert_usable(&mut conn)?;

    let rows = conn.copy_out(sql, |_copy| Ok::<_, Error>(()))?;
    assert_eq!(rows, 100_000);
    assert_usable(&mut conn)
}

#[test]
fn notices_between_rows_are_not_yielded() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop(
        "CREATE FUNCTION pg_temp.noisy(i INT) RETURNS INT LANGUAGE plpgsql AS \
         $$ BEGIN RAISE NOTICE 'row %', i; RETURN i; END $$",
    )?;

    let (rows, chunks) = copy_all(
        &mut conn,
        "COPY (SELECT pg_temp.noisy(i) FROM generate_series(1, 3) i) TO STDOUT",
    )?;
    assert_eq!(rows, 3);
    assert_eq!(chunks, [b"1\n", b"2\n", b"3\n"]);
    assert_usable(&mut conn)
}

#[test]
fn works_inside_transaction() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let result = conn.transaction(|conn, _tx| {
        conn.query_drop("INSERT INTO copy_out_test VALUES (6, 'x6')")?;
        let (rows, chunks) = copy_all(conn, COPY_CSV)?;
        assert_eq!(rows, 6);
        assert_eq!(chunks.last().map(Vec::as_slice), Some(b"6,x6\n".as_slice()));
        assert_eq!(conn.transaction_status(), TransactionStatus::InTransaction);
        assert_usable(conn)?;
        Err::<(), _>(Error::InvalidUsage("stopped".into()))
    });
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
        "{result:?}"
    );
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable(&mut conn)?;

    let result = conn.transaction(|conn, _tx| {
        let result = conn.copy_out(COPY_FAILING_ON_THIRD_ROW, |copy| read_all(copy).map(drop));
        assert_eq!(conn.transaction_status(), TransactionStatus::Failed);
        result
    });
    assert_server_error(&result, "22012");
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable(&mut conn)?;

    let (rows, _) = copy_all(&mut conn, COPY_CSV)?;
    assert_eq!(rows, 5);
    Ok(())
}

#[test]
fn panic_in_closure_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        conn.copy_out(COPY_CSV, |copy| -> Result<(), Error> {
            copy.read_row_bytes()?;
            resume_unwind(Box::new("stopped"))
        })
    }));
    assert!(unwound.is_err(), "{unwound:?}");
    assert!(conn.is_broken());

    let result = conn.copy_out(COPY_CSV, |_copy| Ok::<_, Error>(()));
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    Ok(())
}

fn get_conn_with_read_row_table() -> Result<Conn, Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE t (a INT4, b TEXT, c INT8)")?;
    conn.query_drop("INSERT INTO t VALUES (1, 'one', 10), (2, NULL, 20), (3, 'three', 30)")?;
    Ok(conn)
}

#[test]
fn read_row_yields_borrowed_rows() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;

    let rows = conn.copy_out(COPY_BINARY, |copy| {
        copy.set_oids(&READ_ROW_OIDS)?;
        for expected in [(1, Some("one"), 10), (2, None, 20), (3, Some("three"), 30)] {
            let row = copy.read_row::<(i32, Option<&str>, i64)>()?;
            assert_eq!(row, Some(expected));
        }
        assert_eq!(copy.read_row::<(i32, Option<&str>, i64)>()?, None);
        assert_eq!(copy.read_row::<(i32, Option<&str>, i64)>()?, None);
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 3);
    assert_usable(&mut conn)
}

#[test]
fn read_row_yields_owned_rows() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;

    let mut decoded: Vec<(i32, Option<String>, i64)> = Vec::new();
    let rows = conn.copy_out(COPY_BINARY, |copy| {
        copy.set_oids(&READ_ROW_OIDS)?;
        while let Some(row) = copy.read_row()? {
            decoded.push(row);
        }
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 3);
    assert_eq!(
        decoded,
        [
            (1, Some("one".to_string()), 10),
            (2, None, 20),
            (3, Some("three".to_string()), 30),
        ]
    );
    assert_usable(&mut conn)
}

#[test]
fn read_row_on_empty_table_returns_none() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE t (a INT4, b TEXT, c INT8)")?;

    let rows = conn.copy_out(COPY_BINARY, |copy| {
        copy.set_oids(&READ_ROW_OIDS)?;
        assert_eq!(copy.read_row::<(i32, Option<&str>, i64)>()?, None);
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 0);
    assert_usable(&mut conn)
}

#[test]
fn rows_left_after_read_row_are_drained() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;

    let rows = conn.copy_out(COPY_BINARY, |copy| {
        copy.set_oids(&READ_ROW_OIDS)?;
        let row = copy.read_row::<(i32, Option<&str>, i64)>()?;
        assert_eq!(row, Some((1, Some("one"), 10)));
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 3);
    assert_usable(&mut conn)
}

#[test]
fn read_row_without_set_oids_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;

    let result = conn.copy_out(COPY_BINARY, |copy| {
        copy.read_row::<(i32, Option<&str>, i64)>().map(drop)
    });
    assert_invalid_usage(
        result,
        "CopyOut::read_row requires CopyOut::set_oids",
        COPY_BINARY,
    );
    assert_usable(&mut conn)
}

#[test]
fn read_row_of_text_format_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;
    let sql = "COPY t TO STDOUT";

    let result = conn.copy_out(sql, |copy| {
        copy.set_oids(&READ_ROW_OIDS)?;
        copy.read_row::<(i32, Option<&str>, i64)>().map(drop)
    });
    assert_invalid_usage(
        result,
        "CopyOut::read_row requires `COPY .. TO STDOUT (FORMAT binary)`",
        sql,
    );
    assert_usable(&mut conn)
}

#[test]
fn read_row_with_wrong_oid_count_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;

    let result = conn.copy_out(COPY_BINARY, |copy| {
        copy.set_oids(&[Oid::new(23), Oid::new(25)])?;
        copy.read_row::<(i32, Option<&str>)>().map(drop)
    });
    assert_invalid_usage(
        result,
        "row has 3 fields, but CopyOut::set_oids was given 2",
        COPY_BINARY,
    );
    assert_usable(&mut conn)
}

#[test]
fn read_row_after_read_row_bytes_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;

    let result = conn.copy_out(COPY_BINARY, |copy| {
        copy.set_oids(&READ_ROW_OIDS)?;
        assert!(copy.read_row_bytes()?.is_some());
        copy.read_row::<(i32, Option<&str>, i64)>().map(drop)
    });
    assert_invalid_usage(
        result,
        "CopyOut::read_row did not find the binary COPY header; it cannot follow CopyOut::read_row_bytes",
        COPY_BINARY,
    );
    assert_usable(&mut conn)
}

#[test]
fn read_row_with_mismatched_rust_type_returns_decode_error() -> Result<(), Error> {
    let mut conn = get_conn_with_read_row_table()?;

    let result = conn.copy_out(COPY_BINARY, |copy| {
        copy.set_oids(&READ_ROW_OIDS)?;
        copy.read_row::<(i32, i32, i64)>().map(drop)
    });
    assert!(matches!(result, Err(Error::Decode(_))), "{result:?}");
    assert_usable(&mut conn)
}

#[test]
fn read_row_reads_large_copy_completely() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let mut total = 0;
    let rows = conn.copy_out(
        "COPY (SELECT i, i::text FROM generate_series(1, 100000) i) TO STDOUT (FORMAT binary)",
        |copy| {
            copy.set_oids(&[Oid::new(23), Oid::new(25)])?;
            while let Some((number, text)) = copy.read_row::<(i32, &str)>()? {
                total += i64::from(number) + text.len() as i64;
            }
            Ok::<_, Error>(())
        },
    )?;
    assert_eq!(rows, 100_000);
    assert_eq!(total, 5_000_538_895);
    assert_usable(&mut conn)
}
