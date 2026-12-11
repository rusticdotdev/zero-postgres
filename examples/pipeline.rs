//! Example: Pipeline mode for batching queries.
//!
//! Pipeline mode allows sending multiple queries without waiting for responses,
//! reducing round-trip latency. This is especially useful for bulk operations.
//!
//! Usage:
//!   DATABASE_URL=postgres://user:pass@localhost/mydb cargo run --example pipeline

use std::env;
use zero_postgres::Error;
use zero_postgres::sync::Conn;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = env::var("DATABASE_URL")?;

    println!("Connecting...");
    let mut conn = Conn::new(url.as_str())?;
    println!("Connected!\n");

    // Setup test table
    conn.query_drop("DROP TABLE IF EXISTS users")?;
    conn.query_drop(
        "CREATE TABLE users (
            id SERIAL PRIMARY KEY,
            name TEXT NOT NULL,
            active BOOLEAN NOT NULL DEFAULT TRUE
        )",
    )?;
    println!("Created test table.\n");

    // Insert some test data
    conn.query_drop("INSERT INTO users (name, active) VALUES ('Alice', true)")?;
    conn.query_drop("INSERT INTO users (name, active) VALUES ('Bob', false)")?;
    conn.query_drop("INSERT INTO users (name, active) VALUES ('Charlie', true)")?;
    conn.query_drop("INSERT INTO users (name, active) VALUES ('Diana', false)")?;
    println!("Inserted test data.\n");

    // === Using Prepared Statements ===
    println!("=== Pipeline with Prepared Statements ===\n");

    {
        // Prepare statements outside the pipeline
        let stmts = conn.prepare_batch(&[
            "SELECT id, name FROM users WHERE active = $1",
            "SELECT COUNT(*) FROM users",
        ])?;

        let (active, inactive, count) = conn.pipeline(|p| {
            // Execute with different parameters - all queries are sent together
            p.exec(&stmts[0], (true,))?;
            p.exec(&stmts[0], (false,))?;
            p.exec(&stmts[1], ())?;

            // Send sync to flush all commands
            p.sync()?;

            // Read results in the order they were queued
            let active: Vec<(i32, String)> = p.read_collect()?;
            let inactive: Vec<(i32, String)> = p.read_collect()?;
            let count: Vec<(i64,)> = p.read_collect()?;

            Ok::<_, Error>((active, inactive, count))
        })?;

        println!("Active users:");
        for (id, name) in &active {
            println!("  id={}, name={}", id, name);
        }

        println!("\nInactive users:");
        for (id, name) in &inactive {
            println!("  id={}, name={}", id, name);
        }

        println!("\nTotal count: {}", count[0].0);
    }
    println!();

    // === Using Raw SQL ===
    println!("=== Pipeline with Raw SQL ===\n");

    {
        let (names, alice, bob) = conn.pipeline(|p| {
            // Execute raw SQL directly (no need to prepare)
            p.exec("SELECT name FROM users ORDER BY name", ())?;
            p.exec("SELECT name FROM users WHERE id = $1", (1_i32,))?;
            p.exec("SELECT name FROM users WHERE id = $1", (2_i32,))?;

            p.sync()?;

            let names: Vec<(String,)> = p.read_collect()?;
            let alice: Option<(String,)> = p.read_first()?;
            let bob: Option<(String,)> = p.read_first()?;

            Ok::<_, Error>((names, alice, bob))
        })?;

        println!(
            "All names: {:?}",
            names.iter().map(|r| &r.0).collect::<Vec<_>>()
        );
        println!("User 1: {:?}", alice.map(|r| r.0));
        println!("User 2: {:?}", bob.map(|r| r.0));
    }
    println!();

    // === Mixed: Prepared + Raw SQL ===
    println!("=== Mixed Pipeline ===\n");

    {
        let stmt = conn.prepare("SELECT id, name FROM users WHERE id > $1")?;

        let (all, active_count) = conn.pipeline(|p| {
            // Mix prepared statements and raw SQL
            p.exec(&stmt, (0_i32,))?;
            p.exec("SELECT COUNT(*) FROM users WHERE active = $1", (true,))?;
            p.exec(&stmt, (2_i32,))?;

            p.sync()?;

            let all: Vec<(i32, String)> = p.read_collect()?;
            let active_count: Option<(i64,)> = p.read_first()?;
            p.read_drop()?;

            Ok::<_, Error>((all, active_count))
        })?;

        println!("All users (id > 0): {} rows", all.len());
        println!("Active user count: {}", active_count.map_or(0, |r| r.0));
    }
    println!();

    // Cleanup
    conn.query_drop("DROP TABLE users")?;
    println!("Cleaned up test table.");

    conn.close()?;
    println!("Connection closed.");

    Ok(())
}
