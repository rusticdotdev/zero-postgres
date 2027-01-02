//! Tests for async exec_portal and UnnamedPortal (compio)

#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use zero_postgres::Error;
use zero_postgres::compio::Conn;
use zero_postgres::handler::{CollectHandler, DropHandler};

const ROW_COUNTS_PER_EXEC: [(i32, u32, &[u64]); 8] = [
    (0, 0, &[0, 0]),
    (5, 0, &[5, 0, 0]),
    (0, 3, &[0, 0]),
    (2, 3, &[2, 0, 0]),
    (3, 3, &[3, 0, 0]),
    (4, 3, &[3, 1, 0, 0]),
    (6, 3, &[3, 3, 0, 0]),
    (7, 3, &[3, 3, 1, 0, 0]),
];

async fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

#[compio::test]
async fn exec_portal_basic() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT generate_series(1, 5) as n").await?;

    let total: i32 = conn
        .exec_portal(&stmt, (), async |portal| {
            let mut handler = CollectHandler::new();
            assert_eq!(portal.exec(0, &mut handler).await?, 5);
            let rows: Vec<(i32,)> = handler.into_rows();
            Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
        })
        .await?;

    assert_eq!(total, 15);
    Ok(())
}

#[compio::test]
async fn exec_portal_batched() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT generate_series(1, $1) as n").await?;

    for (row_total, max_rows, expected_row_counts) in ROW_COUNTS_PER_EXEC {
        let (rows, row_counts) = conn
            .exec_portal(&stmt, (row_total,), async |portal| {
                let mut handler = CollectHandler::<(i32,)>::new();
                let mut row_counts = Vec::new();
                for _ in expected_row_counts {
                    row_counts.push(portal.exec(max_rows, &mut handler).await?);
                }
                Ok::<_, Error>((handler.into_rows(), row_counts))
            })
            .await?;

        assert_eq!(row_counts, expected_row_counts);
        assert!(rows.into_iter().map(|(n,)| n).eq(1..=row_total));
    }
    Ok(())
}

#[compio::test]
async fn exec_portal_empty_result() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT 1 WHERE false").await?;

    let row_count: usize = conn
        .exec_portal(&stmt, (), async |portal| {
            let mut handler = CollectHandler::new();
            assert_eq!(portal.exec(0, &mut handler).await?, 0);
            let rows: Vec<(i32,)> = handler.into_rows();
            Ok::<_, Error>(rows.len())
        })
        .await?;

    assert_eq!(row_count, 0);
    Ok(())
}

#[compio::test]
async fn exec_portal_with_params() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT generate_series(1, $1) as n").await?;

    let total: i32 = conn
        .exec_portal(&stmt, (5i32,), async |portal| {
            let mut handler = CollectHandler::new();
            portal.exec(0, &mut handler).await?;
            let rows: Vec<(i32,)> = handler.into_rows();
            Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
        })
        .await?;

    assert_eq!(total, 15);
    Ok(())
}

#[compio::test]
async fn exec_portal_closure_returns_value() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT 42 as answer").await?;

    let answer: i32 = conn
        .exec_portal(&stmt, (), async |portal| {
            let mut handler = CollectHandler::new();
            portal.exec(0, &mut handler).await?;
            let rows: Vec<(i32,)> = handler.into_rows();
            Ok::<_, Error>(rows[0].0)
        })
        .await?;

    assert_eq!(answer, 42);
    Ok(())
}

#[compio::test]
async fn exec_portal_with_raw_sql() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let total: i32 = conn
        .exec_portal("SELECT generate_series(1, 5) as n", (), async |portal| {
            let mut handler = CollectHandler::new();
            portal.exec(0, &mut handler).await?;
            let rows: Vec<(i32,)> = handler.into_rows();
            Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
        })
        .await?;

    assert_eq!(total, 15);
    Ok(())
}

#[compio::test]
async fn exec_portal_with_raw_sql_and_params() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let total: i32 = conn
        .exec_portal(
            "SELECT generate_series(1, $1) as n",
            (5i32,),
            async |portal| {
                let mut handler = CollectHandler::new();
                portal.exec(0, &mut handler).await?;
                let rows: Vec<(i32,)> = handler.into_rows();
                Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
            },
        )
        .await?;

    assert_eq!(total, 15);
    Ok(())
}

#[compio::test]
async fn exec_portal_raw_sql_batched() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let batches = conn
        .exec_portal("SELECT generate_series(1, 10) as n", (), async |portal| {
            let mut batches = Vec::new();
            let mut handler = CollectHandler::<(i32,)>::new();
            while portal.exec(3, &mut handler).await? > 0 {
                batches.push(handler.into_rows());
                handler = CollectHandler::new();
            }
            Ok::<_, Error>(batches)
        })
        .await?;

    assert_eq!(
        batches,
        [
            vec![(1,), (2,), (3,)],
            vec![(4,), (5,), (6,)],
            vec![(7,), (8,), (9,)],
            vec![(10,)],
        ]
    );
    Ok(())
}

#[compio::test]
async fn exec_portal_foreach_basic() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT generate_series(1, 5) as n").await?;

    let total: i32 = conn
        .exec_portal(&stmt, (), async |portal| {
            let mut sum = 0i32;
            let row_count = portal
                .exec_foreach(0, |row: (i32,)| {
                    sum += row.0;
                    Ok::<_, Error>(())
                })
                .await?;
            assert_eq!(row_count, 5);
            Ok::<_, Error>(sum)
        })
        .await?;

    assert_eq!(total, 15); // 1+2+3+4+5
    Ok(())
}

#[compio::test]
async fn exec_portal_foreach_batched() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let stmt = conn.prepare("SELECT generate_series(1, $1) as n").await?;

    for (row_total, max_rows, expected_row_counts) in ROW_COUNTS_PER_EXEC {
        let (rows, row_counts) = conn
            .exec_portal(&stmt, (row_total,), async |portal| {
                let mut rows = Vec::new();
                let mut row_counts = Vec::new();
                for _ in expected_row_counts {
                    let row_count = portal
                        .exec_foreach(max_rows, |row: (i32,)| {
                            rows.push(row.0);
                            Ok::<_, Error>(())
                        })
                        .await?;
                    row_counts.push(row_count);
                }
                Ok::<_, Error>((rows, row_counts))
            })
            .await?;

        assert_eq!(row_counts, expected_row_counts);
        assert!(rows.into_iter().eq(1..=row_total));
    }
    Ok(())
}

#[compio::test]
async fn exec_portal_empty_query() -> Result<(), Error> {
    let mut conn = get_conn().await?;

    let rows: Vec<(i32,)> = conn
        .exec_portal("", (), async |portal| {
            let mut handler = CollectHandler::new();
            assert_eq!(portal.exec(0, &mut handler).await?, 0);
            Ok::<_, Error>(handler.into_rows())
        })
        .await?;

    assert!(rows.is_empty());
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 1").await?;
    assert_eq!(rows, [(1,)]);
    Ok(())
}

#[compio::test]
async fn exec_portal_insert_without_returning() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    conn.query_drop("CREATE TEMP TABLE portal_insert (id int4)")
        .await?;

    let mut handler = DropHandler::new();
    let row_count = conn
        .exec_portal(
            "INSERT INTO portal_insert VALUES (1), (2)",
            (),
            async |portal| portal.exec(1, &mut handler).await,
        )
        .await?;

    assert_eq!(row_count, 0);
    assert_eq!(handler.rows_affected(), Some(2));
    let rows: Vec<(i32,)> = conn.query_collect("SELECT id FROM portal_insert").await?;
    assert_eq!(rows, [(1,), (2,)]);
    Ok(())
}
