#![cfg(feature = "tokio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use zero_postgres::Error;
use zero_postgres::handler::DropHandler;
use zero_postgres::tokio::Conn;

const COPY_IN_REJECTED: &str = "`COPY .. FROM STDIN` requires Conn::copy_in";
const COPY_OUT_REJECTED: &str = "`COPY .. TO STDOUT` requires Conn::copy_out";
const COPY_OUT: &str = "COPY (SELECT generate_series(1, 3)) TO STDOUT";

static NEXT_TABLE: AtomicU32 = AtomicU32::new(0);

async fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

struct Table {
    name: String,
}

impl Table {
    async fn create() -> Result<Self, Error> {
        let name = format!(
            "copy_through_query_tokio_{}_{}",
            std::process::id(),
            NEXT_TABLE.fetch_add(1, Ordering::Relaxed)
        );
        get_conn()
            .await?
            .query_drop(&format!("CREATE TABLE {name} (id INT)"))
            .await?;
        Ok(Self { name })
    }

    fn copy_in(&self) -> String {
        format!("COPY {} FROM STDIN", self.name)
    }

    fn insert(&self) -> String {
        format!("INSERT INTO {} VALUES (1)", self.name)
    }

    fn cases(&self) -> [(String, &'static str); 2] {
        [
            (self.copy_in(), COPY_IN_REJECTED),
            (COPY_OUT.to_string(), COPY_OUT_REJECTED),
        ]
    }

    async fn assert_empty(&self) -> Result<(), Error> {
        let rows: Vec<(i64,)> = get_conn()
            .await?
            .query_collect(&format!("SELECT count(*) FROM {}", self.name))
            .await?;
        assert_eq!(rows, [(0,)]);
        Ok(())
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        let sql = format!("DROP TABLE IF EXISTS {}", self.name);
        let _ = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let Ok(runtime) = runtime {
                runtime.block_on(async {
                    if let Ok(mut conn) = get_conn().await {
                        let _ = conn.query_drop(&sql).await;
                    }
                });
            }
        })
        .join();
    }
}

async fn assert_rejected<T: std::fmt::Debug>(
    conn: &mut Conn,
    result: Result<T, Error>,
    expected: &str,
) {
    assert!(
        matches!(&result, Err(Error::Unsupported(message)) if message == expected),
        "{result:?}"
    );
    assert!(conn.is_broken());
    let next = conn.query_drop("SELECT 1").await;
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
}

async fn assert_broken_after_cleanup(conn: &mut Conn) {
    assert!(conn.is_broken());
    let next = conn.query_drop("SELECT 1").await;
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
}

async fn assert_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    conn.query_drop("SELECT 1").await?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,)).await?;
    assert_eq!(rows, [(7,)]);
    Ok(())
}

#[tokio::test]
async fn query_drop_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let result = conn.query_drop(&sql).await;
        assert_rejected(&mut conn, result, expected).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn query_collect_and_query_first_reject_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let result = conn.query_collect::<(i32,)>(&sql).await;
        assert_rejected(&mut conn, result, expected).await;

        let mut conn = get_conn().await?;
        let result = conn.query_first::<(i32,)>(&sql).await;
        assert_rejected(&mut conn, result, expected).await;

        let mut conn = get_conn().await?;
        let result = conn.query(&sql, &mut DropHandler::new()).await;
        assert_rejected(&mut conn, result, expected).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn multi_statement_query_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let result = conn
            .query_collect::<(i32,)>(&format!("SELECT 1; {sql}"))
            .await;
        assert_rejected(&mut conn, result, expected).await;
    }
    let mut conn = get_conn().await?;
    let result = conn
        .query_drop(&format!(
            "{}; {}; SELECT 2",
            table.insert(),
            table.copy_in()
        ))
        .await;
    assert_rejected(&mut conn, result, COPY_IN_REJECTED).await;
    table.assert_empty().await
}

#[tokio::test]
async fn exec_drop_with_sql_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let result = conn.exec_drop(sql.as_str(), ()).await;
        assert_rejected(&mut conn, result, expected).await;

        let mut conn = get_conn().await?;
        let result = conn.exec_collect::<(i32,), _, _>(sql.as_str(), ()).await;
        assert_rejected(&mut conn, result, expected).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn exec_drop_with_prepared_statement_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let stmt = conn.prepare(&sql).await?;
        conn.query_drop("SELECT 1").await?;
        let result = conn.exec_drop(&stmt, ()).await;
        assert_rejected(&mut conn, result, expected).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn exec_batch_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let result = conn.exec_batch_drop(sql.as_str(), &[(), ()]).await;
        assert_rejected(&mut conn, result, expected).await;

        let mut conn = get_conn().await?;
        let stmt = conn.prepare(&sql).await?;
        let result = conn.exec_batch_drop(&stmt, &[()]).await;
        assert_rejected(&mut conn, result, expected).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn exec_portal_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let result = conn
            .exec_portal(sql.as_str(), (), async |portal| {
                portal.exec(0, &mut DropHandler::new()).await
            })
            .await;
        assert_rejected(&mut conn, result, expected).await;

        let mut conn = get_conn().await?;
        let stmt = conn.prepare(&sql).await?;
        let result = conn
            .exec_portal(&stmt, (), async |portal| {
                portal.exec(1, &mut DropHandler::new()).await
            })
            .await;
        assert_rejected(&mut conn, result, expected).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn named_portal_in_transaction_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let insert = table.insert();
        let result = conn
            .transaction(async |conn, tx| {
                conn.exec_drop(insert.as_str(), ()).await?;
                let mut portal = tx.exec_portal_named(conn, sql.as_str(), ()).await?;
                portal.exec_collect::<(i32,)>(conn, 0).await
            })
            .await;
        assert_rejected(&mut conn, result, expected).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn pipeline_read_rejects_copy() -> Result<(), Error> {
    let table = Table::create().await?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn().await?;
        let result = conn
            .pipeline(async |p| {
                p.exec(sql.as_str(), ())?;
                p.sync();
                p.read_drop().await
            })
            .await;
        assert_rejected(&mut conn, result, expected).await;

        let mut conn = get_conn().await?;
        let stmt = conn.prepare(&sql).await?;
        let result = conn
            .pipeline(async |p| {
                p.exec(&stmt, ())?;
                p.flush();
                p.read_first::<(i32,)>().await
            })
            .await;
        assert_rejected(&mut conn, result, expected).await;
    }
    let insert = table.insert();
    let copy_in = table.copy_in();
    let mut conn = get_conn().await?;
    let result = conn
        .pipeline(async |p| {
            p.exec(insert.as_str(), ())?;
            p.exec(copy_in.as_str(), ())?;
            p.exec("SELECT 1", ())?;
            p.sync();
            p.read_drop().await?;
            p.read_collect::<(i32,)>().await
        })
        .await;
    assert_rejected(&mut conn, result, COPY_IN_REJECTED).await;
    table.assert_empty().await
}

#[tokio::test]
async fn pipeline_cleanup_breaks_connection_on_unread_copy_in() -> Result<(), Error> {
    let table = Table::create().await?;
    let copy_in = table.copy_in();
    let insert = table.insert();
    for explicit_sync in [true, false] {
        let mut conn = get_conn().await?;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            conn.pipeline(async |p| {
                p.exec(copy_in.as_str(), ())?;
                if explicit_sync {
                    p.sync();
                }
                Ok::<_, Error>(())
            }),
        )
        .await
        .expect("pipeline did not finish within 5 seconds");
        assert!(result.is_ok(), "{result:?}");
        assert_broken_after_cleanup(&mut conn).await;

        let mut conn = get_conn().await?;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            conn.pipeline(async |p| {
                p.exec("SELECT 1", ())?;
                p.sync();
                p.exec(insert.as_str(), ())?;
                p.exec(copy_in.as_str(), ())?;
                p.exec("SELECT 2", ())?;
                if explicit_sync {
                    p.sync();
                }
                p.read_collect::<(i32,)>().await
            }),
        )
        .await
        .expect("pipeline did not finish within 5 seconds");
        assert!(matches!(&result, Ok(rows) if rows == &[(1,)]), "{result:?}");
        assert_broken_after_cleanup(&mut conn).await;
    }
    table.assert_empty().await
}

#[tokio::test]
async fn pipeline_cleanup_keeps_connection_on_unread_copy_out() -> Result<(), Error> {
    for explicit_sync in [true, false] {
        let mut conn = get_conn().await?;
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            conn.pipeline(async |p| {
                p.exec("SELECT 1", ())?;
                p.exec(COPY_OUT, ())?;
                p.exec("SELECT 2", ())?;
                if explicit_sync {
                    p.sync();
                }
                p.read_collect::<(i32,)>().await
            }),
        )
        .await
        .expect("pipeline did not finish within 5 seconds");
        assert!(matches!(&result, Ok(rows) if rows == &[(1,)]), "{result:?}");
        assert_usable(&mut conn).await?;

        let result = tokio::time::timeout(
            Duration::from_secs(5),
            conn.pipeline(async |p| {
                p.exec(COPY_OUT, ())?;
                p.sync();
                p.exec("SELECT $1::int", (3_i32,))?;
                p.sync();
                Ok::<_, Error>(())
            }),
        )
        .await
        .expect("pipeline did not finish within 5 seconds");
        assert!(result.is_ok(), "{result:?}");
        assert_usable(&mut conn).await?;

        let rows = conn
            .pipeline(async |p| {
                p.exec("SELECT $1::int", (4_i32,))?;
                p.sync();
                p.read_collect::<(i32,)>().await
            })
            .await?;
        assert_eq!(rows, [(4,)]);
        assert_usable(&mut conn).await?;
    }
    Ok(())
}
