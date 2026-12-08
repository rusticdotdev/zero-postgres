//! Integration tests for the async Pipeline API (compio).

#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use zero_postgres::Error;
use zero_postgres::compio::Conn;

async fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

async fn verify_connection(conn: &mut Conn) -> Result<(), Error> {
    let result: Vec<(i32,)> = conn.query_collect("SELECT 7919").await?;
    assert_eq!(result[0].0, 7919);
    Ok(())
}

#[compio::test]
async fn pipeline_exec() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int as num, $2::text as txt", (42, "hello"))?;
            p.sync().await?;
            let rows: Vec<(i32, String)> = p.read_collect().await?;
            Ok(rows)
        })
        .await?;

    assert_eq!(result.len(), 1);
    assert_eq!(result[0], (42, "hello".to_string()));
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_multiple_execs() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2, r3) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;
            p.exec("SELECT $1::int", (3,))?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;
            let r3: Vec<(i32,)> = p.read_collect().await?;

            Ok((r1, r2, r3))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_no_rows() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result: Vec<(i32,)> = conn
        .pipeline(async |p| {
            p.exec("SELECT 1 WHERE false", ())?;
            p.sync().await?;
            p.read_collect().await
        })
        .await?;

    assert!(result.is_empty());
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_multiple_rows() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result: Vec<(i32,)> = conn
        .pipeline(async |p| {
            p.exec("SELECT * FROM (VALUES (1), (2), (3)) AS t(n)", ())?;
            p.sync().await?;
            p.read_collect().await
        })
        .await?;

    assert_eq!(result, vec![(1,), (2,), (3,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_with_prepared() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT $1::int * 2").await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec(&stmt, (5,))?;
            p.exec(&stmt, (10,))?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            Ok((r1, r2))
        })
        .await?;

    assert_eq!(r1, vec![(10,)]);
    assert_eq!(r2, vec![(20,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_read_without_queued_statement() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (before_exec, rows, after_read) = conn
        .pipeline(async |p| {
            let before_exec = p.read_drop().await;
            p.exec("SELECT 1", ())?;
            let rows: Vec<(i32,)> = p.read_collect().await?;
            let after_read = p.read_drop().await;
            Ok((before_exec, rows, after_read))
        })
        .await?;

    assert!(
        matches!(before_exec, Err(Error::InvalidUsage(_))),
        "{before_exec:?}"
    );
    assert_eq!(rows, [(1,)]);
    assert!(
        matches!(after_read, Err(Error::InvalidUsage(_))),
        "{after_read:?}"
    );
    assert!(!conn.is_broken());
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_sql_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;

            p.sync().await?;

            let result: Result<Vec<(i32,)>, _> = p.read_collect().await;
            assert!(result.is_err());
            let err = result.unwrap_err();
            assert!(
                err.to_string().contains("division by zero"),
                "Expected 'division by zero' error, got: {}",
                err
            );

            Ok(())
        })
        .await;

    result?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_aborted_state() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 1", ())?;
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT 2", ())?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            assert_eq!(r1, vec![(1,)]);

            let result: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result.unwrap_err();

            let result3: Result<Vec<(i32,)>, _> = p.read_collect().await;
            assert!(result3.is_err());
            let err = result3.unwrap_err();
            assert!(
                err.to_string().contains("aborted"),
                "Expected 'aborted' error, got: {}",
                err
            );

            Ok(())
        })
        .await;

    result?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_insert() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.query_drop("DROP TABLE IF EXISTS _pipeline_insert_test_compio")
        .await?;
    conn.query_drop("CREATE TEMP TABLE _pipeline_insert_test_compio (id int, name text)")
        .await?;

    conn.pipeline(async |p| {
        p.exec(
            "INSERT INTO _pipeline_insert_test_compio VALUES ($1, $2)",
            (1, "alice"),
        )?;
        p.exec(
            "INSERT INTO _pipeline_insert_test_compio VALUES ($1, $2)",
            (2, "bob"),
        )?;

        p.sync().await?;

        p.read_drop().await?;
        p.read_drop().await?;

        Ok(())
    })
    .await?;

    let rows: Vec<(i32, String)> = conn
        .query_collect("SELECT id, name FROM _pipeline_insert_test_compio ORDER BY id")
        .await?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], (1, "alice".to_string()));
    assert_eq!(rows[1], (2, "bob".to_string()));
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_insert_returning() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.query_drop("DROP TABLE IF EXISTS _pipeline_returning_test_compio")
        .await?;
    conn.query_drop(
        "CREATE TEMP TABLE _pipeline_returning_test_compio (id serial PRIMARY KEY, name text)",
    )
    .await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec(
                "INSERT INTO _pipeline_returning_test_compio (name) VALUES ($1) RETURNING id",
                ("alice",),
            )?;
            p.exec(
                "INSERT INTO _pipeline_returning_test_compio (name) VALUES ($1) RETURNING id",
                ("bob",),
            )?;

            p.sync().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            Ok((r1, r2))
        })
        .await?;

    assert_eq!(r1.len(), 1);
    assert_eq!(r2.len(), 1);
    assert!(r1[0].0 < r2[0].0);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_empty() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.pipeline(async |p| {
        p.sync().await?;
        Ok(())
    })
    .await?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_pending_count() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    conn.pipeline(async |p| {
        assert_eq!(p.pending_count(), 0);

        p.exec("SELECT 1", ())?;
        assert_eq!(p.pending_count(), 1);

        p.exec("SELECT 2", ())?;
        assert_eq!(p.pending_count(), 2);

        p.sync().await?;

        let _: Vec<(i32,)> = p.read_collect().await?;
        assert_eq!(p.pending_count(), 1);

        let _: Vec<(i32,)> = p.read_collect().await?;
        assert_eq!(p.pending_count(), 0);

        Ok(())
    })
    .await?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_read_first() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 42::int", ())?;
            p.sync().await?;
            p.read_first::<(i32,)>().await
        })
        .await?;

    assert_eq!(result, Some((42,)));
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_read_first_empty() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT 1 WHERE false", ())?;
            p.sync().await?;
            p.read_first::<(i32,)>().await
        })
        .await?;

    assert_eq!(result, None);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_auto_sync_basic() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;
            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;
            Ok((r1, r2))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_interleaved_exec_read() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2, r3, r4) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            p.exec("SELECT $1::int", (3,))?;
            p.exec("SELECT $1::int", (4,))?;

            let r3: Vec<(i32,)> = p.read_collect().await?;
            let r4: Vec<(i32,)> = p.read_collect().await?;

            Ok((r1, r2, r3, r4))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    assert_eq!(r4, vec![(4,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_partial_read_then_exec() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2, r3, r4, r5) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;
            p.exec("SELECT $1::int", (3,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;

            p.exec("SELECT $1::int", (4,))?;
            p.exec("SELECT $1::int", (5,))?;

            let r2: Vec<(i32,)> = p.read_collect().await?;
            let r3: Vec<(i32,)> = p.read_collect().await?;
            let r4: Vec<(i32,)> = p.read_collect().await?;
            let r5: Vec<(i32,)> = p.read_collect().await?;

            Ok((r1, r2, r3, r4, r5))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    assert_eq!(r3, vec![(3,)]);
    assert_eq!(r4, vec![(4,)]);
    assert_eq!(r5, vec![(5,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_multiple_batches_with_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            assert_eq!(r1, vec![(1,)]);
            assert_eq!(r2, vec![(2,)]);

            p.exec("SELECT $1::int", (3,))?;
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT $1::int", (5,))?;

            let r3: Vec<(i32,)> = p.read_collect().await?;
            assert_eq!(r3, vec![(3,)]);

            let result4: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result4.unwrap_err();

            let result5: Result<Vec<(i32,)>, _> = p.read_collect().await;
            assert!(result5.is_err());
            assert!(result5.unwrap_err().to_string().contains("aborted"));

            Ok(())
        })
        .await;

    result?;
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_error_recovery_new_batch() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let _ = conn
        .pipeline(async |p| {
            p.exec("SELECT 1/0", ())?;
            let _: Result<Vec<(i32,)>, _> = p.read_collect().await;
            Ok(())
        })
        .await;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (100,))?;
            let r1: Vec<(i32,)> = p.read_collect().await?;
            Ok(r1)
        })
        .await?;

    assert_eq!(result, vec![(100,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_explicit_flush() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r2) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT $1::int", (2,))?;

            p.flush().await?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            let r2: Vec<(i32,)> = p.read_collect().await?;

            Ok((r1, r2))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r2, vec![(2,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_complex_interleave() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let results = conn
        .pipeline(async |p| {
            let mut results = Vec::new();

            for i in 1..=5 {
                p.exec("SELECT $1::int", (i,))?;
                let r: Vec<(i32,)> = p.read_collect().await?;
                results.push(r[0].0);
            }

            Ok(results)
        })
        .await?;

    assert_eq!(results, vec![1, 2, 3, 4, 5]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_continue_after_error_batch() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let (r1, r4, r5) = conn
        .pipeline(async |p| {
            p.exec("SELECT $1::int", (1,))?;
            p.exec("SELECT 1/0", ())?;
            p.exec("SELECT $1::int", (3,))?;

            let r1: Vec<(i32,)> = p.read_collect().await?;
            assert_eq!(r1, vec![(1,)]);

            let result2: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result2.unwrap_err();

            let result3: Result<Vec<(i32,)>, _> = p.read_collect().await;
            result3.unwrap_err();

            p.exec("SELECT $1::int", (4,))?;
            p.exec("SELECT $1::int", (5,))?;

            let r4: Vec<(i32,)> = p.read_collect().await?;
            let r5: Vec<(i32,)> = p.read_collect().await?;

            Ok((r1, r4, r5))
        })
        .await?;

    assert_eq!(r1, vec![(1,)]);
    assert_eq!(r4, vec![(4,)]);
    assert_eq!(r5, vec![(5,)]);
    verify_connection(&mut conn).await?;
    Ok(())
}

#[compio::test]
async fn pipeline_terminated_backend_returns_server_fatal_error() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let result = conn
        .pipeline(async |p| {
            p.exec("SELECT pg_terminate_backend(pg_backend_pid())", ())?;
            Ok(p.read_drop().await)
        })
        .await?;

    assert!(
        matches!(&result, Err(Error::Server(server)) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());
    Ok(())
}
