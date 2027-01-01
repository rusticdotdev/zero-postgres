#![allow(clippy::panic_in_result_fn)]

use std::env;
use zero_postgres::Error;
use zero_postgres::protocol::types::{Oid, oid};
use zero_postgres::sync::Conn;

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

#[test]
fn prepare_batch_with_and_without_result_rows() -> Result<(), Error> {
    const EXPECTED: [(&str, &[Oid], Option<&[&str]>); 5] = [
        (
            "INSERT INTO prepare_batch_test (id, name) VALUES ($1, $2)",
            &[oid::INT4, oid::TEXT],
            None,
        ),
        (
            "UPDATE prepare_batch_test SET name = $1 WHERE id = $2",
            &[oid::TEXT, oid::INT4],
            None,
        ),
        (
            "SELECT id, name FROM prepare_batch_test WHERE id = $1",
            &[oid::INT4],
            Some(&["id", "name"]),
        ),
        (
            "SELECT count(*) FROM prepare_batch_test",
            &[],
            Some(&["count"]),
        ),
        (
            "DELETE FROM prepare_batch_test WHERE name = $1",
            &[oid::TEXT],
            None,
        ),
    ];

    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE prepare_batch_test (id INT PRIMARY KEY, name TEXT)")?;

    let statements = conn.prepare_batch(&EXPECTED.map(|(sql, _, _)| sql))?;
    let statements = <[_; EXPECTED.len()]>::try_from(statements).unwrap();
    for (statement, (sql, param_oids, column_names)) in statements.iter().zip(EXPECTED) {
        assert_eq!(statement.param_oids, param_oids, "{sql}");
        let columns = statement.parse_columns().transpose()?;
        let names = columns
            .as_ref()
            .map(|columns| columns.iter().map(|column| column.name).collect::<Vec<_>>());
        assert_eq!(names.as_deref(), column_names, "{sql}");
    }

    let [insert, update, select, count, delete] = &statements;
    assert_eq!(conn.exec_drop(insert, (1, "alice"))?, Some(1));
    assert_eq!(conn.exec_drop(update, ("bob", 1))?, Some(1));
    let selected: Vec<(i32, String)> = conn.exec_collect(select, (1,))?;
    assert_eq!(selected, [(1, "bob".to_string())]);
    let counted: Vec<(i64,)> = conn.exec_collect(count, ())?;
    assert_eq!(counted, [(1,)]);
    assert_eq!(conn.exec_drop(delete, ("bob",))?, Some(1));
    let remaining: Vec<(i64,)> = conn.exec_collect(count, ())?;
    assert_eq!(remaining, [(0,)]);
    Ok(())
}
