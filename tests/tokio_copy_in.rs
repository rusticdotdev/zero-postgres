#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::future::pending;
use std::time::Duration;

use zero_postgres::Error;
use zero_postgres::protocol::types::TransactionStatus;
use zero_postgres::tokio::Conn;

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

async fn get_conn() -> Result<Conn, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

async fn get_conn_with_table() -> Result<Conn, Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE copy_in_test (id INT PRIMARY KEY, name TEXT)")
        .await?;
    conn.query_drop("INSERT INTO copy_in_test VALUES (0, 'existing')")
        .await?;
    Ok(conn)
}

async fn assert_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    conn.query_drop("SELECT 1").await?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,)).await?;
    assert_eq!(rows, [(7,)]);
    Ok(())
}

async fn read_table(conn: &mut Conn) -> Result<Vec<(i32, Option<String>)>, Error> {
    conn.query_collect("SELECT id, name FROM copy_in_test ORDER BY id")
        .await
}

async fn assert_usable_and_unchanged(conn: &mut Conn) -> Result<(), Error> {
    assert_usable(conn).await?;
    let rows = read_table(conn).await?;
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

#[tokio::test]
async fn pushed_rows_are_inserted() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((1_i32, "one")).await?;
            copy.push((2_i32, None::<&str>)).await?;
            copy.push((3_i32, String::from("three"))).await?;
            Ok::<_, Error>(())
        })
        .await?;
    assert_eq!(rows, 3);
    assert_usable(&mut conn).await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| copy.push((4_i32, "")).await)
        .await?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn).await?;

    let rows = read_table(&mut conn).await?;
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

#[tokio::test]
async fn column_list_and_zero_column_table() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let rows = conn
        .copy_in(
            "COPY copy_in_test (name, id) FROM STDIN (FORMAT binary)",
            async |copy| copy.push(("one", 1_i32)).await,
        )
        .await?;
    assert_eq!(rows, 1);
    let rows = conn
        .copy_in(
            "COPY copy_in_test (id) FROM STDIN (FORMAT binary)",
            async |copy| copy.push((2_i32,)).await,
        )
        .await?;
    assert_eq!(rows, 1);
    let rows = read_table(&mut conn).await?;
    assert_eq!(
        rows,
        [
            (0, Some("existing".to_string())),
            (1, Some("one".to_string())),
            (2, None),
        ]
    );

    conn.query_drop("CREATE TEMP TABLE copy_in_zero_columns ()")
        .await?;
    let rows = conn
        .copy_in(
            "COPY copy_in_zero_columns FROM STDIN (FORMAT binary)",
            async |copy| {
                copy.push(()).await?;
                copy.push(()).await
            },
        )
        .await?;
    assert_eq!(rows, 2);
    let counts: Vec<(i64,)> = conn
        .query_collect("SELECT count(*) FROM copy_in_zero_columns")
        .await?;
    assert_eq!(counts, [(2,)]);
    assert_usable(&mut conn).await
}

#[tokio::test]
async fn no_pushed_rows_inserts_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    for sql in [COPY_BINARY, COPY_TEXT] {
        for _ in 0..2 {
            let rows = conn.copy_in(sql, async |_copy| Ok::<_, Error>(())).await?;
            assert_eq!(rows, 0, "{sql}");
            assert_usable_and_unchanged(&mut conn).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn many_rows_are_inserted_completely() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| {
            for id in 1..=200_000_i32 {
                copy.push((id, format!("x{id}"))).await?;
            }
            Ok::<_, Error>(())
        })
        .await?;
    assert_eq!(rows, 200_000);
    assert_usable(&mut conn).await?;

    let matching: Vec<(i64,)> = conn
        .query_collect(
            "SELECT count(*) FROM copy_in_test WHERE id BETWEEN 1 AND 200000 AND name = 'x' || id",
        )
        .await?;
    assert_eq!(matching, [(200_000,)]);
    let first_and_last: Vec<(i32, String)> = conn
        .query_collect("SELECT id, name FROM copy_in_test WHERE id IN (1, 200000) ORDER BY id")
        .await?;
    assert_eq!(
        first_and_last,
        [(1, "x1".to_string()), (200_000, "x200000".to_string())]
    );
    assert_usable(&mut conn).await
}

#[tokio::test]
async fn rows_around_and_above_the_flush_threshold_are_inserted() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;
    let lengths = [65_400_i32, 65_500, 1 << 16, 1, 5_000_000, 0, 1 << 17];

    for length in lengths {
        let name = "x".repeat(length as usize);
        let rows = conn
            .copy_in(COPY_BINARY, async |copy| {
                copy.push((length + 1, name.as_str())).await
            })
            .await?;
        assert_eq!(rows, 1, "{length}");
        assert_usable(&mut conn).await?;
    }

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| {
            for length in lengths {
                copy.push((-length - 1, "x".repeat(length as usize)))
                    .await?;
            }
            Ok::<_, Error>(())
        })
        .await?;
    assert_eq!(rows, 7);
    assert_usable(&mut conn).await?;

    let matching: Vec<(i64,)> = conn
        .query_collect(
            "SELECT count(*) FROM copy_in_test WHERE id <> 0 AND name = repeat('x', abs(id) - 1)",
        )
        .await?;
    assert_eq!(matching, [(14,)]);
    Ok(())
}

#[tokio::test]
async fn closure_error_is_returned_and_inserts_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    for pushed_rows in [0, 1, 20_000] {
        let result = conn
            .copy_in(COPY_BINARY, async |copy| {
                for id in 1..=pushed_rows {
                    copy.push((id, "x")).await?;
                }
                Err(CopyError::Stopped)
            })
            .await;
        assert!(
            matches!(result, Err(CopyError::Stopped)),
            "{pushed_rows}: {result:?}"
        );
        assert_usable_and_unchanged(&mut conn).await?;
    }

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((0_i32, "duplicate")).await?;
            Err(CopyError::Stopped)
        })
        .await;
    assert!(matches!(result, Err(CopyError::Stopped)), "{result:?}");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in("COPY nope FROM STDIN", async |_copy| {
            Err(CopyError::Stopped)
        })
        .await;
    assert!(
        matches!(&result, Err(CopyError::Library(error)) if error.sqlstate_code() == Some("42P01")),
        "{result:?}"
    );
    assert_usable_and_unchanged(&mut conn).await
}

#[tokio::test]
async fn rows_rejected_by_the_server_insert_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((1_i32, "one")).await?;
            copy.push((1_i32, "duplicate")).await
        })
        .await;
    assert_server_error(&result, "23505");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            for id in 0..200_000_i32 {
                copy.push((id, "x")).await?;
            }
            Ok(())
        })
        .await;
    assert_server_error(&result, "23505");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((600_000_i64, "x")).await
        })
        .await;
    assert_server_error(&result, "22P03");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((None::<i32>, "x")).await
        })
        .await;
    assert_server_error(&result, "23502");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| copy.push((1_i32, "a\0b")).await)
        .await;
    assert_server_error(&result, "22021");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| copy.push(()).await)
        .await;
    assert_server_error(&result, "22P04");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| copy.push((1_i32,)).await)
        .await;
    assert_server_error(&result, "22P04");
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((1_i32, "one", "extra")).await
        })
        .await;
    assert_server_error(&result, "22P04");
    assert_usable_and_unchanged(&mut conn).await
}

#[tokio::test]
async fn field_count_must_match_the_first_row() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((700_000_i32, "a")).await?;
            let result = copy.push((700_001_i32,)).await;
            assert!(matches!(&result, Err(Error::InvalidUsage(_))), "{result:?}");
            result
        })
        .await;
    assert_invalid_usage(
        &result,
        "row has 1 fields, but the first row had 2",
        "fewer fields",
    );
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((700_000_i32, "a")).await?;
            copy.push((700_001_i32, "b", "extra")).await
        })
        .await;
    assert_invalid_usage(
        &result,
        "row has 3 fields, but the first row had 2",
        "more fields",
    );
    assert_usable_and_unchanged(&mut conn).await
}

#[tokio::test]
async fn later_rows_are_encoded_with_the_first_row_oids() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((1_i32, "one")).await?;
            copy.push((2_i64, "two")).await
        })
        .await?;
    assert_eq!(rows, 2);
    assert_usable(&mut conn).await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((3_i32, "three")).await?;
            copy.push((i64::from(i32::MAX), "max")).await?;
            copy.push((i64::from(i32::MIN), "min")).await?;
            copy.push((4_i16, "four")).await
        })
        .await?;
    assert_eq!(rows, 4);
    assert_usable(&mut conn).await?;

    let rows = read_table(&mut conn).await?;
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

#[tokio::test]
async fn later_row_not_encodable_with_the_first_row_oids_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    for id in [
        i64::from(i32::MAX) + 1,
        i64::from(i32::MIN) - 1,
        i64::MAX,
        i64::MIN,
    ] {
        let mut push_failed = false;
        let result = conn
            .copy_in(COPY_BINARY, async |copy| {
                copy.push((1_i32, "one")).await?;
                let result = copy.push((id, "two")).await;
                push_failed = result.is_err();
                result
            })
            .await;
        assert!(push_failed, "{id}");
        assert!(result.is_err(), "{id}: {result:?}");
        assert_usable_and_unchanged(&mut conn).await?;
    }

    let mut push_failed = false;
    let result = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((1_i32, "one")).await?;
            let result = copy.push(("2", "two")).await;
            push_failed = result.is_err();
            result
        })
        .await;
    assert!(push_failed);
    assert!(result.is_err(), "{result:?}");
    assert_usable_and_unchanged(&mut conn).await
}

#[tokio::test]
async fn row_with_discarded_encode_error_is_skipped() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((1_i32, "one")).await?;
            assert!(copy.push((i64::MAX, "too large")).await.is_err());
            assert!(copy.push((2_i32,)).await.is_err());
            assert!(copy.push((2_i32, 2_i32)).await.is_err());
            copy.push((3_i32, "three")).await
        })
        .await?;
    assert_eq!(rows, 2);
    assert_usable(&mut conn).await?;

    let rows = read_table(&mut conn).await?;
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

#[tokio::test]
async fn push_requires_binary_format() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    for sql in [COPY_TEXT, "COPY copy_in_test FROM STDIN (FORMAT csv)"] {
        let mut push_rejected = false;
        let result = conn
            .copy_in(sql, async |copy| {
                let result = copy.push((1_i32, "one")).await;
                push_rejected =
                    matches!(&result, Err(Error::InvalidUsage(message)) if message == NOT_BINARY);
                result
            })
            .await;
        assert!(push_rejected, "{sql}");
        assert_invalid_usage(&result, NOT_BINARY, sql);
        assert_usable_and_unchanged(&mut conn).await?;
    }

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| copy.push((1_i32, "one")).await)
        .await?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn).await
}

#[tokio::test]
async fn sql_other_than_copy_in_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    for sql in [
        "SELECT 1",
        "",
        "SET application_name = 'copy_in_test'",
        "COPY copy_in_test TO STDOUT",
        "SELECT 1; COPY copy_in_test FROM STDIN (FORMAT binary)",
    ] {
        let mut calls = 0;
        let result = conn
            .copy_in(sql, async |copy| {
                calls += 1;
                copy.push((1_i32, "one")).await
            })
            .await;
        assert_invalid_usage(&result, NOT_COPY_IN, sql);
        assert_eq!(calls, 0, "{sql}");
        assert_usable_and_unchanged(&mut conn).await?;
    }

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| copy.push((1_i32, "one")).await)
        .await?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn).await
}

#[tokio::test]
async fn two_copy_in_statements_are_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;
    let sql = format!("{COPY_BINARY}; {COPY_BINARY}");

    for pushed_rows in [0, 1] {
        let mut calls = 0;
        let result = conn
            .copy_in(&sql, async |copy| {
                calls += 1;
                for id in 1..=pushed_rows {
                    copy.push((id, "x")).await?;
                }
                Ok(())
            })
            .await;
        assert_invalid_usage(&result, NOT_COPY_IN, &sql);
        assert_eq!(calls, 1);
        assert_usable_and_unchanged(&mut conn).await?;
    }
    Ok(())
}

#[tokio::test]
async fn missing_table_returns_server_error() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    for sql in [
        "COPY nope FROM STDIN",
        "COPY nope FROM STDIN (FORMAT binary)",
    ] {
        let mut calls = 0;
        let result = conn
            .copy_in(sql, async |copy| {
                calls += 1;
                copy.push((1_i32, "one")).await
            })
            .await;
        assert_server_error(&result, "42P01");
        assert_eq!(calls, 0, "{sql}");
        assert_usable_and_unchanged(&mut conn).await?;
    }
    Ok(())
}

#[tokio::test]
async fn nul_byte_in_sql_is_rejected() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let mut calls = 0;
    let result = conn
        .copy_in(
            "COPY copy_in_test\0 FROM STDIN (FORMAT binary)",
            async |_copy| {
                calls += 1;
                Ok::<_, Error>(())
            },
        )
        .await;
    assert!(matches!(result, Err(Error::InvalidUsage(_))), "{result:?}");
    assert_eq!(calls, 0);
    assert_usable_and_unchanged(&mut conn).await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| copy.push((1_i32, "one")).await)
        .await?;
    assert_eq!(rows, 1);
    assert_usable(&mut conn).await
}

#[tokio::test]
async fn column_types_round_trip() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop(
        "CREATE TEMP TABLE copy_in_types (position SERIAL, int2 INT2, int4 INT4, int8 INT8, \
         float4 FLOAT4, float8 FLOAT8, bool BOOL, text TEXT, bytea BYTEA)",
    )
    .await?;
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

    let rows = conn
        .copy_in(
            "COPY copy_in_types (int2, int4, int8, float4, float8, bool, text, bytea) \
         FROM STDIN (FORMAT binary)",
            async |copy| {
                for row in &expected {
                    copy.push(row).await?;
                }
                Ok::<_, Error>(())
            },
        )
        .await?;
    assert_eq!(rows, 5);
    assert_usable(&mut conn).await?;

    let select = "SELECT int2, int4, int8, float4, float8, bool, text, bytea \
                  FROM copy_in_types ORDER BY position";
    let rows: Vec<WideRow> = conn.query_collect(select).await?;
    assert_eq!(rows, expected);
    let rows: Vec<WideRow> = conn.exec_collect(select, ()).await?;
    assert_eq!(rows, expected);

    let rows = conn
        .copy_in(
            "COPY copy_in_types (float4, float8) FROM STDIN (FORMAT binary)",
            async |copy| copy.push((f32::NAN, f64::NAN)).await,
        )
        .await?;
    assert_eq!(rows, 1);
    let counts: Vec<(i64,)> = conn
        .query_collect("SELECT count(*) FROM copy_in_types WHERE float4 = 'NaN' AND float8 = 'NaN'")
        .await?;
    assert_eq!(counts, [(1,)]);
    assert_usable(&mut conn).await
}

#[tokio::test]
async fn notices_during_copy_are_accepted() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;
    conn.query_drop(
        "CREATE FUNCTION pg_temp.noisy() RETURNS TRIGGER LANGUAGE plpgsql AS \
         $$ BEGIN RAISE NOTICE 'row %', NEW.id; RETURN NEW; END $$",
    )
    .await?;
    conn.query_drop(
        "CREATE TRIGGER noisy BEFORE INSERT ON copy_in_test \
         FOR EACH ROW EXECUTE FUNCTION pg_temp.noisy()",
    )
    .await?;

    let rows = conn
        .copy_in(COPY_BINARY, async |copy| {
            copy.push((1_i32, "one")).await?;
            copy.push((2_i32, "two")).await
        })
        .await?;
    assert_eq!(rows, 2);
    assert_usable(&mut conn).await?;
    let rows = read_table(&mut conn).await?;
    assert_eq!(rows.len(), 3);
    Ok(())
}

#[tokio::test]
async fn works_inside_transaction() -> Result<(), Error> {
    let mut conn = get_conn_with_table().await?;

    let result = conn
        .transaction(async |conn, _tx| {
            let rows = conn
                .copy_in(COPY_BINARY, async |copy| copy.push((1_i32, "one")).await)
                .await?;
            assert_eq!(rows, 1);
            assert_eq!(conn.transaction_status(), TransactionStatus::InTransaction);
            assert_usable(conn).await?;
            let rows = read_table(conn).await?;
            assert_eq!(rows.len(), 2);
            Err::<(), _>(Error::InvalidUsage("stopped".into()))
        })
        .await;
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
        "{result:?}"
    );
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .transaction(async |conn, _tx| {
            conn.query_drop("INSERT INTO copy_in_test VALUES (1, 'one')")
                .await?;
            let result = conn
                .copy_in(COPY_BINARY, async |copy| {
                    copy.push((1_i32, "duplicate")).await
                })
                .await;
            assert_eq!(conn.transaction_status(), TransactionStatus::Failed);
            assert!(!conn.is_broken());
            let error = conn
                .query_drop("SELECT 1")
                .await
                .expect_err("the transaction is aborted");
            assert_eq!(error.sqlstate_code(), Some("25P02"), "{error}");
            result
        })
        .await;
    assert_server_error(&result, "23505");
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable_and_unchanged(&mut conn).await?;

    let result = conn
        .transaction(async |conn, _tx| {
            let result = conn
                .copy_in(COPY_BINARY, async |copy| {
                    copy.push((1_i32, "one")).await?;
                    Err(CopyError::Stopped)
                })
                .await;
            assert!(matches!(result, Err(CopyError::Stopped)), "{result:?}");
            assert_eq!(conn.transaction_status(), TransactionStatus::Failed);
            Err::<(), _>(Error::InvalidUsage("stopped".into()))
        })
        .await;
    assert!(
        matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
        "{result:?}"
    );
    assert_eq!(conn.transaction_status(), TransactionStatus::Idle);
    assert_usable_and_unchanged(&mut conn).await?;

    conn.transaction(async |conn, _tx| {
        let rows = conn
            .copy_in(COPY_BINARY, async |copy| copy.push((1_i32, "one")).await)
            .await?;
        assert_eq!(rows, 1);
        Ok::<_, Error>(())
    })
    .await?;
    assert_usable(&mut conn).await?;
    let rows = read_table(&mut conn).await?;
    assert_eq!(rows.len(), 2);
    Ok(())
}

#[tokio::test]
async fn terminated_backend_marks_connection_broken() -> Result<(), Error> {
    for discard_push_error in [false, true] {
        let mut conn = get_conn_with_table().await?;
        let mut other_conn = get_conn().await?;
        let backend_ids: Vec<(i32,)> = conn.query_collect("SELECT pg_backend_pid()").await?;

        let result = conn
            .copy_in(COPY_BINARY, async |copy| {
                copy.push((1_i32, "one")).await?;
                for backend_id in &backend_ids {
                    other_conn
                        .exec_drop("SELECT pg_terminate_backend($1, 5000)", backend_id)
                        .await?;
                }
                let mut pushed = Ok(());
                for id in 2..1_000_000_i32 {
                    pushed = copy.push((id, "x")).await;
                    if pushed.is_err() {
                        break;
                    }
                }
                assert!(pushed.is_err());
                let pushed_again = copy.push((2_i32, "x")).await;
                assert!(
                    matches!(pushed_again, Err(Error::ConnectionBroken)),
                    "{pushed_again:?}"
                );
                match discard_push_error {
                    true => Ok(()),
                    false => pushed,
                }
            })
            .await;
        match discard_push_error {
            true => assert_invalid_usage(&result, DISCARDED_PUSH_ERROR, "discarded"),
            false => assert!(
                matches!(&result, Err(error) if error.is_connection_broken()),
                "{result:?}"
            ),
        }
        assert!(conn.is_broken());

        let result = conn
            .copy_in(COPY_BINARY, async |_copy| Ok::<_, Error>(()))
            .await;
        assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
        assert_usable(&mut other_conn).await?;
    }
    Ok(())
}

#[tokio::test]
async fn cancelled_copy_marks_connection_broken() -> Result<(), Error> {
    for pushed_rows in [0, 1, 20_000] {
        let mut conn = get_conn_with_table().await?;
        let mut pushed = 0;

        let cancelled = tokio::time::timeout(
            Duration::from_millis(500),
            conn.copy_in(COPY_BINARY, async |copy| {
                for id in 1..=pushed_rows {
                    copy.push((id, "x")).await?;
                    pushed += 1;
                }
                pending::<Result<(), Error>>().await
            }),
        )
        .await;
        assert!(cancelled.is_err(), "{cancelled:?}");
        assert_eq!(pushed, pushed_rows);
        assert!(conn.is_broken());

        let result = conn
            .copy_in(COPY_BINARY, async |_copy| Ok::<_, Error>(()))
            .await;
        assert!(matches!(result, Err(Error::ConnectionBroken)), "{result:?}");
    }
    Ok(())
}

async fn get_conn_with_empty_table() -> Result<Conn, Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE t (a INT4, b TEXT)")
        .await?;
    Ok(conn)
}

async fn assert_usable_with_rows(
    conn: &mut Conn,
    expected: &[(i32, Option<&str>)],
) -> Result<(), Error> {
    assert_usable(conn).await?;
    let rows: Vec<(i32, Option<String>)> =
        conn.query_collect("SELECT a, b FROM t ORDER BY a").await?;
    let rows: Vec<(i32, Option<&str>)> = rows.iter().map(|(a, b)| (*a, b.as_deref())).collect();
    assert_eq!(rows, expected);
    Ok(())
}

#[tokio::test]
async fn pushed_bytes_may_split_rows() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table().await?;

    let rows = conn
        .copy_in("COPY t FROM STDIN (FORMAT csv)", async |copy| {
            copy.push_bytes(b"1,one\n2,").await?;
            copy.push_bytes(b"two\n").await?;
            copy.push_bytes(b"").await
        })
        .await?;
    assert_eq!(rows, 2);
    assert_usable_with_rows(&mut conn, &[(1, Some("one")), (2, Some("two"))]).await
}

#[tokio::test]
async fn large_bytes_in_one_push_are_inserted_completely() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table().await?;
    let lines: String = (0..200_000).map(|i| format!("{i}\trow {i}\n")).collect();
    assert_eq!(lines.len(), 3_377_780);

    let rows = conn
        .copy_in("COPY t FROM STDIN", async |copy| {
            copy.push_bytes(lines.as_bytes()).await
        })
        .await?;
    assert_eq!(rows, 200_000);
    assert_usable(&mut conn).await?;

    let counts: Vec<(i64, i64)> = conn
        .query_collect("SELECT count(*), count(DISTINCT a) FILTER (WHERE b = 'row ' || a) FROM t")
        .await?;
    assert_eq!(counts, [(200_000, 200_000)]);
    Ok(())
}

#[tokio::test]
async fn binary_copy_out_bytes_round_trip_in_small_chunks() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table().await?;
    let expected = [
        (1, Some("one")),
        (2, None),
        (3, Some("")),
        (4, Some("four")),
    ];
    conn.query_drop("INSERT INTO t VALUES (1, 'one'), (2, NULL), (3, ''), (4, 'four')")
        .await?;

    let mut bytes = Vec::new();
    let rows = conn
        .copy_out("COPY t TO STDOUT (FORMAT binary)", async |copy| {
            while let Some(chunk) = copy.read_row_bytes().await? {
                bytes.extend_from_slice(chunk);
            }
            Ok::<_, Error>(())
        })
        .await?;
    assert_eq!(rows, 4);
    assert_usable_with_rows(&mut conn, &expected).await?;

    conn.query_drop("TRUNCATE t").await?;
    assert_usable_with_rows(&mut conn, &[]).await?;

    let rows = conn
        .copy_in("COPY t FROM STDIN (FORMAT binary)", async |copy| {
            for chunk in bytes.chunks(7) {
                copy.push_bytes(chunk).await?;
            }
            Ok::<_, Error>(())
        })
        .await?;
    assert_eq!(rows, 4);
    assert_usable_with_rows(&mut conn, &expected).await
}

#[tokio::test]
async fn push_and_push_bytes_cannot_be_mixed() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table().await?;

    let result = conn
        .copy_in("COPY t FROM STDIN (FORMAT binary)", async |copy| {
            copy.push((1_i32, "a")).await?;
            copy.push_bytes(b"x").await
        })
        .await;
    assert_invalid_usage(
        &result,
        "CopyIn::push_bytes cannot follow CopyIn::push",
        "push_bytes after push",
    );
    assert_usable_with_rows(&mut conn, &[]).await?;

    let result = conn
        .copy_in("COPY t FROM STDIN (FORMAT binary)", async |copy| {
            copy.push_bytes(b"x").await?;
            copy.push((1_i32, "a")).await
        })
        .await;
    assert_invalid_usage(
        &result,
        "CopyIn::push cannot follow CopyIn::push_bytes",
        "push after push_bytes",
    );
    assert_usable_with_rows(&mut conn, &[]).await
}

#[tokio::test]
async fn malformed_pushed_bytes_insert_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table().await?;

    let result = conn
        .copy_in("COPY t FROM STDIN (FORMAT csv)", async |copy| {
            copy.push_bytes(b"notanumber,x\n").await
        })
        .await;
    assert_server_error(&result, "22P02");
    assert_usable_with_rows(&mut conn, &[]).await
}

#[tokio::test]
async fn closure_error_after_push_bytes_inserts_nothing() -> Result<(), Error> {
    let mut conn = get_conn_with_empty_table().await?;

    let result = conn
        .copy_in("COPY t FROM STDIN (FORMAT csv)", async |copy| {
            copy.push_bytes(b"1,one\n").await?;
            Err(CopyError::Stopped)
        })
        .await;
    assert!(matches!(result, Err(CopyError::Stopped)), "{result:?}");
    assert_usable_with_rows(&mut conn, &[]).await
}
