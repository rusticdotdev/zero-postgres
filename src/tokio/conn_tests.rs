#![allow(clippy::panic, clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use super::*;
use crate::conn_context::ConnContext;
#[cfg(feature = "lowlevel")]
use crate::handler::ForEachHandler;
use crate::handler::{CollectHandler, ExtendedHandler};
use crate::protocol::backend::query::{DataRow, RowDescription};

async fn get_conn() -> Result<Conn> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

async fn bind<S: IntoStatement, P: ToParams>(
    conn: &mut Conn,
    portal: &str,
    statement: S,
    params: P,
) -> Result<()> {
    let mut state_machine = BindStateMachine::bind(
        &mut conn.buffer_set,
        portal,
        statement.into_statement(),
        &params,
        &conn.context,
        false,
    )?;
    conn.drive(&mut state_machine).await
}

#[tokio::test]
async fn bind_server_error_leaves_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;

    let err = bind(&mut conn, "", "SELECT $1::int4", ("abc",))
        .await
        .expect_err("bind should fail");
    assert_eq!(err.sqlstate_code(), Some("22P02"), "{err}");
    assert!(!conn.is_broken());
    let mut sync = SyncStateMachine::new(&mut conn.buffer_set);
    conn.drive(&mut sync).await?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (9_i32,)).await?;
    assert_eq!(rows, [(9,)]);
    Ok(())
}

#[tokio::test]
async fn bind_nul_byte_rejection_leaves_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;
    let stmt = conn.prepare("SELECT $1::int").await?;

    let err = bind(&mut conn, "por\0tal", &stmt, (4_i32,)).await.err();
    assert!(
        matches!(&err, Some(Error::InvalidUsage(message)) if message == "NUL byte in portal name"),
        "{err:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect(&stmt, (5_i32,)).await?;
    assert_eq!(rows, [(5,)]);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum UserError {
    #[error("stopped at row {0}")]
    Stop(i32),
    #[error(transparent)]
    Library(#[from] Error),
}

fn closure_stopped_at<T>(result: &std::result::Result<T, UserError>, row: i32) -> bool {
    matches!(result, Err(UserError::Stop(stopped_at)) if *stopped_at == row)
}

fn closure_returned_protocol_bug<T>(result: &std::result::Result<T, Error>) -> bool {
    matches!(result, Err(Error::ProtocolBug(message)) if message == "from closure")
}

struct ProtocolBugHandler;

impl ExtendedHandler for ProtocolBugHandler {
    type Error = Error;

    fn row(
        &mut self,
        _cols: RowDescription<'_>,
        _row: DataRow<'_>,
        _context: &ConnContext,
    ) -> std::result::Result<(), Error> {
        Err(Error::ProtocolBug("from handler".into()))
    }
}

async fn assert_connection_usable(conn: &mut Conn) -> Result<()> {
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7").await?;
    assert_eq!(rows, [(7,)]);
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (8_i32,)).await?;
    assert_eq!(rows, [(8,)]);
    Ok(())
}

#[tokio::test]
async fn query_foreach_user_error_keeps_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .query_foreach("SELECT generate_series(1, 3)", |row: (i32,)| {
            calls += 1;
            Err(UserError::Stop(row.0))
        })
        .await;
    assert!(closure_stopped_at(&result, 1), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[tokio::test]
async fn exec_foreach_user_error_keeps_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .exec_foreach("SELECT generate_series(1, $1)", (3_i32,), |row: (i32,)| {
            calls += 1;
            Err(UserError::Stop(row.0))
        })
        .await;
    assert!(closure_stopped_at(&result, 1), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[tokio::test]
async fn query_foreach_closure_protocol_bug_keeps_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .query_foreach("SELECT generate_series(1, 3)", |_row: (i32,)| {
            calls += 1;
            Err(Error::ProtocolBug("from closure".into()))
        })
        .await;
    assert!(closure_returned_protocol_bug(&result), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[tokio::test]
async fn exec_foreach_closure_protocol_bug_keeps_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;
    let mut calls = 0;
    let result = conn
        .exec_foreach("SELECT generate_series(1, $1)", (3_i32,), |_row: (i32,)| {
            calls += 1;
            Err(Error::ProtocolBug("from closure".into()))
        })
        .await;
    assert!(closure_returned_protocol_bug(&result), "{result:?}");
    assert_eq!(calls, 1);
    assert_connection_usable(&mut conn).await
}

#[tokio::test]
async fn handler_error_does_not_hide_fatal_server_error() -> Result<()> {
    let mut conn = get_conn().await?;
    let result = conn
        .query_foreach(
            "SELECT 1 UNION ALL SELECT pg_terminate_backend(pg_backend_pid())::int",
            |row: (i32,)| Err(UserError::Stop(row.0)),
        )
        .await;
    assert!(
        matches!(&result, Err(UserError::Library(Error::Server(server))) if server.sqlstate_code() == "57P01"),
        "{result:?}"
    );
    assert!(conn.is_broken());
    Ok(())
}

#[cfg(feature = "lowlevel")]
#[tokio::test]
async fn pipeline_read_handler_error_keeps_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;
    let stmt = conn.prepare("SELECT generate_series(1, $1)").await?;

    let (user_error, protocol_bug, rest) = conn
        .pipeline(async |p| {
            p.exec("SELECT generate_series(1, 3)", ())?;
            p.exec(&stmt, (3_i32,))?;
            p.exec(&stmt, (2_i32,))?;
            p.sync();

            let mut calls = 0;
            let mut handler = ForEachHandler::new(|row: (i32,)| {
                calls += 1;
                Err(UserError::Stop(row.0))
            });
            let user_error = p.read(&mut handler).await;
            assert_eq!(calls, 1);

            let protocol_bug = p.read(&mut ProtocolBugHandler).await;
            assert!(!p.is_aborted());

            let rest: Vec<(i32,)> = p.read_collect().await?;
            Ok::<_, Error>((user_error, protocol_bug, rest))
        })
        .await?;

    assert!(closure_stopped_at(&user_error, 1), "{user_error:?}");
    assert!(
        matches!(&protocol_bug, Err(Error::ProtocolBug(message)) if message == "from handler"),
        "{protocol_bug:?}"
    );
    assert_eq!(rest, [(1,), (2,)]);
    assert_connection_usable(&mut conn).await
}

#[tokio::test]
async fn unnamed_portal_handler_error_keeps_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;

    let (user_error, protocol_bug) = conn
        .exec_portal("SELECT generate_series(1, 5)", (), async |portal| {
            let mut calls = 0;
            let user_error = portal
                .exec_foreach(2, |row: (i32,)| {
                    calls += 1;
                    Err(UserError::Stop(row.0))
                })
                .await;
            assert_eq!(calls, 1);
            let protocol_bug = portal.exec(2, &mut ProtocolBugHandler).await;
            let mut handler = CollectHandler::<(i32,)>::new();
            let has_more = portal.exec(0, &mut handler).await?;
            assert!(!has_more);
            assert_eq!(handler.into_rows(), [(5,)]);
            Ok::<_, Error>((user_error, protocol_bug))
        })
        .await?;

    assert!(closure_stopped_at(&user_error, 1), "{user_error:?}");
    assert!(
        matches!(&protocol_bug, Err(Error::ProtocolBug(message)) if message == "from handler"),
        "{protocol_bug:?}"
    );
    assert_connection_usable(&mut conn).await
}

#[tokio::test]
async fn named_portal_handler_error_keeps_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;

    conn.transaction(async |conn, tx| {
        let mut portal = tx
            .exec_portal_named(conn, "SELECT generate_series(1, 5)", ())
            .await?;
        let mut calls = 0;
        let user_error = portal
            .exec_foreach(conn, 2, |row: (i32,)| {
                calls += 1;
                Err(UserError::Stop(row.0))
            })
            .await;
        assert!(closure_stopped_at(&user_error, 1), "{user_error:?}");
        assert_eq!(calls, 1);
        assert!(!portal.is_complete());

        let protocol_bug = portal
            .exec_foreach(conn, 2, |_row: (i32,)| {
                Err::<(), _>(Error::ProtocolBug("from closure".into()))
            })
            .await;
        assert!(
            closure_returned_protocol_bug(&protocol_bug),
            "{protocol_bug:?}"
        );
        assert!(!portal.is_complete());

        let rows: Vec<(i32,)> = portal.exec_collect(conn, 0).await?;
        assert_eq!(rows, [(5,)]);
        assert!(portal.is_complete());
        portal.close(conn).await
    })
    .await?;

    assert_connection_usable(&mut conn).await
}

#[tokio::test]
async fn transaction_rejects_another_connection_with_the_same_backend_pid() -> Result<()> {
    let mut conn = get_conn().await?;
    let mut other = get_conn().await?;
    other.backend_key = conn.backend_key.clone();

    conn.transaction(async |conn, tx| {
        assert!(matches!(
            tx.exec_portal_named(&mut other, "SELECT 1", ()).await,
            Err(Error::InvalidUsage(_))
        ));
        let portal = tx.exec_portal_named(conn, "SELECT 1", ()).await?;
        portal.close(conn).await
    })
    .await?;

    assert!(!conn.is_broken());
    other.query_drop("SELECT 1").await?;
    Ok(())
}
