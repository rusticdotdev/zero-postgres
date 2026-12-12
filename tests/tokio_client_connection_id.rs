//! Tests for rejecting prepared statements and portals from another connection

#![cfg(feature = "tokio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::sync::Arc;
use zero_postgres::handler::CollectHandler;
use zero_postgres::tokio::{Conn, Pool};
use zero_postgres::{Error, Opts, PreparedStatement};

async fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

fn test_opts() -> Result<Opts, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Opts::try_from(db_url.as_str())
}

async fn assert_usable(
    conn: &mut Conn,
    stmt: &PreparedStatement,
    expected: i32,
) -> Result<(), Error> {
    assert!(!conn.is_broken());
    let row: Option<(i32,)> = conn.exec_first(stmt, ()).await?;
    assert_eq!(row, Some((expected,)));
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7919").await?;
    assert_eq!(rows, vec![(7919,)]);
    Ok(())
}

async fn setup() -> Result<(Conn, Conn, PreparedStatement, PreparedStatement), Error> {
    let mut a = get_conn().await?;
    let mut b = get_conn().await?;
    let stmt_a = a.prepare("SELECT 1").await?;
    let stmt_b = b.prepare("SELECT 2").await?;
    assert_ne!(stmt_a.wire_name(), stmt_b.wire_name());
    Ok((a, b, stmt_a, stmt_b))
}

async fn finish(
    mut a: Conn,
    mut b: Conn,
    stmt_a: &PreparedStatement,
    stmt_b: &PreparedStatement,
) -> Result<(), Error> {
    assert_usable(&mut b, stmt_b, 2).await?;
    assert_usable(&mut a, stmt_a, 1).await?;
    assert!(matches!(
        a.exec_drop(stmt_b, ()).await,
        Err(Error::InvalidUsage(_))
    ));
    a.close_statement(stmt_a).await?;
    b.close_statement(stmt_b).await?;
    let rows: Vec<(i32,)> = a.query_collect("SELECT 1").await?;
    assert_eq!(rows, vec![(1,)]);
    let rows: Vec<(i32,)> = b.query_collect("SELECT 2").await?;
    assert_eq!(rows, vec![(2,)]);
    Ok(())
}

#[tokio::test]
async fn foreign_statement_rejected_by_exec() -> Result<(), Error> {
    let (a, mut b, stmt_a, stmt_b) = setup().await?;

    assert!(matches!(
        b.exec_collect::<(i32,), _, _>(&stmt_a, ()).await,
        Err(Error::InvalidUsage(_))
    ));
    assert_usable(&mut b, &stmt_b, 2).await?;

    assert!(matches!(
        b.exec_first::<(i32,), _, _>(&stmt_a, ()).await,
        Err(Error::InvalidUsage(_))
    ));
    assert!(matches!(
        b.exec_drop(&stmt_a, ()).await,
        Err(Error::InvalidUsage(_))
    ));
    let mut seen = 0;
    let result = b
        .exec_foreach(&stmt_a, (), |_: (i32,)| {
            seen += 1;
            Ok::<_, Error>(())
        })
        .await;
    assert!(matches!(result, Err(Error::InvalidUsage(_))));
    assert_eq!(seen, 0);
    let mut handler = CollectHandler::<(i32,)>::new();
    assert!(matches!(
        b.exec(&stmt_a, (), &mut handler).await,
        Err(Error::InvalidUsage(_))
    ));
    assert!(handler.into_rows().is_empty());

    finish(a, b, &stmt_a, &stmt_b).await
}

#[tokio::test]
async fn foreign_statement_rejected_by_exec_batch() -> Result<(), Error> {
    let (a, mut b, stmt_a, stmt_b) = setup().await?;

    assert!(matches!(
        b.exec_batch(&stmt_a, &[(), ()]).await,
        Err(Error::InvalidUsage(_))
    ));
    assert_usable(&mut b, &stmt_b, 2).await?;

    assert!(matches!(
        b.exec_batch_chunked(&stmt_a, &[(), (), ()], 1).await,
        Err(Error::InvalidUsage(_))
    ));

    finish(a, b, &stmt_a, &stmt_b).await
}

#[tokio::test]
async fn foreign_statement_rejected_by_exec_portal_and_close() -> Result<(), Error> {
    let (a, mut b, stmt_a, stmt_b) = setup().await?;

    let mut called = false;
    let result = b
        .exec_portal(&stmt_a, (), async |_portal| {
            called = true;
            Ok::<_, Error>(())
        })
        .await;
    assert!(matches!(result, Err(Error::InvalidUsage(_))));
    assert!(!called);
    assert_usable(&mut b, &stmt_b, 2).await?;

    assert!(matches!(
        b.close_statement(&stmt_a).await,
        Err(Error::InvalidUsage(_))
    ));

    finish(a, b, &stmt_a, &stmt_b).await
}

#[tokio::test]
async fn foreign_statement_rejected_by_pipeline() -> Result<(), Error> {
    let (a, mut b, stmt_a, stmt_b) = setup().await?;

    let rows = b
        .pipeline(async |p| {
            assert!(matches!(p.exec(&stmt_a, ()), Err(Error::InvalidUsage(_))));
            assert_eq!(p.pending_count(), 0);
            p.exec(&stmt_b, ())?;
            p.sync().await?;
            p.read_collect::<(i32,)>().await
        })
        .await?;
    assert_eq!(rows, vec![(2,)]);

    finish(a, b, &stmt_a, &stmt_b).await
}

#[tokio::test]
async fn foreign_statement_rejected_by_exec_portal_named() -> Result<(), Error> {
    let (a, mut b, stmt_a, stmt_b) = setup().await?;

    let rows = b
        .transaction(async |conn, tx| {
            assert!(matches!(
                tx.exec_portal_named(conn, &stmt_a, ()).await,
                Err(Error::InvalidUsage(_))
            ));
            let mut portal = tx.exec_portal_named(conn, &stmt_b, ()).await?;
            let rows: Vec<(i32,)> = portal.exec_collect(conn, 0).await?;
            portal.close(conn).await?;
            tx.commit(conn).await?;
            Ok::<_, Error>(rows)
        })
        .await?;
    assert_eq!(rows, vec![(2,)]);
    assert!(!b.in_transaction());

    finish(a, b, &stmt_a, &stmt_b).await
}

#[tokio::test]
async fn foreign_statement_with_params_rejected() -> Result<(), Error> {
    let mut a = get_conn().await?;
    let mut b = get_conn().await?;
    let stmt_a = a.prepare("SELECT $1::int + 100").await?;
    let stmt_b = b.prepare("SELECT $1::int + 200").await?;
    assert_ne!(stmt_a.wire_name(), stmt_b.wire_name());

    assert!(matches!(
        b.exec_first::<(i32,), _, _>(&stmt_a, (1,)).await,
        Err(Error::InvalidUsage(_))
    ));
    assert!(matches!(
        b.exec_batch(&stmt_a, &[(1,), (2,)]).await,
        Err(Error::InvalidUsage(_))
    ));
    let row: Option<(i32,)> = b.exec_first(&stmt_b, (1,)).await?;
    assert_eq!(row, Some((201,)));
    let row: Option<(i32,)> = a.exec_first(&stmt_a, (1,)).await?;
    assert_eq!(row, Some((101,)));
    let row: Option<(i32,)> = b.exec_first("SELECT $1::int + 300", (1,)).await?;
    assert_eq!(row, Some((301,)));
    Ok(())
}

#[tokio::test]
async fn foreign_named_portal_rejected() -> Result<(), Error> {
    let mut b = get_conn().await?;
    let stmt_b = b.prepare("SELECT 2").await?;
    let mut a = get_conn().await?;
    let stmt_a = a.prepare("SELECT generate_series(1, 5)").await?;

    let rows = a
        .transaction(async |conn, tx| {
            let mut portal = tx.exec_portal_named(conn, &stmt_a, ()).await?;
            assert!(matches!(
                portal.exec_collect::<(i32,)>(&mut b, 2).await,
                Err(Error::InvalidUsage(_))
            ));
            assert!(!portal.is_complete());
            assert_usable(&mut b, &stmt_b, 2).await?;

            let mut handler = CollectHandler::<(i32,)>::new();
            assert!(matches!(
                portal.exec(&mut b, 0, &mut handler).await,
                Err(Error::InvalidUsage(_))
            ));
            assert!(handler.into_rows().is_empty());
            let result = portal
                .exec_foreach(&mut b, 0, |_: (i32,)| Ok::<_, Error>(()))
                .await;
            assert!(matches!(result, Err(Error::InvalidUsage(_))));
            assert_usable(&mut b, &stmt_b, 2).await?;

            let mut rows: Vec<(i32,)> = portal.exec_collect(conn, 2).await?;
            assert!(!portal.is_complete());
            rows.extend(portal.exec_collect::<(i32,)>(conn, 0).await?);
            assert!(portal.is_complete());

            let other = tx.exec_portal_named(conn, &stmt_a, ()).await?;
            assert_ne!(other.name(), portal.name());
            assert!(matches!(
                other.close(&mut b).await,
                Err(Error::InvalidUsage(_))
            ));
            assert_usable(&mut b, &stmt_b, 2).await?;

            portal.close(conn).await?;
            let rows_after: Vec<(i32,)> = conn.query_collect("SELECT 42").await?;
            assert_eq!(rows_after, vec![(42,)]);
            tx.commit(conn).await?;
            Ok::<_, Error>(rows)
        })
        .await?;
    assert_eq!(rows, vec![(1,), (2,), (3,), (4,), (5,)]);
    assert!(!a.in_transaction());
    assert_usable(&mut a, &stmt_a, 1).await?;
    assert_usable(&mut b, &stmt_b, 2).await?;
    Ok(())
}

#[tokio::test]
async fn pool_check_in_invalidates_statement() -> Result<(), Error> {
    let mut opts = test_opts()?;
    opts.pool_max_concurrency = Some(1);
    opts.pool_max_idle_conn = 1;
    let pool = Arc::new(Pool::new(opts));

    let mut conn = pool.get().await?;
    let connection_id = conn.connection_id();
    let old_stmt = conn.prepare("SELECT 1").await?;
    let row: Option<(i32,)> = conn.exec_first(&old_stmt, ()).await?;
    assert_eq!(row, Some((1,)));
    drop(conn);

    let mut conn = pool.get().await?;
    assert_eq!(conn.connection_id(), connection_id);
    assert!(matches!(
        conn.exec_first::<(i32,), _, _>(&old_stmt, ()).await,
        Err(Error::InvalidUsage(_))
    ));
    assert!(matches!(
        conn.exec_batch(&old_stmt, &[()]).await,
        Err(Error::InvalidUsage(_))
    ));
    assert!(matches!(
        conn.close_statement(&old_stmt).await,
        Err(Error::InvalidUsage(_))
    ));
    assert!(!conn.is_broken());
    let new_stmt = conn.prepare("SELECT 3").await?;
    assert_ne!(new_stmt.wire_name(), old_stmt.wire_name());
    assert_usable(&mut conn, &new_stmt, 3).await?;
    drop(conn);

    let mut conn = pool.get().await?;
    assert_eq!(conn.connection_id(), connection_id);
    assert!(matches!(
        conn.exec_drop(&new_stmt, ()).await,
        Err(Error::InvalidUsage(_))
    ));
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 4").await?;
    assert_eq!(rows, vec![(4,)]);
    Ok(())
}

#[tokio::test]
async fn prepare_batch_names_distinct() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let stmts = conn
        .prepare_batch(&["SELECT 1", "SELECT 2", "SELECT 3"])
        .await?;
    assert_eq!(stmts.len(), 3);
    assert_ne!(stmts[0].wire_name(), stmts[1].wire_name());
    assert_ne!(stmts[1].wire_name(), stmts[2].wire_name());
    assert_ne!(stmts[0].wire_name(), stmts[2].wire_name());
    let single = conn.prepare("SELECT 4").await?;
    assert!(stmts.iter().all(|s| s.wire_name() != single.wire_name()));

    for (stmt, expected) in stmts.iter().zip([1, 2, 3]) {
        assert_usable(&mut conn, stmt, expected).await?;
    }
    assert_usable(&mut conn, &single, 4).await?;
    for (stmt, expected) in stmts.iter().zip([1, 2, 3]).rev() {
        assert_usable(&mut conn, stmt, expected).await?;
    }

    let mut other = get_conn().await?;
    let other_stmts = other
        .prepare_batch(&["SELECT 5", "SELECT 6", "SELECT 7"])
        .await?;
    for (stmt, other_stmt) in stmts.iter().zip(&other_stmts) {
        assert_ne!(stmt.wire_name(), other_stmt.wire_name());
        assert!(matches!(
            other.exec_drop(stmt, ()).await,
            Err(Error::InvalidUsage(_))
        ));
    }
    for (stmt, expected) in other_stmts.iter().zip([5, 6, 7]) {
        assert_usable(&mut other, stmt, expected).await?;
    }
    Ok(())
}
