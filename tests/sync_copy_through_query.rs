#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use zero_postgres::Error;
use zero_postgres::handler::DropHandler;
use zero_postgres::sync::Conn;

const COPY_IN_REJECTED: &str = "`COPY .. FROM STDIN` requires Conn::copy_in";
const COPY_OUT_REJECTED: &str = "`COPY .. TO STDOUT` requires Conn::copy_out";
const COPY_OUT: &str = "COPY (SELECT generate_series(1, 3)) TO STDOUT";

static NEXT_TABLE: AtomicU32 = AtomicU32::new(0);

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

struct Table {
    name: String,
}

impl Table {
    fn create() -> Result<Self, Error> {
        let name = format!(
            "copy_through_query_sync_{}_{}",
            std::process::id(),
            NEXT_TABLE.fetch_add(1, Ordering::Relaxed)
        );
        get_conn()?.query_drop(&format!("CREATE TABLE {name} (id INT)"))?;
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

    fn assert_empty(&self) -> Result<(), Error> {
        let rows: Vec<(i64,)> =
            get_conn()?.query_collect(&format!("SELECT count(*) FROM {}", self.name))?;
        assert_eq!(rows, [(0,)]);
        Ok(())
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        if let Ok(mut conn) = get_conn() {
            let _ = conn.query_drop(&format!("DROP TABLE IF EXISTS {}", self.name));
        }
    }
}

fn assert_rejected<T: std::fmt::Debug>(conn: &mut Conn, result: Result<T, Error>, expected: &str) {
    assert!(
        matches!(&result, Err(Error::Unsupported(message)) if message == expected),
        "{result:?}"
    );
    assert!(conn.is_broken());
    let next = conn.query_drop("SELECT 1");
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
}

fn assert_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    conn.query_drop("SELECT 1")?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,))?;
    assert_eq!(rows, [(7,)]);
    Ok(())
}

fn within<T: Send + 'static>(timeout: Duration, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(f());
    });
    receiver
        .recv_timeout(timeout)
        .expect("did not finish within the timeout")
}

#[test]
fn query_drop_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let result = conn.query_drop(&sql);
        assert_rejected(&mut conn, result, expected);
    }
    table.assert_empty()
}

#[test]
fn query_collect_and_query_first_reject_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let result = conn.query_collect::<(i32,)>(&sql);
        assert_rejected(&mut conn, result, expected);

        let mut conn = get_conn()?;
        let result = conn.query_first::<(i32,)>(&sql);
        assert_rejected(&mut conn, result, expected);

        let mut conn = get_conn()?;
        let result = conn.query(&sql, &mut DropHandler::new());
        assert_rejected(&mut conn, result, expected);
    }
    table.assert_empty()
}

#[test]
fn multi_statement_query_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let result = conn.query_collect::<(i32,)>(&format!("SELECT 1; {sql}"));
        assert_rejected(&mut conn, result, expected);
    }
    let mut conn = get_conn()?;
    let result = conn.query_drop(&format!(
        "{}; {}; SELECT 2",
        table.insert(),
        table.copy_in()
    ));
    assert_rejected(&mut conn, result, COPY_IN_REJECTED);
    table.assert_empty()
}

#[test]
fn exec_drop_with_sql_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let result = conn.exec_drop(sql.as_str(), ());
        assert_rejected(&mut conn, result, expected);

        let mut conn = get_conn()?;
        let result = conn.exec_collect::<(i32,), _, _>(sql.as_str(), ());
        assert_rejected(&mut conn, result, expected);
    }
    table.assert_empty()
}

#[test]
fn exec_drop_with_prepared_statement_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let stmt = conn.prepare(&sql)?;
        conn.query_drop("SELECT 1")?;
        let result = conn.exec_drop(&stmt, ());
        assert_rejected(&mut conn, result, expected);
    }
    table.assert_empty()
}

#[test]
fn exec_batch_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let result = conn.exec_batch_drop(sql.as_str(), &[(), ()]);
        assert_rejected(&mut conn, result, expected);

        let mut conn = get_conn()?;
        let stmt = conn.prepare(&sql)?;
        let result = conn.exec_batch_drop(&stmt, &[()]);
        assert_rejected(&mut conn, result, expected);
    }
    table.assert_empty()
}

#[test]
fn exec_portal_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let result = conn.exec_portal(sql.as_str(), (), |portal| {
            portal.exec(0, &mut DropHandler::new())
        });
        assert_rejected(&mut conn, result, expected);

        let mut conn = get_conn()?;
        let stmt = conn.prepare(&sql)?;
        let result = conn.exec_portal(&stmt, (), |portal| portal.exec(1, &mut DropHandler::new()));
        assert_rejected(&mut conn, result, expected);
    }
    table.assert_empty()
}

#[test]
fn named_portal_in_transaction_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let insert = table.insert();
        let result = conn.transaction(|conn, tx| {
            conn.exec_drop(insert.as_str(), ())?;
            let mut portal = tx.exec_portal_named(conn, sql.as_str(), ())?;
            portal.exec_collect::<(i32,)>(conn, 0)
        });
        assert_rejected(&mut conn, result, expected);
    }
    table.assert_empty()
}

#[test]
fn pipeline_read_rejects_copy() -> Result<(), Error> {
    let table = Table::create()?;
    for (sql, expected) in table.cases() {
        let mut conn = get_conn()?;
        let result = conn.pipeline(|p| {
            p.exec(sql.as_str(), ())?;
            p.sync();
            p.read_drop()
        });
        assert_rejected(&mut conn, result, expected);

        let mut conn = get_conn()?;
        let stmt = conn.prepare(&sql)?;
        let result = conn.pipeline(|p| {
            p.exec(&stmt, ())?;
            p.flush();
            p.read_first::<(i32,)>()
        });
        assert_rejected(&mut conn, result, expected);
    }
    let insert = table.insert();
    let copy_in = table.copy_in();
    let mut conn = get_conn()?;
    let result = conn.pipeline(|p| {
        p.exec(insert.as_str(), ())?;
        p.exec(copy_in.as_str(), ())?;
        p.exec("SELECT 1", ())?;
        p.sync();
        p.read_drop()?;
        p.read_collect::<(i32,)>()
    });
    assert_rejected(&mut conn, result, COPY_IN_REJECTED);
    table.assert_empty()
}

#[test]
fn pipeline_cleanup_breaks_connection_on_unread_copy_in() -> Result<(), Error> {
    let table = Table::create()?;
    let copy_in = table.copy_in();
    let insert = table.insert();
    within(Duration::from_secs(10), move || {
        for explicit_sync in [true, false] {
            let mut conn = get_conn()?;
            let result = conn.pipeline(|p| {
                p.exec(copy_in.as_str(), ())?;
                if explicit_sync {
                    p.sync();
                }
                Ok::<_, Error>(())
            });
            assert!(result.is_ok(), "{result:?}");
            assert!(conn.is_broken());
            let next = conn.query_drop("SELECT 1");
            assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");

            let mut conn = get_conn()?;
            let result = conn.pipeline(|p| {
                p.exec("SELECT 1", ())?;
                p.sync();
                p.exec(insert.as_str(), ())?;
                p.exec(copy_in.as_str(), ())?;
                p.exec("SELECT 2", ())?;
                if explicit_sync {
                    p.sync();
                }
                p.read_collect::<(i32,)>()
            });
            assert!(matches!(&result, Ok(rows) if rows == &[(1,)]), "{result:?}");
            assert!(conn.is_broken());
            let next = conn.query_drop("SELECT 1");
            assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
        }
        Ok::<_, Error>(())
    })?;
    table.assert_empty()
}

#[test]
fn pipeline_cleanup_keeps_connection_on_unread_copy_out() -> Result<(), Error> {
    within(Duration::from_secs(10), || {
        for explicit_sync in [true, false] {
            let mut conn = get_conn()?;
            let result = conn.pipeline(|p| {
                p.exec("SELECT 1", ())?;
                p.exec(COPY_OUT, ())?;
                p.exec("SELECT 2", ())?;
                if explicit_sync {
                    p.sync();
                }
                p.read_collect::<(i32,)>()
            });
            assert!(matches!(&result, Ok(rows) if rows == &[(1,)]), "{result:?}");
            assert_usable(&mut conn)?;

            let result = conn.pipeline(|p| {
                p.exec(COPY_OUT, ())?;
                p.sync();
                p.exec("SELECT $1::int", (3_i32,))?;
                p.sync();
                Ok::<_, Error>(())
            });
            assert!(result.is_ok(), "{result:?}");
            assert_usable(&mut conn)?;

            let rows = conn.pipeline(|p| {
                p.exec("SELECT $1::int", (4_i32,))?;
                p.sync();
                p.read_collect::<(i32,)>()
            })?;
            assert_eq!(rows, [(4,)]);
            assert_usable(&mut conn)?;
        }
        Ok::<_, Error>(())
    })
}
