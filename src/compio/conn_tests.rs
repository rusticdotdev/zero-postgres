#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use super::*;

async fn get_conn() -> Result<Conn> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

#[compio::test]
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
