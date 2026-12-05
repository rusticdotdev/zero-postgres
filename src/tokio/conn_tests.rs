#![allow(clippy::panic_in_result_fn)]

use super::*;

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
        statement.statement_ref(),
        &params,
        &conn.type_registry,
    )?;
    conn.drive(&mut state_machine).await?;
    state_machine.into_result()
}

#[tokio::test]
async fn bind_server_error_leaves_connection_usable() -> Result<()> {
    let mut conn = get_conn().await?;

    let err = bind(&mut conn, "", "SELECT $1::int4", ("abc",))
        .await
        .expect_err("bind should fail");
    assert_eq!(err.sqlstate(), Some("22P02"), "{err}");
    assert!(!conn.is_broken());
    conn.drive(&mut SyncStateMachine::new()).await?;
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
