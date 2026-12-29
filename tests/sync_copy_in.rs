#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use zero_postgres::Error;
use zero_postgres::protocol::types::TransactionStatus;
use zero_postgres::sync::Conn;

const NOT_COPY_IN: &str = "Conn::copy_in requires a single `COPY .. FROM STDIN` statement";
const NOT_BINARY: &str = "CopyIn::push requires `COPY .. FROM STDIN (FORMAT binary)`";
const DISCARDED_PUSH_ERROR: &str = "the closure discarded an error returned by CopyIn::push";
const COPY_BINARY: &str = "COPY copy_in_test FROM STDIN (FORMAT binary)";
const COPY_TEXT: &str = "COPY copy_in_test FROM STDIN";

type WideRow = (
    Option<i16>,
    Option<i32>,
    Option<i64>,
    Option<f32>,
    Option<f64>,
    Option<bool>,
    Option<String>,
    Option<Vec<u8>>,
);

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
    conn.query_drop("CREATE TEMP TABLE copy_in_test (id INT PRIMARY KEY, name TEXT)")?;
    conn.query_drop("INSERT INTO copy_in_test VALUES (0, 'existing')")?;
    Ok(conn)
}

fn assert_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    conn.query_drop("SELECT 1")?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,))?;
    assert_eq!(rows, [(7,)]);
    Ok(())
}

fn read_table(conn: &mut Conn) -> Result<Vec<(i32, Option<String>)>, Error> {
    conn.query_collect("SELECT id, name FROM copy_in_test ORDER BY id")
}

fn assert_usable_and_unchanged(conn: &mut Conn) -> Result<(), Error> {
    assert_usable(conn)?;
    let rows = read_table(conn)?;
    assert_eq!(rows, [(0, Some("existing".to_string()))]);
    Ok(())
}

fn assert_invalid_usage(result: &Result<u64, Error>, expected: &str, context: &str) {
    assert!(
        matches!(result, Err(Error::InvalidUsage(message)) if message == expected),
        "{context}: {result:?}"
    );
}

fn assert_server_error(result: &Result<u64, Error>, sqlstate: &str) {
    assert!(
        matches!(result, Err(Error::Server(error)) if error.sqlstate_code() == sqlstate),
        "{result:?}"
    );
}

#[test]
fn pushed_rows_are_inserted() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let rows = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((1_i32, "one"))?;
        copy.push((2_i32, None::<&str>))?;
        copy.push((3_i32, String::from("three")))?;
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 3);
    assert_usable(&mut conn)?;

    let rows = conn.copy_in(COPY_BINARY, |copy| copy.push((4_i32, "")))?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn)?;

    let rows = read_table(&mut conn)?;
    assert_eq!(
        rows,
        [
            (0, Some("existing".to_string())),
            (1, Some("one".to_string())),
            (2, None),
            (3, Some("three".to_string())),
            (4, Some(String::new())),
        ]
    );
    Ok(())
}

#[test]
fn column_list_and_zero_column_table() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let rows = conn.copy_in(
        "COPY copy_in_test (name, id) FROM STDIN (FORMAT binary)",
        |copy| copy.push(("one", 1_i32)),
    )?;
    assert_eq!(rows, 1);
    let rows = conn.copy_in(
        "COPY copy_in_test (id) FROM STDIN (FORMAT binary)",
        |copy| copy.push((2_i32,)),
    )?;
    assert_eq!(rows, 1);
    let rows = read_table(&mut conn)?;
    assert_eq!(
        rows,
        [
            (0, Some("existing".to_string())),
            (1, Some("one".to_string())),
            (2, None),
        ]
    );

    conn.query_drop("CREATE TEMP TABLE copy_in_zero_columns ()")?;
    let rows = conn.copy_in(
        "COPY copy_in_zero_columns FROM STDIN (FORMAT binary)",
        |copy| {
            copy.push(())?;
            copy.push(())
        },
    )?;
    assert_eq!(rows, 2);
    let counts: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM copy_in_zero_columns")?;
    assert_eq!(counts, [(2,)]);
    assert_usable(&mut conn)
}

#[test]
fn no_pushed_rows_inserts_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for sql in [COPY_BINARY, COPY_TEXT] {
        for _ in 0..2 {
            let rows = conn.copy_in(sql, |_copy| Ok::<_, Error>(()))?;
            assert_eq!(rows, 0, "{sql}");
            assert_usable_and_unchanged(&mut conn)?;
        }
    }
    Ok(())
}

#[test]
fn many_rows_are_inserted_completely() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let rows = conn.copy_in(COPY_BINARY, |copy| {
        for id in 1..=200_000_i32 {
            copy.push((id, format!("x{id}")))?;
        }
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 200_000);
    assert_usable(&mut conn)?;

    let matching: Vec<(i64,)> = conn.query_collect(
        "SELECT count(*) FROM copy_in_test WHERE id BETWEEN 1 AND 200000 AND name = 'x' || id",
    )?;
    assert_eq!(matching, [(200_000,)]);
    let first_and_last: Vec<(i32, String)> = conn
        .query_collect("SELECT id, name FROM copy_in_test WHERE id IN (1, 200000) ORDER BY id")?;
    assert_eq!(
        first_and_last,
        [(1, "x1".to_string()), (200_000, "x200000".to_string())]
    );
    assert_usable(&mut conn)
}

#[test]
fn rows_around_and_above_the_flush_threshold_are_inserted() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;
    let lengths = [65_400_i32, 65_500, 1 << 16, 1, 5_000_000, 0, 1 << 17];

    for length in lengths {
        let name = "x".repeat(length as usize);
        let rows = conn.copy_in(COPY_BINARY, |copy| copy.push((length + 1, name.as_str())))?;
        assert_eq!(rows, 1, "{length}");
        assert_usable(&mut conn)?;
    }

    let rows = conn.copy_in(COPY_BINARY, |copy| {
        for length in lengths {
            copy.push((-length - 1, "x".repeat(length as usize)))?;
        }
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 7);
    assert_usable(&mut conn)?;

    let matching: Vec<(i64,)> = conn.query_collect(
        "SELECT count(*) FROM copy_in_test WHERE id <> 0 AND name = repeat('x', abs(id) - 1)",
    )?;
    assert_eq!(matching, [(14,)]);
    Ok(())
}

#[test]
fn closure_error_is_returned_and_inserts_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for pushed_rows in [0, 1, 20_000] {
        let result = conn.copy_in(COPY_BINARY, |copy| {
            for id in 1..=pushed_rows {
                copy.push((id, "x"))?;
            }
            Err(CopyError::Stopped)
        });
        assert!(
            matches!(result, Err(CopyError::Stopped)),
            "{pushed_rows}: {result:?}"
        );
        assert_usable_and_unchanged(&mut conn)?;
    }

    let result = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((0_i32, "duplicate"))?;
        Err(CopyError::Stopped)
    });
    assert!(matches!(result, Err(CopyError::Stopped)), "{result:?}");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in("COPY nope FROM STDIN", |_copy| Err(CopyError::Stopped));
    assert!(
        matches!(&result, Err(CopyError::Library(error)) if error.sqlstate_code() == Some("42P01")),
        "{result:?}"
    );
    assert_usable_and_unchanged(&mut conn)
}

#[test]
fn rows_rejected_by_the_server_insert_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let result = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((1_i32, "one"))?;
        copy.push((1_i32, "duplicate"))
    });
    assert_server_error(&result, "23505");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| {
        for id in 0..200_000_i32 {
            copy.push((id, "x"))?;
        }
        Ok(())
    });
    assert_server_error(&result, "23505");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| copy.push((600_000_i64, "x")));
    assert_server_error(&result, "22P03");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| copy.push((None::<i32>, "x")));
    assert_server_error(&result, "23502");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "a\0b")));
    assert_server_error(&result, "22021");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| copy.push(()));
    assert_server_error(&result, "22P04");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32,)));
    assert_server_error(&result, "22P04");
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "one", "extra")));
    assert_server_error(&result, "22P04");
    assert_usable_and_unchanged(&mut conn)
}

#[test]
fn field_count_must_match_the_first_row() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let result = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((700_000_i32, "a"))?;
        let result = copy.push((700_001_i32,));
        assert!(matches!(&result, Err(Error::InvalidUsage(_))), "{result:?}");
        result
    });
    assert_invalid_usage(
        &result,
        "row has 1 fields, but the first row had 2",
        "fewer fields",
    );
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((700_000_i32, "a"))?;
        copy.push((700_001_i32, "b", "extra"))
    });
    assert_invalid_usage(
        &result,
        "row has 3 fields, but the first row had 2",
        "more fields",
    );
    assert_usable_and_unchanged(&mut conn)
}

#[test]
fn later_rows_are_encoded_with_the_first_row_oids() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let rows = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((1_i32, "one"))?;
        copy.push((2_i64, "two"))
    })?;
    assert_eq!(rows, 2);
    assert_usable(&mut conn)?;

    let rows = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((3_i32, "three"))?;
        copy.push((i64::from(i32::MAX), "max"))?;
        copy.push((i64::from(i32::MIN), "min"))?;
        copy.push((4_i16, "four"))
    })?;
    assert_eq!(rows, 4);
    assert_usable(&mut conn)?;

    let rows = read_table(&mut conn)?;
    assert_eq!(
        rows,
        [
            (i32::MIN, Some("min".to_string())),
            (0, Some("existing".to_string())),
            (1, Some("one".to_string())),
            (2, Some("two".to_string())),
            (3, Some("three".to_string())),
            (4, Some("four".to_string())),
            (i32::MAX, Some("max".to_string())),
        ]
    );
    Ok(())
}

#[test]
fn later_row_not_encodable_with_the_first_row_oids_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for id in [
        i64::from(i32::MAX) + 1,
        i64::from(i32::MIN) - 1,
        i64::MAX,
        i64::MIN,
    ] {
        let mut push_failed = false;
        let result = conn.copy_in(COPY_BINARY, |copy| {
            copy.push((1_i32, "one"))?;
            let result = copy.push((id, "two"));
            push_failed = result.is_err();
            result
        });
        assert!(push_failed, "{id}");
        assert!(result.is_err(), "{id}: {result:?}");
        assert_usable_and_unchanged(&mut conn)?;
    }

    let mut push_failed = false;
    let result = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((1_i32, "one"))?;
        let result = copy.push(("2", "two"));
        push_failed = result.is_err();
        result
    });
    assert!(push_failed);
    assert!(result.is_err(), "{result:?}");
    assert_usable_and_unchanged(&mut conn)
}

#[test]
fn row_with_discarded_encode_error_is_skipped() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let rows = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((1_i32, "one"))?;
        assert!(copy.push((i64::MAX, "too large")).is_err());
        assert!(copy.push((2_i32,)).is_err());
        assert!(copy.push((2_i32, 2_i32)).is_err());
        copy.push((3_i32, "three"))
    })?;
    assert_eq!(rows, 2);
    assert_usable(&mut conn)?;

    let rows = read_table(&mut conn)?;
    assert_eq!(
        rows,
        [
            (0, Some("existing".to_string())),
            (1, Some("one".to_string())),
            (3, Some("three".to_string())),
        ]
    );
    Ok(())
}

#[test]
fn push_requires_binary_format() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for sql in [COPY_TEXT, "COPY copy_in_test FROM STDIN (FORMAT csv)"] {
        let mut push_rejected = false;
        let result = conn.copy_in(sql, |copy| {
            let result = copy.push((1_i32, "one"));
            push_rejected =
                matches!(&result, Err(Error::InvalidUsage(message)) if message == NOT_BINARY);
            result
        });
        assert!(push_rejected, "{sql}");
        assert_invalid_usage(&result, NOT_BINARY, sql);
        assert_usable_and_unchanged(&mut conn)?;
    }

    let rows = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "one")))?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn)
}

#[test]
fn sql_other_than_copy_in_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for sql in [
        "SELECT 1",
        "",
        "SET application_name = 'copy_in_test'",
        "COPY copy_in_test TO STDOUT",
        "SELECT 1; COPY copy_in_test FROM STDIN (FORMAT binary)",
    ] {
        let mut calls = 0;
        let result = conn.copy_in(sql, |copy| {
            calls += 1;
            copy.push((1_i32, "one"))
        });
        assert_invalid_usage(&result, NOT_COPY_IN, sql);
        assert_eq!(calls, 0, "{sql}");
        assert_usable_and_unchanged(&mut conn)?;
    }

    let rows = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "one")))?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn)
}

#[test]
fn two_copy_in_statements_are_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;
    let sql = format!("{COPY_BINARY}; {COPY_BINARY}");

    for pushed_rows in [0, 1] {
        let mut calls = 0;
        let result = conn.copy_in(&sql, |copy| {
            calls += 1;
            for id in 1..=pushed_rows {
                copy.push((id, "x"))?;
            }
            Ok(())
        });
        assert_invalid_usage(&result, NOT_COPY_IN, &sql);
        assert_eq!(calls, 1);
        assert_usable_and_unchanged(&mut conn)?;
    }
    Ok(())
}

#[test]
fn missing_table_returns_server_error() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    for sql in [
        "COPY nope FROM STDIN",
        "COPY nope FROM STDIN (FORMAT binary)",
    ] {
        let mut calls = 0;
        let result = conn.copy_in(sql, |copy| {
            calls += 1;
            copy.push((1_i32, "one"))
        });
        assert_server_error(&result, "42P01");
        assert_eq!(calls, 0, "{sql}");
        assert_usable_and_unchanged(&mut conn)?;
    }
    Ok(())
}

#[test]
fn nul_byte_in_sql_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let mut calls = 0;
    let result = conn.copy_in("COPY copy_in_test\0 FROM STDIN (FORMAT binary)", |_copy| {
        calls += 1;
        Ok::<_, Error>(())
    });
    assert!(matches!(result, Err(Error::InvalidUsage(_))), "{result:?}");
    assert_eq!(calls, 0);
    assert_usable_and_unchanged(&mut conn)?;

    let rows = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "one")))?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn)
}

#[test]
fn column_types_round_trip() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop(
        "CREATE TEMP TABLE copy_in_types (position SERIAL, int2 INT2, int4 INT4, int8 INT8, \
         float4 FLOAT4, float8 FLOAT8, bool BOOL, text TEXT, bytea BYTEA)",
    )?;
    let expected: [WideRow; 5] = [
        (None, None, None, None, None, None, None, None),
        (
            Some(i16::MIN),
            Some(i32::MIN),
            Some(i64::MIN),
            Some(f32::MIN),
            Some(f64::MIN),
            Some(false),
            Some(String::new()),
            Some(Vec::new()),
        ),
        (
            Some(i16::MAX),
            Some(i32::MAX),
            Some(i64::MAX),
            Some(f32::MAX),
            Some(f64::MAX),
            Some(true),
            Some("a\tb\nc\\.\u{d55c}\u{1f600}".to_string()),
            Some((0..=u8::MAX).collect()),
        ),
        (
            Some(0),
            Some(0),
            Some(0),
            Some(f32::INFINITY),
            Some(f64::NEG_INFINITY),
            Some(true),
            Some("\\N".to_string()),
            Some(b"PGCOPY\n\xff\r\n\0\xff\xff".to_vec()),
        ),
        (
            Some(-1),
            Some(-1),
            Some(-1),
            Some(f32::MIN_POSITIVE),
            Some(0.1),
            Some(false),
            None,
            Some(vec![0]),
        ),
    ];

    let rows = conn.copy_in(
        "COPY copy_in_types (int2, int4, int8, float4, float8, bool, text, bytea) \
         FROM STDIN (FORMAT binary)",
        |copy| {
            for row in &expected {
                copy.push(row)?;
            }
            Ok::<_, Error>(())
        },
    )?;
    assert_eq!(rows, 5);
    assert_usable(&mut conn)?;

    let select = "SELECT int2, int4, int8, float4, float8, bool, text, bytea \
                  FROM copy_in_types ORDER BY position";
    let rows: Vec<WideRow> = conn.query_collect(select)?;
    assert_eq!(rows, expected);
    let rows: Vec<WideRow> = conn.exec_collect(select, ())?;
    assert_eq!(rows, expected);

    let rows = conn.copy_in(
        "COPY copy_in_types (float4, float8) FROM STDIN (FORMAT binary)",
        |copy| copy.push((f32::NAN, f64::NAN)),
    )?;
    assert_eq!(rows, 1);
    let counts: Vec<(i64,)> = conn.query_collect(
        "SELECT count(*) FROM copy_in_types WHERE float4 = 'NaN' AND float8 = 'NaN'",
    )?;
    assert_eq!(counts, [(1,)]);
    assert_usable(&mut conn)
}

#[test]
fn notices_during_copy_are_accepted() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;
    conn.query_drop(
        "CREATE FUNCTION pg_temp.noisy() RETURNS TRIGGER LANGUAGE plpgsql AS \
         $$ BEGIN RAISE NOTICE 'row %', NEW.id; RETURN NEW; END $$",
    )?;
    conn.query_drop(
        "CREATE TRIGGER noisy BEFORE INSERT ON copy_in_test \
         FOR EACH ROW EXECUTE FUNCTION pg_temp.noisy()",
    )?;

    let rows = conn.copy_in(COPY_BINARY, |copy| {
        copy.push((1_i32, "one"))?;
        copy.push((2_i32, "two"))
    })?;
    assert_eq!(rows, 2);
    assert_usable(&mut conn)?;
    let rows = read_table(&mut conn)?;
    assert_eq!(rows.len(), 3);
    Ok(())
}

#[test]
fn works_inside_transaction() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let result = conn.transaction(|conn, _tx| {
        let rows = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "one")))?;
        assert_eq!(rows, 1);
        assert_eq!(conn.transaction_status(), TransactionStatus::InTransaction);
        assert_usable(conn)?;
        let rows = read_table(conn)?;
        assert_eq!(rows.len(), 2);
        Err::<(), _>(Error::InvalidUsage("stopped".into()))
    });
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
        "{result:?}"
    );
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.transaction(|conn, _tx| {
        conn.query_drop("INSERT INTO copy_in_test VALUES (1, 'one')")?;
        let result = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "duplicate")));
        assert_eq!(conn.transaction_status(), TransactionStatus::Failed);
        assert!(!conn.is_broken());
        let error = conn
            .query_drop("SELECT 1")
            .expect_err("the transaction is aborted");
        assert_eq!(error.sqlstate_code(), Some("25P02"), "{error}");
        result
    });
    assert_server_error(&result, "23505");
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable_and_unchanged(&mut conn)?;

    let result = conn.transaction(|conn, _tx| {
        let result = conn.copy_in(COPY_BINARY, |copy| {
            copy.push((1_i32, "one"))?;
            Err(CopyError::Stopped)
        });
        assert!(matches!(result, Err(CopyError::Stopped)), "{result:?}");
        assert_eq!(conn.transaction_status(), TransactionStatus::Failed);
        Err::<(), _>(Error::InvalidUsage("stopped".into()))
    });
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
        "{result:?}"
    );
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable_and_unchanged(&mut conn)?;

    conn.transaction(|conn, _tx| {
        let rows = conn.copy_in(COPY_BINARY, |copy| copy.push((1_i32, "one")))?;
        assert_eq!(rows, 1);
        Ok::<_, Error>(())
    })?;
    assert_usable(&mut conn)?;
    let rows = read_table(&mut conn)?;
    assert_eq!(rows.len(), 2);
    Ok(())
}

#[test]
fn terminated_backend_marks_connection_broken() -> Result<(), Error> {
    for discard_push_error in [false, true] {
        let mut conn = get_conn_with_table()?;
        let mut other_conn = get_conn()?;
        let backend_ids: Vec<(i32,)> = conn.query_collect("SELECT pg_backend_pid()")?;

        let result = conn.copy_in(COPY_BINARY, |copy| {
            copy.push((1_i32, "one"))?;
            for backend_id in &backend_ids {
                other_conn.exec_drop("SELECT pg_terminate_backend($1, 5000)", backend_id)?;
            }
            let mut pushed = Ok(());
            for id in 2..1_000_000_i32 {
                pushed = copy.push((id, "x"));
                if pushed.is_err() {
                    break;
                }
            }
            assert!(pushed.is_err());
            let pushed_again = copy.push((2_i32, "x"));
            assert!(
                matches!(pushed_again, Err(Error::ConnectionBroken)),
                "{pushed_again:?}"
            );
            match discard_push_error {
                true => Ok(()),
                false => pushed,
            }
        });
        match discard_push_error {
            true => assert_invalid_usage(&result, DISCARDED_PUSH_ERROR, "discarded"),
            false => assert!(
                matches!(&result, Err(error) if error.is_connection_broken()),
                "{result:?}"
            ),
        }
        assert!(conn.is_broken());

        let result = conn.copy_in(COPY_BINARY, |_copy| Ok::<_, Error>(()));
        assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
        assert_usable(&mut other_conn)?;
    }
    Ok(())
}

#[test]
fn panic_in_closure_marks_connection_broken() -> Result<(), Error> {
    let mut conn = get_conn_with_table()?;

    let unwound = catch_unwind(AssertUnwindSafe(|| {
        conn.copy_in(COPY_BINARY, |copy| -> Result<(), Error> {
            copy.push((1_i32, "one"))?;
            resume_unwind(Box::new("stopped"))
        })
    }));
    assert!(unwound.is_err(), "{unwound:?}");
    assert!(conn.is_broken());

    let result = conn.copy_in(COPY_BINARY, |_copy| Ok::<_, Error>(()));
    assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    Ok(())
}

fn get_conn_with_empty_table() -> Result<Conn, Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE t (a INT4, b TEXT)")?;
    Ok(conn)
}

fn assert_usable_with_rows(conn: &mut Conn, expected: &[(i32, Option<&str>)]) -> Result<(), Error> {
    assert_usable(conn)?;
    let rows: Vec<(i32, Option<String>)> = conn.query_collect("SELECT a, b FROM t ORDER BY a")?;
    let rows: Vec<(i32, Option<&str>)> = rows.iter().map(|(a, b)| (*a, b.as_deref())).collect();
    assert_eq!(rows, expected);
    Ok(())
}

#[test]
fn pushed_bytes_may_split_rows() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table()?;

    let rows = conn.copy_in("COPY t FROM STDIN (FORMAT csv)", |copy| {
        copy.push_bytes(b"1,one\n2,")?;
        copy.push_bytes(b"two\n")?;
        copy.push_bytes(b"")
    })?;
    assert_eq!(rows, 2);
    assert_usable_with_rows(&mut conn, &[(1, Some("one")), (2, Some("two"))])
}

#[test]
fn large_bytes_in_one_push_are_inserted_completely() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table()?;
    let lines: String = (0..200_000).map(|i| format!("{i}\trow {i}\n")).collect();
    assert_eq!(lines.len(), 3_377_780);

    let rows = conn.copy_in("COPY t FROM STDIN", |copy| {
        copy.push_bytes(lines.as_bytes())
    })?;
    assert_eq!(rows, 200_000);
    assert_usable(&mut conn)?;

    let counts: Vec<(i64, i64)> = conn.query_collect(
        "SELECT count(*), count(DISTINCT a) FILTER (WHERE b = 'row ' || a) FROM t",
    )?;
    assert_eq!(counts, [(200_000, 200_000)]);
    Ok(())
}

#[test]
fn binary_copy_out_bytes_round_trip_in_small_chunks() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table()?;
    let expected = [
        (1, Some("one")),
        (2, None),
        (3, Some("")),
        (4, Some("four")),
    ];
    conn.query_drop("INSERT INTO t VALUES (1, 'one'), (2, NULL), (3, ''), (4, 'four')")?;

    let mut bytes = Vec::new();
    let rows = conn.copy_out("COPY t TO STDOUT (FORMAT binary)", |copy| {
        while let Some(chunk) = copy.read_row_bytes()? {
            bytes.extend_from_slice(chunk);
        }
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 4);
    assert_usable_with_rows(&mut conn, &expected)?;

    conn.query_drop("TRUNCATE t")?;
    assert_usable_with_rows(&mut conn, &[])?;

    let rows = conn.copy_in("COPY t FROM STDIN (FORMAT binary)", |copy| {
        for chunk in bytes.chunks(7) {
            copy.push_bytes(chunk)?;
        }
        Ok::<_, Error>(())
    })?;
    assert_eq!(rows, 4);
    assert_usable_with_rows(&mut conn, &expected)
}

#[test]
fn push_and_push_bytes_cannot_be_mixed() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table()?;

    let result = conn.copy_in("COPY t FROM STDIN (FORMAT binary)", |copy| {
        copy.push((1_i32, "a"))?;
        copy.push_bytes(b"x")
    });
    assert_invalid_usage(
        &result,
        "CopyIn::push_bytes cannot follow CopyIn::push",
        "push_bytes after push",
    );
    assert_usable_with_rows(&mut conn, &[])?;

    let result = conn.copy_in("COPY t FROM STDIN (FORMAT binary)", |copy| {
        copy.push_bytes(b"x")?;
        copy.push((1_i32, "a"))
    });
    assert_invalid_usage(
        &result,
        "CopyIn::push cannot follow CopyIn::push_bytes",
        "push after push_bytes",
    );
    assert_usable_with_rows(&mut conn, &[])
}

#[test]
fn malformed_pushed_bytes_insert_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table()?;

    let result = conn.copy_in("COPY t FROM STDIN (FORMAT csv)", |copy| {
        copy.push_bytes(b"notanumber,x\n")
    });
    assert_server_error(&result, "22P02");
    assert_usable_with_rows(&mut conn, &[])
}

#[test]
fn closure_error_after_push_bytes_inserts_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table()?;

    let result = conn.copy_in("COPY t FROM STDIN (FORMAT csv)", |copy| {
        copy.push_bytes(b"1,one\n")?;
        Err(CopyError::Stopped)
    });
    assert!(matches!(result, Err(CopyError::Stopped)), "{result:?}");
    assert_usable_with_rows(&mut conn, &[])
}
