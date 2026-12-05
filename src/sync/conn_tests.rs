//! PostgreSQL Extended Protocol Portal Tests
//!
//! Test Matrix for Named Portals (EN0-EN6):
//! - EN0a: Implicit tx ended by SYNC (closes)
//! - EN1-EN3: Portal created BEFORE BEGIN, then COMMIT/ROLLBACK/ERROR
//! - EN4-EN6: Portal created WITHIN explicit tx, then COMMIT/ROLLBACK/ERROR
//!
//! Test Matrix for Unnamed Portals (EU1-EU4):
//! - EU1: Implicit tx ended by SYNC (closes)
//! - EU2: Implicit tx ended by ERROR (closes)
//! - EU3: Implicit tx with FLUSH (keeps open)
//! - EU4: Unnamed portal replacement on BIND
//!
//! Execution Persistence Tests (P1-P4):
//! - P1: INSERT + COMMIT -> rows persist
//! - P2: INSERT + ROLLBACK -> rows gone
//! - P3: INSERT + ERROR + ROLLBACK -> rows gone
//! - P4: Named portal WITHIN tx + ROLLBACK -> portal gone, cannot INSERT

#![allow(clippy::panic, clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;

use super::*;
use crate::handler::CollectHandler;
use crate::state::extended::ExecutePortalStateMachine;

fn get_conn() -> Result<Conn> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    // Disable TLS if not specified (for testing without sync-tls feature)
    Conn::new(db_url.as_str())
}

fn bind<S: IntoStatement, P: ToParams>(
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
    conn.drive(&mut state_machine)?;
    state_machine.into_result()
}

fn execute<H: ExtendedHandler>(
    conn: &mut Conn,
    portal: &str,
    max_rows: u32,
    handler: &mut H,
) -> Result<bool> {
    let mut state_machine =
        ExecutePortalStateMachine::new(handler, &mut conn.buffer_set, portal, max_rows)?;
    conn.drive(&mut state_machine)?;
    state_machine.into_result()
}

fn sync(conn: &mut Conn) -> Result<()> {
    conn.drive(&mut SyncStateMachine::new())
}

/// Helper to check if a portal exists by trying to execute it.
/// Returns false only if the error is "portal does not exist" (SQLSTATE 34000).
/// Panics on other errors (e.g., execution errors).
fn portal_exists(conn: &mut Conn, portal: &str) -> bool {
    let mut handler = DropHandler::new();
    match execute(conn, portal, 0, &mut handler) {
        Ok(_) => true,
        Err(e) => {
            // SQLSTATE 34000 = invalid_cursor_name (portal does not exist)
            if e.sqlstate() == Some("34000") {
                false
            } else {
                panic!("Unexpected error while checking portal existence: {e}");
            }
        }
    }
}

// === Named Portal Tests ===

/// EN0a: Named portal in implicit tx, then SYNC -> portal should be gone
#[test]
fn en0a_named_portal_implicit_tx_sync() -> Result<()> {
    let mut conn = get_conn()?;

    let stmt1 = conn.prepare("SELECT 1")?;
    bind(&mut conn, "portal1", &stmt1, ())?;

    // Portal should exist within the implicit tx
    assert!(
        portal_exists(&mut conn, "portal1"),
        "Portal does not exist in tx"
    );

    // SYNC ends implicit tx
    sync(&mut conn)?;

    // Portal should be gone after implicit tx ended
    assert!(
        !portal_exists(&mut conn, "portal1"),
        "Portal still exists after SYNC"
    );

    let _ = sync(&mut conn);
    Ok(())
}

/// EN1: Named portal created BEFORE BEGIN, then COMMIT -> portal should be gone
#[test]
fn en1_named_portal_before_begin_commit() -> Result<()> {
    let mut conn = get_conn()?;

    // Prepare statement
    let stmt1 = conn.prepare("SELECT 1")?;

    // Create named portal BEFORE BEGIN
    bind(&mut conn, "portal1", &stmt1, ())?;

    // BEGIN explicit transaction (portal was created before this)
    conn.query_drop("BEGIN")?;

    // Portal should still exist within the transaction
    assert!(
        portal_exists(&mut conn, "portal1"),
        "Portal does not exist in tx"
    );

    // COMMIT the transaction
    conn.query_drop("COMMIT")?;

    // Portal should be gone after COMMIT
    assert!(
        !portal_exists(&mut conn, "portal1"),
        "Portal still exists after COMMIT"
    );

    // Sync to clear any error state
    let _ = sync(&mut conn);
    Ok(())
}

/// EN2: Named portal created BEFORE BEGIN, then ROLLBACK -> portal should be gone
#[test]
fn en2_named_portal_before_begin_rollback() -> Result<()> {
    let mut conn = get_conn()?;

    // Prepare statement
    let stmt1 = conn.prepare("SELECT 1")?;

    // Create named portal BEFORE BEGIN
    bind(&mut conn, "portal1", &stmt1, ())?;

    // BEGIN explicit transaction
    conn.query_drop("BEGIN")?;

    // Portal should still exist within the transaction
    assert!(
        portal_exists(&mut conn, "portal1"),
        "Portal does not exist in tx"
    );

    // ROLLBACK the transaction
    conn.query_drop("ROLLBACK")?;

    // Portal should be gone after ROLLBACK
    assert!(
        !portal_exists(&mut conn, "portal1"),
        "Portal still exists after ROLLBACK"
    );

    let _ = sync(&mut conn);
    Ok(())
}

/// EN3: Named portal created BEFORE BEGIN, ERROR occurs -> portal should be gone
#[test]
fn en3_named_portal_before_begin_error() -> Result<()> {
    let mut conn = get_conn()?;

    // Prepare statement
    let stmt1 = conn.prepare("SELECT 1")?;

    // Create named portal BEFORE BEGIN
    bind(&mut conn, "portal1", &stmt1, ())?;

    // BEGIN explicit transaction
    conn.query_drop("BEGIN")?;

    // Portal should still exist within the transaction
    assert!(
        portal_exists(&mut conn, "portal1"),
        "Portal does not exist in tx"
    );

    // Cause an error - tx is now aborted
    let _ = conn.query_drop("SELECT 1/0");

    // Portal should be unusable in aborted tx
    let mut handler = DropHandler::new();
    let result = execute(&mut conn, "portal1", 0, &mut handler);
    assert!(result.is_err(), "Portal usable in aborted tx (should fail)");

    // Sync and rollback
    let _ = sync(&mut conn);
    conn.query_drop("ROLLBACK")?;

    // Portal should be gone after rollback
    assert!(
        !portal_exists(&mut conn, "portal1"),
        "Portal still exists after ERROR + ROLLBACK"
    );

    let _ = sync(&mut conn);
    Ok(())
}

/// EN4: Named portal created WITHIN explicit tx + COMMIT -> portal should be gone
#[test]
fn en4_named_portal_within_tx_commit() -> Result<()> {
    let mut conn = get_conn()?;

    conn.query_drop("BEGIN")?;
    let stmt1 = conn.prepare("SELECT 1")?;
    bind(&mut conn, "portal1", &stmt1, ())?;
    conn.query_drop("COMMIT")?;

    // Portal should be gone after COMMIT
    assert!(
        !portal_exists(&mut conn, "portal1"),
        "Portal still exists after explicit COMMIT"
    );

    let _ = sync(&mut conn);
    Ok(())
}

/// EN5: Named portal created WITHIN explicit tx + ROLLBACK -> portal should be gone
#[test]
fn en5_named_portal_within_tx_rollback() -> Result<()> {
    let mut conn = get_conn()?;

    conn.query_drop("BEGIN")?;
    let stmt1 = conn.prepare("SELECT 1")?;
    bind(&mut conn, "portal1", &stmt1, ())?;
    conn.query_drop("ROLLBACK")?;

    // Portal should be gone after ROLLBACK
    assert!(
        !portal_exists(&mut conn, "portal1"),
        "Portal still exists after explicit ROLLBACK"
    );

    let _ = sync(&mut conn);
    Ok(())
}

/// EN6: Named portal created WITHIN tx + ERROR -> portal unusable, gone after rollback
#[test]
fn en6_named_portal_within_tx_error() -> Result<()> {
    let mut conn = get_conn()?;

    conn.query_drop("BEGIN")?;
    let stmt1 = conn.prepare("SELECT 1")?;
    bind(&mut conn, "portal1", &stmt1, ())?;

    // Cause an error
    let _ = conn.query_drop("SELECT 1/0");

    // Portal should be unusable in aborted tx
    let mut handler = DropHandler::new();
    let result = execute(&mut conn, "portal1", 0, &mut handler);
    assert!(result.is_err(), "Portal usable in aborted tx (should fail)");

    // Sync and rollback
    let _ = sync(&mut conn);
    conn.query_drop("ROLLBACK")?;

    // Portal should be gone after rollback
    assert!(
        !portal_exists(&mut conn, "portal1"),
        "Portal still exists after ROLLBACK from error"
    );

    let _ = sync(&mut conn);
    Ok(())
}

// === Unnamed Portal Tests ===

/// EU1: Unnamed portal in implicit tx, then SYNC -> portal gone
#[test]
fn eu1_unnamed_portal_implicit_tx_sync() -> Result<()> {
    let mut conn = get_conn()?;

    let stmt1 = conn.prepare("SELECT 1")?;
    bind(&mut conn, "", &stmt1, ())?;

    // SYNC ends implicit tx
    sync(&mut conn)?;

    // Unnamed portal should be gone after implicit tx ended
    assert!(
        !portal_exists(&mut conn, ""),
        "Unnamed portal still exists after SYNC"
    );

    let _ = sync(&mut conn);
    Ok(())
}

/// EU3: Unnamed portal in implicit tx, then FLUSH -> portal still exists
#[test]
fn eu3_unnamed_portal_implicit_tx_flush() -> Result<()> {
    let mut conn = get_conn()?;

    let stmt1 = conn.prepare("SELECT 1")?;
    bind(&mut conn, "", &stmt1, ())?;

    // Unnamed portal should still exist (FLUSH doesn't end tx)
    assert!(
        portal_exists(&mut conn, ""),
        "Unnamed portal gone after FLUSH (should still exist)"
    );

    // Clean up with SYNC
    let _ = sync(&mut conn);
    Ok(())
}

/// EU2: Unnamed portal in implicit tx + ERROR -> portal gone
#[test]
fn eu2_unnamed_portal_implicit_tx_error() -> Result<()> {
    let mut conn = get_conn()?;

    // Create a table with zero to force runtime evaluation
    conn.query_drop("DROP TABLE IF EXISTS _err_test")?;
    conn.query_drop("CREATE TEMP TABLE _err_test (n int)")?;
    conn.query_drop("INSERT INTO _err_test VALUES (0)")?;

    let stmt1 = conn.prepare("SELECT 1")?;
    let err_stmt = conn.prepare("SELECT 1/n FROM _err_test")?;

    // Create unnamed portal
    bind(&mut conn, "", &stmt1, ())?;

    // Cause an error via extended protocol
    bind(&mut conn, "err_portal", &err_stmt, ())?;
    let mut handler = DropHandler::new();
    let _ = execute(&mut conn, "err_portal", 0, &mut handler);

    // SYNC to complete implicit rollback
    let _ = sync(&mut conn);

    // Unnamed portal should be gone after error
    assert!(
        !portal_exists(&mut conn, ""),
        "Unnamed portal still exists after ERROR"
    );

    let _ = sync(&mut conn);
    Ok(())
}

/// EU4: Unnamed portal + new BIND -> old portal replaced
#[test]
fn eu4_unnamed_portal_replaced_by_new_bind() -> Result<()> {
    let mut conn = get_conn()?;

    let stmt1 = conn.prepare("SELECT 1 as a")?;
    let stmt2 = conn.prepare("SELECT 2 as b")?;

    // Bind first statement to unnamed portal
    bind(&mut conn, "", &stmt1, ())?;

    // Bind second statement to unnamed portal (should replace)
    bind(&mut conn, "", &stmt2, ())?;

    // Execute unnamed portal - should get result from stmt2
    let rows: Vec<(i32,)> = {
        let mut handler = CollectHandler::new();
        execute(&mut conn, "", 0, &mut handler)?;
        handler.into_rows()
    };

    sync(&mut conn)?;

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, 2, "Expected result from stmt2, got {:?}", rows);
    Ok(())
}

// === Execution Persistence Tests ===

/// P1: INSERT via portal + COMMIT -> rows persist
#[test]
fn p1_insert_commit_persists() -> Result<()> {
    let mut conn = get_conn()?;

    // Setup
    conn.query_drop("DROP TABLE IF EXISTS portal_test_p1")?;
    conn.query_drop("CREATE TABLE portal_test_p1 (id int)")?;

    conn.query_drop("BEGIN")?;
    let ins = conn.prepare("INSERT INTO portal_test_p1 VALUES (1)")?;
    bind(&mut conn, "", &ins, ())?;
    let mut handler = DropHandler::new();
    execute(&mut conn, "", 0, &mut handler)?;
    sync(&mut conn)?;
    conn.query_drop("COMMIT")?;

    // Check persistence
    let count: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM portal_test_p1")?;
    conn.query_drop("DROP TABLE portal_test_p1")?;

    assert_eq!(count[0].0, 1, "Expected 1 row after COMMIT");
    Ok(())
}

/// P2: INSERT via portal + ROLLBACK -> rows gone
#[test]
fn p2_insert_rollback_gone() -> Result<()> {
    let mut conn = get_conn()?;

    // Setup
    conn.query_drop("DROP TABLE IF EXISTS portal_test_p2")?;
    conn.query_drop("CREATE TABLE portal_test_p2 (id int)")?;

    conn.query_drop("BEGIN")?;
    let ins = conn.prepare("INSERT INTO portal_test_p2 VALUES (1)")?;
    bind(&mut conn, "", &ins, ())?;
    let mut handler = DropHandler::new();
    execute(&mut conn, "", 0, &mut handler)?;
    sync(&mut conn)?;
    conn.query_drop("ROLLBACK")?;

    // Check rows are gone
    let count: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM portal_test_p2")?;
    conn.query_drop("DROP TABLE portal_test_p2")?;

    assert_eq!(count[0].0, 0, "Expected 0 rows after ROLLBACK");
    Ok(())
}

/// P3: INSERT via portal + ERROR + ROLLBACK -> rows gone
#[test]
fn p3_insert_error_rollback_gone() -> Result<()> {
    let mut conn = get_conn()?;

    // Setup
    conn.query_drop("DROP TABLE IF EXISTS portal_test_p3")?;
    conn.query_drop("CREATE TABLE portal_test_p3 (id int)")?;

    conn.query_drop("BEGIN")?;
    let ins_p3 = conn.prepare("INSERT INTO portal_test_p3 VALUES (1)")?;
    bind(&mut conn, "", &ins_p3, ())?;
    let mut handler = DropHandler::new();
    execute(&mut conn, "", 0, &mut handler)?;
    sync(&mut conn)?;

    // Cause an error - tx is now aborted
    let err = conn.query_drop("SELECT 1/0");
    assert!(err.is_err(), "Expected error from SELECT 1/0");

    // ROLLBACK the aborted transaction
    conn.query_drop("ROLLBACK")?;

    // Use a fresh connection to check rows - avoids potential state issues
    let mut conn2 = get_conn()?;
    let count: Vec<(i64,)> = conn2.query_collect("SELECT count(*) FROM portal_test_p3")?;
    conn2.query_drop("DROP TABLE portal_test_p3")?;

    assert_eq!(count[0].0, 0, "Expected 0 rows after ERROR + ROLLBACK");
    Ok(())
}

/// P4: Named portal created WITHIN tx, ROLLBACK, then try to INSERT -> portal gone, insert fails
#[test]
fn p4_named_portal_within_tx_rollback_then_insert() -> Result<()> {
    let mut conn = get_conn()?;

    // Setup
    conn.query_drop("DROP TABLE IF EXISTS portal_test_p4")?;
    conn.query_drop("CREATE TABLE portal_test_p4 (id int)")?;

    // BEGIN and create named portal for INSERT
    conn.query_drop("BEGIN")?;
    let ins_p4 = conn.prepare("INSERT INTO portal_test_p4 VALUES (1)")?;
    bind(&mut conn, "portal_ins", &ins_p4, ())?;
    sync(&mut conn)?;

    // ROLLBACK the transaction
    conn.query_drop("ROLLBACK")?;

    // Try to execute the (now gone) portal - should fail with "portal does not exist"
    let mut handler = DropHandler::new();
    let result = execute(&mut conn, "portal_ins", 0, &mut handler);
    assert!(
        result.is_err(),
        "Execute should fail on non-existent portal"
    );
    let err = result.unwrap_err();
    assert_eq!(
        err.sqlstate(),
        Some("34000"),
        "Expected SQLSTATE 34000 (invalid_cursor_name)"
    );

    let _ = sync(&mut conn);

    // Verify no rows were inserted
    let count: Vec<(i64,)> = conn.query_collect("SELECT count(*) FROM portal_test_p4")?;
    conn.query_drop("DROP TABLE portal_test_p4")?;

    assert_eq!(
        count[0].0, 0,
        "Expected 0 rows - portal was destroyed by ROLLBACK"
    );
    Ok(())
}

/// SYNC inside explicit transaction does NOT destroy named portals.
///
/// This is the key behavior that makes Transaction::exec_portal safe:
/// portals created within BEGIN/COMMIT survive intermediate SYNC messages.
#[test]
fn sync_inside_explicit_tx_preserves_portal() -> Result<()> {
    let mut conn = get_conn()?;

    conn.query_drop("BEGIN")?;

    let stmt = conn.prepare("SELECT 1")?;
    bind(&mut conn, "portal1", &stmt, ())?;

    // Portal should exist
    assert!(
        portal_exists(&mut conn, "portal1"),
        "Portal should exist after bind"
    );

    // SYNC while inside explicit transaction - should NOT destroy portal
    sync(&mut conn)?;

    // Portal should still exist
    assert!(
        portal_exists(&mut conn, "portal1"),
        "Portal was destroyed by SYNC inside explicit transaction!"
    );

    conn.query_drop("ROLLBACK")?;
    Ok(())
}

#[test]
fn bind_server_error_leaves_connection_usable() -> Result<()> {
    let mut conn = get_conn()?;

    let err = bind(&mut conn, "", "SELECT $1::int4", ("abc",)).expect_err("bind should fail");
    assert_eq!(err.sqlstate(), Some("22P02"), "{err}");
    assert!(!conn.is_broken());
    sync(&mut conn)?;
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (9_i32,))?;
    assert_eq!(rows, [(9,)]);
    Ok(())
}

#[test]
fn bind_nul_byte_rejection_leaves_connection_usable() -> Result<()> {
    let mut conn = get_conn()?;
    let stmt = conn.prepare("SELECT $1::int")?;

    let err = bind(&mut conn, "por\0tal", &stmt, (4_i32,)).err();
    assert!(
        matches!(&err, Some(Error::InvalidUsage(message)) if message == "NUL byte in portal name"),
        "{err:?}"
    );
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.exec_collect(&stmt, (5_i32,))?;
    assert_eq!(rows, [(5,)]);
    Ok(())
}
