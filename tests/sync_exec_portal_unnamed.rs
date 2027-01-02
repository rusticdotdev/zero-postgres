//! Tests for exec_portal and UnnamedPortal

#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use zero_postgres::Error;
use zero_postgres::handler::{CollectHandler, DropHandler};
use zero_postgres::sync::Conn;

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

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

#[test]
fn exec_portal_basic() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let stmt = conn.prepare("SELECT generate_series(1, 5) as n")?;

    let total: i32 = conn.exec_portal(&stmt, (), |portal| {
        let mut handler = CollectHandler::new();
        assert_eq!(portal.exec(0, &mut handler)?, 5);
        let rows: Vec<(i32,)> = handler.into_rows();
        Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
    })?;

    assert_eq!(total, 15); // 1+2+3+4+5
    Ok(())
}

#[test]
fn exec_portal_batched() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let stmt = conn.prepare("SELECT generate_series(1, $1) as n")?;

    for (row_total, max_rows, expected_row_counts) in ROW_COUNTS_PER_EXEC {
        let (rows, row_counts) = conn.exec_portal(&stmt, (row_total,), |portal| {
            let mut handler = CollectHandler::<(i32,)>::new();
            let mut row_counts = Vec::new();
            for _ in expected_row_counts {
                row_counts.push(portal.exec(max_rows, &mut handler)?);
            }
            Ok::<_, Error>((handler.into_rows(), row_counts))
        })?;

        assert_eq!(row_counts, expected_row_counts);
        assert!(rows.into_iter().map(|(n,)| n).eq(1..=row_total));
    }
    Ok(())
}

#[test]
fn exec_portal_empty_result() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let stmt = conn.prepare("SELECT 1 WHERE false")?;

    let row_count: usize = conn.exec_portal(&stmt, (), |portal| {
        let mut handler = CollectHandler::new();
        assert_eq!(portal.exec(0, &mut handler)?, 0);
        let rows: Vec<(i32,)> = handler.into_rows();
        Ok::<_, Error>(rows.len())
    })?;

    assert_eq!(row_count, 0);
    Ok(())
}

#[test]
fn exec_portal_with_params() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let stmt = conn.prepare("SELECT generate_series(1, $1) as n")?;

    let total: i32 = conn.exec_portal(&stmt, (5i32,), |portal| {
        let mut handler = CollectHandler::new();
        portal.exec(0, &mut handler)?;
        let rows: Vec<(i32,)> = handler.into_rows();
        Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
    })?;

    assert_eq!(total, 15);
    Ok(())
}

#[test]
fn exec_portal_closure_returns_value() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let stmt = conn.prepare("SELECT 42 as answer")?;

    let answer: i32 = conn.exec_portal(&stmt, (), |portal| {
        let mut handler = CollectHandler::new();
        portal.exec(0, &mut handler)?;
        let rows: Vec<(i32,)> = handler.into_rows();
        Ok::<_, Error>(rows[0].0)
    })?;

    assert_eq!(answer, 42);
    Ok(())
}

#[test]
fn exec_portal_with_raw_sql() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let total: i32 = conn.exec_portal("SELECT generate_series(1, 5) as n", (), |portal| {
        let mut handler = CollectHandler::new();
        portal.exec(0, &mut handler)?;
        let rows: Vec<(i32,)> = handler.into_rows();
        Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
    })?;

    assert_eq!(total, 15);
    Ok(())
}

#[test]
fn exec_portal_with_raw_sql_and_params() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let total: i32 = conn.exec_portal("SELECT generate_series(1, $1) as n", (5i32,), |portal| {
        let mut handler = CollectHandler::new();
        portal.exec(0, &mut handler)?;
        let rows: Vec<(i32,)> = handler.into_rows();
        Ok::<_, Error>(rows.iter().map(|(n,)| n).sum())
    })?;

    assert_eq!(total, 15);
    Ok(())
}

#[test]
fn exec_portal_raw_sql_batched() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let batches = conn.exec_portal("SELECT generate_series(1, 10) as n", (), |portal| {
        let mut batches = Vec::new();
        let mut handler = CollectHandler::<(i32,)>::new();
        while portal.exec(3, &mut handler)? > 0 {
            batches.push(handler.into_rows());
            handler = CollectHandler::new();
        }
        Ok::<_, Error>(batches)
    })?;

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

#[test]
fn exec_portal_foreach_basic() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let stmt = conn.prepare("SELECT generate_series(1, 5) as n")?;

    let total: i32 = conn.exec_portal(&stmt, (), |portal| {
        let mut sum = 0i32;
        let row_count = portal.exec_foreach(0, |row: (i32,)| {
            sum += row.0;
            Ok::<_, Error>(())
        })?;
        assert_eq!(row_count, 5);
        Ok::<_, Error>(sum)
    })?;

    assert_eq!(total, 15); // 1+2+3+4+5
    Ok(())
}

#[test]
fn exec_portal_foreach_batched() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let stmt = conn.prepare("SELECT generate_series(1, $1) as n")?;

    for (row_total, max_rows, expected_row_counts) in ROW_COUNTS_PER_EXEC {
        let (rows, row_counts) = conn.exec_portal(&stmt, (row_total,), |portal| {
            let mut rows = Vec::new();
            let mut row_counts = Vec::new();
            for _ in expected_row_counts {
                let row_count = portal.exec_foreach(max_rows, |row: (i32,)| {
                    rows.push(row.0);
                    Ok::<_, Error>(())
                })?;
                row_counts.push(row_count);
            }
            Ok::<_, Error>((rows, row_counts))
        })?;

        assert_eq!(row_counts, expected_row_counts);
        assert!(rows.into_iter().eq(1..=row_total));
    }
    Ok(())
}

#[test]
fn exec_portal_empty_query() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let rows: Vec<(i32,)> = conn.exec_portal("", (), |portal| {
        let mut handler = CollectHandler::new();
        assert_eq!(portal.exec(0, &mut handler)?, 0);
        Ok::<_, Error>(handler.into_rows())
    })?;

    assert!(rows.is_empty());
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 1")?;
    assert_eq!(rows, [(1,)]);
    Ok(())
}

#[test]
fn exec_portal_insert_without_returning() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("CREATE TEMP TABLE portal_insert (id int4)")?;

    let mut handler = DropHandler::new();
    let row_count =
        conn.exec_portal("INSERT INTO portal_insert VALUES (1), (2)", (), |portal| {
            portal.exec(1, &mut handler)
        })?;

    assert_eq!(row_count, 0);
    assert_eq!(handler.rows_affected(), Some(2));
    let rows: Vec<(i32,)> = conn.query_collect("SELECT id FROM portal_insert")?;
    assert_eq!(rows, [(1,), (2,)]);
    Ok(())
}

#[test]
fn exec_portal_after_completion_returns_zero() -> Result<(), Error> {
    let mut conn = get_conn()?;
    for sql in [
        "CREATE TEMP TABLE portal_rows (id int4)",
        "INSERT INTO portal_rows VALUES (1), (2), (3)",
        "CREATE TEMP TABLE portal_log (sql text)",
        "PREPARE portal_statement AS SELECT id FROM portal_rows",
        "DECLARE portal_cursor CURSOR WITH HOLD FOR SELECT id FROM portal_rows",
        "CREATE PROCEDURE pg_temp.portal_procedure(INOUT n int4) LANGUAGE plpgsql
            AS $$ BEGIN INSERT INTO portal_log VALUES ('CALL'); COMMIT; END $$",
    ] {
        conn.query_drop(sql)?;
    }

    for (sql, expected_row_counts) in [
        ("SELECT id FROM portal_rows", [2, 1, 0]),
        ("VALUES (1), (2), (3)", [2, 1, 0]),
        ("EXECUTE portal_statement", [2, 1, 0]),
        ("FETCH 3 FROM portal_cursor", [2, 1, 0]),
        ("SHOW server_version", [1, 0, 0]),
        ("EXPLAIN SELECT 1", [1, 0, 0]),
        ("CALL pg_temp.portal_procedure(1)", [1, 0, 0]),
        (
            "INSERT INTO portal_log VALUES ('INSERT'), ('INSERT'), ('INSERT') RETURNING sql",
            [2, 1, 0],
        ),
        (
            "WITH inserted AS (INSERT INTO portal_log VALUES ('WITH') RETURNING sql)
                SELECT sql FROM inserted",
            [1, 0, 0],
        ),
        (
            "UPDATE portal_rows SET id = id + 10 RETURNING id",
            [2, 1, 0],
        ),
        ("DELETE FROM portal_rows RETURNING id", [2, 1, 0]),
    ] {
        let row_counts = conn.exec_portal(sql, (), |portal| {
            let mut row_counts = [0; 3];
            for row_count in &mut row_counts {
                *row_count = portal.exec(2, &mut DropHandler::new())?;
            }
            Ok::<_, Error>(row_counts)
        })?;
        assert_eq!(row_counts, expected_row_counts, "{sql}");
    }

    let logged: Vec<(String,)> = conn.query_collect("SELECT sql FROM portal_log")?;
    assert!(
        logged
            .iter()
            .map(|(sql,)| sql.as_str())
            .eq(["CALL", "INSERT", "INSERT", "INSERT", "WITH"]),
        "{logged:?}"
    );
    Ok(())
}
