//! Tests for the diesel integration.

#![cfg(feature = "diesel")]
#![allow(clippy::panic, clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::sync::atomic::{AtomicU32, Ordering};

use diesel::Connection as _;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{Integer, Text};

use zero_postgres::diesel::Connection;

static TABLE_COUNTER: AtomicU32 = AtomicU32::new(0);

fn get_conn() -> Result<Connection, Box<dyn std::error::Error>> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Ok(Connection::establish(&db_url)?)
}

fn unique_table_name() -> String {
    let id = TABLE_COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("diesel_test_{}", id)
}

// --- Connection ---

#[test]
fn establish() -> Result<(), Box<dyn std::error::Error>> {
    let _conn = get_conn()?;
    Ok(())
}

#[test]
fn establish_bad_url() {
    let result = Connection::establish("postgres://invalid_user_xxx@localhost/nonexistent_db_xxx");
    assert!(result.is_err());
}

// --- SimpleConnection::batch_execute ---

#[test]
fn batch_execute() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, name TEXT NOT NULL);
         INSERT INTO {} (name) VALUES ('alice');
         INSERT INTO {} (name) VALUES ('bob');",
        table, table, table
    ))?;

    let count: i64 = diesel::sql_query(format!("SELECT COUNT(*) as count FROM {}", table))
        .get_result::<CountRow>(&mut conn)?
        .count;
    assert_eq!(count, 2);
    Ok(())
}

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}

// --- sql_query with bind parameters ---

#[test]
fn sql_query_with_binds() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, name TEXT NOT NULL, age INT NOT NULL)",
        table
    ))?;

    diesel::sql_query(format!("INSERT INTO {} (name, age) VALUES ($1, $2)", table))
        .bind::<Text, _>("alice")
        .bind::<Integer, _>(30)
        .execute(&mut conn)?;

    diesel::sql_query(format!("INSERT INTO {} (name, age) VALUES ($1, $2)", table))
        .bind::<Text, _>("bob")
        .bind::<Integer, _>(25)
        .execute(&mut conn)?;

    #[derive(QueryableByName, Debug, PartialEq)]
    struct Person {
        #[diesel(sql_type = Text)]
        name: String,
        #[diesel(sql_type = Integer)]
        age: i32,
    }

    let people: Vec<Person> =
        diesel::sql_query(format!("SELECT name, age FROM {} ORDER BY age", table))
            .load(&mut conn)?;

    assert_eq!(people.len(), 2);
    assert_eq!(people[0].name, "bob");
    assert_eq!(people[0].age, 25);
    assert_eq!(people[1].name, "alice");
    assert_eq!(people[1].age, 30);
    Ok(())
}

// --- execute_returning_count ---

#[test]
fn execute_returning_count() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, value INT NOT NULL)",
        table
    ))?;

    let inserted = diesel::sql_query(format!(
        "INSERT INTO {} (value) VALUES (1), (2), (3)",
        table
    ))
    .execute(&mut conn)?;
    assert_eq!(inserted, 3);

    let updated =
        diesel::sql_query(format!("UPDATE {} SET value = value + 10", table)).execute(&mut conn)?;
    assert_eq!(updated, 3);

    let deleted =
        diesel::sql_query(format!("DELETE FROM {} WHERE value > 11", table)).execute(&mut conn)?;
    assert_eq!(deleted, 2);
    Ok(())
}

// --- Transactions ---

#[test]
fn transaction_commit() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, value INT NOT NULL)",
        table
    ))?;

    conn.transaction::<_, diesel::result::Error, _>(|conn| {
        diesel::sql_query(format!("INSERT INTO {} (value) VALUES (42)", table)).execute(conn)?;
        Ok(())
    })?;

    let count: CountRow = diesel::sql_query(format!("SELECT COUNT(*) as count FROM {}", table))
        .get_result(&mut conn)?;
    assert_eq!(count.count, 1);
    Ok(())
}

#[test]
fn transaction_rollback() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, value INT NOT NULL)",
        table
    ))?;

    let result: QueryResult<()> = conn.transaction(|conn| {
        diesel::sql_query(format!("INSERT INTO {} (value) VALUES (42)", table)).execute(conn)?;
        Err(diesel::result::Error::RollbackTransaction)
    });
    assert!(result.is_err());

    let count: CountRow = diesel::sql_query(format!("SELECT COUNT(*) as count FROM {}", table))
        .get_result(&mut conn)?;
    assert_eq!(count.count, 0);
    Ok(())
}

// --- NULL handling ---

#[test]
fn nullable_values() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, name TEXT)",
        table
    ))?;

    diesel::sql_query(format!("INSERT INTO {} (name) VALUES ('hello')", table))
        .execute(&mut conn)?;
    diesel::sql_query(format!("INSERT INTO {} (name) VALUES (NULL)", table)).execute(&mut conn)?;

    #[derive(QueryableByName, Debug)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
        name: Option<String>,
    }

    let rows: Vec<Row> =
        diesel::sql_query(format!("SELECT name FROM {} ORDER BY id", table)).load(&mut conn)?;

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].name.as_deref(), Some("hello"));
    assert!(rows[1].name.is_none());
    Ok(())
}

// --- Error mapping ---

#[test]
fn unique_violation() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!("CREATE TEMP TABLE {} (id INT PRIMARY KEY)", table))?;

    diesel::sql_query(format!("INSERT INTO {} (id) VALUES (1)", table)).execute(&mut conn)?;

    let result =
        diesel::sql_query(format!("INSERT INTO {} (id) VALUES (1)", table)).execute(&mut conn);

    match result {
        Err(diesel::result::Error::DatabaseError(kind, _)) => {
            assert_eq!(kind, diesel::result::DatabaseErrorKind::UniqueViolation);
        }
        other => panic!("Expected UniqueViolation, got {:?}", other),
    }
    Ok(())
}

#[test]
fn not_null_violation() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, name TEXT NOT NULL)",
        table
    ))?;

    let result =
        diesel::sql_query(format!("INSERT INTO {} (name) VALUES (NULL)", table)).execute(&mut conn);

    match result {
        Err(diesel::result::Error::DatabaseError(kind, _)) => {
            assert_eq!(kind, diesel::result::DatabaseErrorKind::NotNullViolation);
        }
        other => panic!("Expected NotNullViolation, got {:?}", other),
    }
    Ok(())
}

#[test]
fn foreign_key_violation() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let parent = unique_table_name();
    let child = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id INT PRIMARY KEY);
         CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, parent_id INT NOT NULL REFERENCES {}(id))",
        parent, child, parent
    ))?;

    let result = diesel::sql_query(format!("INSERT INTO {} (parent_id) VALUES (999)", child))
        .execute(&mut conn);

    match result {
        Err(diesel::result::Error::DatabaseError(kind, _)) => {
            assert_eq!(kind, diesel::result::DatabaseErrorKind::ForeignKeyViolation);
        }
        other => panic!("Expected ForeignKeyViolation, got {:?}", other),
    }
    Ok(())
}

#[test]
fn check_violation() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, age INT NOT NULL CHECK (age >= 0))",
        table
    ))?;

    let result =
        diesel::sql_query(format!("INSERT INTO {} (age) VALUES (-1)", table)).execute(&mut conn);

    match result {
        Err(diesel::result::Error::DatabaseError(kind, _)) => {
            assert_eq!(kind, diesel::result::DatabaseErrorKind::CheckViolation);
        }
        other => panic!("Expected CheckViolation, got {:?}", other),
    }
    Ok(())
}

#[test]
fn exclusion_violation() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, during INT4RANGE NOT NULL, \
         EXCLUDE USING gist (during WITH &&))",
        table
    ))?;

    diesel::sql_query(format!("INSERT INTO {} (during) VALUES ('[1,10)')", table))
        .execute(&mut conn)?;

    let result = diesel::sql_query(format!("INSERT INTO {} (during) VALUES ('[5,15)')", table))
        .execute(&mut conn);

    match result {
        Err(diesel::result::Error::DatabaseError(kind, _)) => {
            assert_eq!(kind, diesel::result::DatabaseErrorKind::ExclusionViolation);
        }
        other => panic!("Expected ExclusionViolation, got {:?}", other),
    }
    Ok(())
}

#[test]
fn read_only_transaction() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    // Temp tables stay writable in read-only transactions, so use a regular table.
    conn.batch_execute("SET default_transaction_read_only = on")?;

    let result = diesel::sql_query(format!("CREATE TABLE {} (id INT)", table)).execute(&mut conn);

    match result {
        Err(diesel::result::Error::DatabaseError(kind, _)) => {
            assert_eq!(kind, diesel::result::DatabaseErrorKind::ReadOnlyTransaction);
        }
        other => panic!("Expected ReadOnlyTransaction, got {:?}", other),
    }
    Ok(())
}

// --- Error info preservation ---

#[test]
fn error_info_details() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!("CREATE TEMP TABLE {} (id INT PRIMARY KEY)", table))?;

    diesel::sql_query(format!("INSERT INTO {} (id) VALUES (1)", table)).execute(&mut conn)?;

    let result =
        diesel::sql_query(format!("INSERT INTO {} (id) VALUES (1)", table)).execute(&mut conn);

    match result {
        Err(diesel::result::Error::DatabaseError(_, info)) => {
            assert!(info.message().contains("duplicate key"));
            assert!(info.table_name().is_some());
            assert!(info.constraint_name().is_some());
        }
        other => panic!("Expected DatabaseError, got {:?}", other),
    }
    Ok(())
}

// --- Multiple types ---

#[test]
fn various_types() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (
            i INT NOT NULL,
            t TEXT NOT NULL,
            b BOOLEAN NOT NULL,
            f REAL NOT NULL
        )",
        table
    ))?;

    diesel::sql_query(format!(
        "INSERT INTO {} (i, t, b, f) VALUES ($1, $2, $3, $4)",
        table
    ))
    .bind::<Integer, _>(42)
    .bind::<Text, _>("hello")
    .bind::<diesel::sql_types::Bool, _>(true)
    .bind::<diesel::sql_types::Float, _>(1.23_f32)
    .execute(&mut conn)?;

    #[derive(QueryableByName, Debug)]
    struct Row {
        #[diesel(sql_type = Integer)]
        i: i32,
        #[diesel(sql_type = Text)]
        t: String,
        #[diesel(sql_type = diesel::sql_types::Bool)]
        b: bool,
        #[diesel(sql_type = diesel::sql_types::Float)]
        f: f32,
    }

    let rows: Vec<Row> =
        diesel::sql_query(format!("SELECT i, t, b, f FROM {}", table)).load(&mut conn)?;

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].i, 42);
    assert_eq!(rows[0].t, "hello");
    assert!(rows[0].b);
    assert!((rows[0].f - 1.23).abs() < 0.01);
    Ok(())
}

// --- Empty result set ---

#[test]
fn empty_result() -> Result<(), Box<dyn std::error::Error>> {
    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id SERIAL PRIMARY KEY, name TEXT NOT NULL)",
        table
    ))?;

    #[derive(QueryableByName, Debug)]
    #[expect(dead_code)]
    struct Row {
        #[diesel(sql_type = Text)]
        name: String,
    }

    let rows: Vec<Row> =
        diesel::sql_query(format!("SELECT name FROM {}", table)).load(&mut conn)?;

    assert!(rows.is_empty());
    Ok(())
}

// --- Numeric bind parameters ---

#[test]
fn numeric_bind() -> Result<(), Box<dyn std::error::Error>> {
    use diesel::pg::data_types::PgNumeric;
    use diesel::sql_types::Numeric;

    let mut conn = get_conn()?;
    let table = unique_table_name();
    conn.batch_execute(&format!(
        "CREATE TEMP TABLE {} (id INT NOT NULL, n NUMERIC, m NUMERIC(10,2))",
        table
    ))?;

    #[derive(QueryableByName, Debug)]
    struct TextRow {
        #[diesel(sql_type = Text)]
        t: String,
    }

    let cases = [
        (
            PgNumeric::Positive {
                weight: 0,
                scale: 2,
                digits: vec![12, 3400],
            },
            "12.34",
        ),
        (
            PgNumeric::Negative {
                weight: 1,
                scale: 0,
                digits: vec![1, 0],
            },
            "-10000",
        ),
        (
            PgNumeric::Positive {
                weight: 0,
                scale: 3,
                digits: vec![],
            },
            "0.000",
        ),
        (PgNumeric::NaN, "NaN"),
    ];
    for (value, expected) in cases.iter() {
        let row: TextRow = diesel::sql_query("SELECT $1::numeric::text AS t")
            .bind::<Numeric, _>(value)
            .get_result(&mut conn)?;
        assert_eq!(row.t, *expected);
    }

    for (id, value) in [
        PgNumeric::Positive {
            weight: 0,
            scale: 3,
            digits: vec![1, 2345],
        },
        PgNumeric::Negative {
            weight: -1,
            scale: 3,
            digits: vec![50],
        },
    ]
    .iter()
    .enumerate()
    {
        diesel::sql_query(format!(
            "INSERT INTO {} (id, n, m) VALUES ($1, $2, $3)",
            table
        ))
        .bind::<Integer, _>(id as i32)
        .bind::<Numeric, _>(value)
        .bind::<Numeric, _>(value)
        .execute(&mut conn)?;
    }

    #[derive(QueryableByName, Debug, PartialEq)]
    struct StoredRow {
        #[diesel(sql_type = Text)]
        n: String,
        #[diesel(sql_type = Text)]
        m: String,
        #[diesel(sql_type = Numeric)]
        raw: PgNumeric,
    }
    let rows: Vec<StoredRow> = diesel::sql_query(format!(
        "SELECT n::text AS n, m::text AS m, n AS raw FROM {} ORDER BY id",
        table
    ))
    .load(&mut conn)?;
    assert_eq!(
        rows,
        vec![
            StoredRow {
                n: "1.234".to_string(),
                m: "1.23".to_string(),
                raw: PgNumeric::Positive {
                    weight: 0,
                    scale: 3,
                    digits: vec![1, 2340],
                },
            },
            StoredRow {
                n: "-0.005".to_string(),
                m: "-0.01".to_string(),
                raw: PgNumeric::Negative {
                    weight: -1,
                    scale: 3,
                    digits: vec![50],
                },
            },
        ]
    );

    let overflow = diesel::sql_query(format!("INSERT INTO {} (id, m) VALUES (9, $1)", table))
        .bind::<Numeric, _>(PgNumeric::Positive {
            weight: 2,
            scale: 0,
            digits: vec![1],
        })
        .execute(&mut conn);
    match overflow {
        Err(diesel::result::Error::DatabaseError(_, info)) => {
            assert!(
                info.message().contains("numeric field overflow"),
                "{}",
                info.message()
            );
        }
        other => panic!("Expected DatabaseError, got {:?}", other),
    }

    let row: TextRow = diesel::sql_query("SELECT $1::numeric::text AS t")
        .bind::<Numeric, _>(PgNumeric::Positive {
            weight: 0,
            scale: 1,
            digits: vec![7, 5000],
        })
        .get_result(&mut conn)?;
    assert_eq!(row.t, "7.5");
    Ok(())
}
