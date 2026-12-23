//! Tests for FromRow derive macro.
//!
//! Run with: cargo test --features derive --test derive

#![allow(dead_code, clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use zero_postgres::conversion::{ConnContext, FromRow};
use zero_postgres::r#macro::FromRow;
use zero_postgres::protocol::backend::query::{DataRow, FieldDescription, FieldDescriptionTail};
use zero_postgres::protocol::types::{Oid, oid};
use zero_postgres::sync::Conn;
use zero_postgres::{ConversionReason, Error, RowDecodeError, ValueDecodeError};
use zerocopy::byteorder::big_endian::{I16 as I16BE, I32 as I32BE, U16 as U16BE};

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

// ============================================================================
// Struct definitions
// ============================================================================

#[derive(Debug, PartialEq, FromRow)]
struct User {
    id: i64,
    name: String,
    age: i32,
}

#[derive(Debug, PartialEq, FromRow)]
struct UserWithOptional {
    id: i64,
    name: String,
    email: Option<String>,
}

#[derive(Debug, PartialEq, FromRow)]
#[from_row(strict)]
struct StrictUser {
    id: i64,
    name: String,
}

#[derive(Debug, PartialEq, FromRow)]
struct IntTypes {
    tiny: i16,
    small: i16,
    medium: i32,
    big: i64,
}

#[derive(Debug, PartialEq, FromRow)]
struct FloatTypes {
    float_val: f32,
    double_val: f64,
}

#[derive(Debug, PartialEq, FromRow)]
struct RawIdentifier {
    r#type: String,
}

#[derive(Debug, PartialEq, FromRow)]
struct SetSuffixedField {
    a: i32,
    a_set: i32,
}

#[derive(Debug, PartialEq, FromRow)]
struct PartialUser {
    name: String,
}

// ============================================================================
// Tests
// ============================================================================

#[test]
fn exec_collect_basic() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_users")?;
    conn.query_drop(
        "CREATE TABLE test_derive_users (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            age INT NOT NULL
        )",
    )?;

    let stmt = conn.prepare("INSERT INTO test_derive_users (id, name, age) VALUES ($1, $2, $3)")?;
    conn.exec_drop(&stmt, (1i64, "Alice", 25i32))?;
    conn.exec_drop(&stmt, (2i64, "Bob", 30i32))?;

    let stmt = conn.prepare("SELECT id, name, age FROM test_derive_users ORDER BY id")?;
    let users: Vec<User> = conn.exec_collect(&stmt, ())?;

    assert_eq!(users.len(), 2);
    assert_eq!(
        users[0],
        User {
            id: 1,
            name: "Alice".to_string(),
            age: 25
        }
    );
    assert_eq!(
        users[1],
        User {
            id: 2,
            name: "Bob".to_string(),
            age: 30
        }
    );

    conn.query_drop("DROP TABLE test_derive_users")?;
    Ok(())
}

#[test]
fn exec_first() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_first")?;
    conn.query_drop(
        "CREATE TABLE test_derive_first (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            age INT NOT NULL
        )",
    )?;

    let stmt = conn.prepare("INSERT INTO test_derive_first (id, name, age) VALUES ($1, $2, $3)")?;
    conn.exec_drop(&stmt, (1i64, "Alice", 25i32))?;

    let stmt = conn.prepare("SELECT id, name, age FROM test_derive_first WHERE id = $1")?;

    let user: Option<User> = conn.exec_first(&stmt, (1i64,))?;
    assert_eq!(
        user,
        Some(User {
            id: 1,
            name: "Alice".to_string(),
            age: 25
        })
    );

    let user: Option<User> = conn.exec_first(&stmt, (999i64,))?;
    assert_eq!(user, None);

    conn.query_drop("DROP TABLE test_derive_first")?;
    Ok(())
}

#[test]
fn exec_foreach() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_foreach")?;
    conn.query_drop(
        "CREATE TABLE test_derive_foreach (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            age INT NOT NULL
        )",
    )?;

    let stmt =
        conn.prepare("INSERT INTO test_derive_foreach (id, name, age) VALUES ($1, $2, $3)")?;
    conn.exec_drop(&stmt, (1i64, "Alice", 25i32))?;
    conn.exec_drop(&stmt, (2i64, "Bob", 30i32))?;

    let stmt = conn.prepare("SELECT id, name, age FROM test_derive_foreach ORDER BY id")?;

    let mut names = Vec::new();
    conn.exec_foreach(&stmt, (), |user: User| {
        names.push(user.name);
        Ok::<_, Error>(())
    })?;

    assert_eq!(names, vec!["Alice", "Bob"]);

    conn.query_drop("DROP TABLE test_derive_foreach")?;
    Ok(())
}

#[test]
fn optional_field() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_optional")?;
    conn.query_drop(
        "CREATE TABLE test_derive_optional (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            email VARCHAR(255)
        )",
    )?;

    let stmt =
        conn.prepare("INSERT INTO test_derive_optional (id, name, email) VALUES ($1, $2, $3)")?;
    conn.exec_drop(&stmt, (1i64, "Alice", Some("alice@example.com")))?;
    conn.exec_drop(&stmt, (2i64, "Bob", None::<String>))?;

    let stmt = conn.prepare("SELECT id, name, email FROM test_derive_optional ORDER BY id")?;
    let users: Vec<UserWithOptional> = conn.exec_collect(&stmt, ())?;

    assert_eq!(users[0].email, Some("alice@example.com".to_string()));
    assert_eq!(users[1].email, None);

    conn.query_drop("DROP TABLE test_derive_optional")?;
    Ok(())
}

#[test]
fn skip_unknown_columns() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_skip")?;
    conn.query_drop(
        "CREATE TABLE test_derive_skip (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            age INT NOT NULL,
            extra_column VARCHAR(255)
        )",
    )?;

    let stmt = conn.prepare(
        "INSERT INTO test_derive_skip (id, name, age, extra_column) VALUES ($1, $2, $3, $4)",
    )?;
    conn.exec_drop(&stmt, (1i64, "Alice", 25i32, "ignored"))?;

    // Select all columns including extra_column, but PartialUser only has 'name'
    let stmt = conn.prepare("SELECT id, name, age, extra_column FROM test_derive_skip")?;
    let users: Vec<PartialUser> = conn.exec_collect(&stmt, ())?;

    assert_eq!(users.len(), 1);
    assert_eq!(users[0].name, "Alice");

    conn.query_drop("DROP TABLE test_derive_skip")?;
    Ok(())
}

#[test]
fn strict_mode_unknown_column() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_strict")?;
    conn.query_drop(
        "CREATE TABLE test_derive_strict (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            extra VARCHAR(255)
        )",
    )?;

    let stmt =
        conn.prepare("INSERT INTO test_derive_strict (id, name, extra) VALUES ($1, $2, $3)")?;
    conn.exec_drop(&stmt, (1i64, "Alice", "extra"))?;

    // StrictUser expects only id and name, but we're selecting extra too
    let stmt = conn.prepare("SELECT id, name, extra FROM test_derive_strict")?;
    let result: Result<Vec<StrictUser>, _> = conn.exec_collect(&stmt, ());

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(
        matches!(&err, Error::Decode(RowDecodeError::Shape { reason, .. }) if reason.contains("unknown column")),
        "{err}"
    );

    conn.query_drop("DROP TABLE test_derive_strict")?;
    Ok(())
}

#[test]
fn missing_column() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_missing")?;
    conn.query_drop(
        "CREATE TABLE test_derive_missing (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL
        )",
    )?;

    let stmt = conn.prepare("INSERT INTO test_derive_missing (id, name) VALUES ($1, $2)")?;
    conn.exec_drop(&stmt, (1i64, "Alice"))?;

    // User expects id, name, age - but age is not in the result
    let stmt = conn.prepare("SELECT id, name FROM test_derive_missing")?;
    let result: Result<Vec<User>, _> = conn.exec_collect(&stmt, ());

    assert!(result.is_err());
    let err = result.unwrap_err();
    assert!(
        matches!(&err, Error::Decode(RowDecodeError::Shape { reason, .. }) if reason.contains("missing column")),
        "{err}"
    );

    conn.query_drop("DROP TABLE test_derive_missing")?;
    Ok(())
}

fn assert_duplicate_column<T: std::fmt::Debug>(result: Result<T, Error>) {
    let err = result.unwrap_err();
    assert!(
        matches!(&err, Error::Decode(RowDecodeError::Shape { reason, .. }) if reason.contains("duplicate column")),
        "{err}"
    );
}

#[test]
fn duplicate_column_exec() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let sql = "SELECT 1::int8 AS id, 'a'::text AS name, 'b'::text AS name, 3::int4 AS age";
    let stmt = conn.prepare(sql)?;
    assert_duplicate_column(conn.exec_collect::<User, _, _>(&stmt, ()));
    assert_duplicate_column(conn.exec_first::<User, _, _>(&stmt, ()));
    assert_duplicate_column(conn.exec_collect::<User, _, _>(sql, ()));

    let mut seen = 0;
    let result = conn.exec_foreach(&stmt, (), |_: User| {
        seen += 1;
        Ok::<_, Error>(())
    });
    assert_duplicate_column(result);
    assert_eq!(seen, 0);

    let stmt = conn.prepare("SELECT 1::int8 AS id, 2::int8 AS id, 'a'::text AS name")?;
    assert_duplicate_column(conn.exec_collect::<StrictUser, _, _>(&stmt, ()));

    let stmt = conn.prepare(
        "SELECT g::int8 AS id, 'a'::text AS name, g::int4 AS age, g::int4 AS age FROM generate_series(1, 3) g",
    )?;
    assert_duplicate_column(conn.exec_collect::<User, _, _>(&stmt, ()));

    let stmt = conn.prepare("SELECT 1::int8 AS id, 'Alice'::text AS name, 25::int4 AS age")?;
    let users: Vec<User> = conn.exec_collect(&stmt, ())?;
    assert_eq!(
        users,
        vec![User {
            id: 1,
            name: "Alice".to_string(),
            age: 25
        }]
    );
    let strict: Option<StrictUser> =
        conn.exec_first("SELECT 2::int8 AS id, 'Bob'::text AS name", ())?;
    assert_eq!(
        strict,
        Some(StrictUser {
            id: 2,
            name: "Bob".to_string()
        })
    );
    Ok(())
}

#[test]
fn duplicate_column_query() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let sql = "SELECT 1::int8 AS id, 'a'::text AS name, 'b'::text AS name, 3::int4 AS age";
    assert_duplicate_column(conn.query_collect::<User>(sql));
    assert_duplicate_column(conn.query_first::<User>(sql));

    let mut seen = 0;
    let result = conn.query_foreach(sql, |_: User| {
        seen += 1;
        Ok::<_, Error>(())
    });
    assert_duplicate_column(result);
    assert_eq!(seen, 0);

    assert_duplicate_column(
        conn.query_collect::<StrictUser>("SELECT 1::int8 AS id, 2::int8 AS id, 'a'::text AS name"),
    );
    assert_duplicate_column(conn.query_collect::<User>(
        "SELECT g::int8 AS id, 'a'::text AS name, g::int4 AS age, g::int4 AS age FROM generate_series(1, 3) g",
    ));

    let users: Vec<User> =
        conn.query_collect("SELECT 1::int8 AS id, 'Alice'::text AS name, 25::int4 AS age")?;
    assert_eq!(
        users,
        vec![User {
            id: 1,
            name: "Alice".to_string(),
            age: 25
        }]
    );
    let strict: Option<StrictUser> =
        conn.query_first("SELECT 2::int8 AS id, 'Bob'::text AS name")?;
    assert_eq!(
        strict,
        Some(StrictUser {
            id: 2,
            name: "Bob".to_string()
        })
    );
    Ok(())
}

#[test]
fn duplicate_column_with_null() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let null_first =
        "SELECT 1::int8 AS id, 'a'::text AS name, NULL::text AS email, 'x'::text AS email";
    let null_second =
        "SELECT 1::int8 AS id, 'a'::text AS name, 'x'::text AS email, NULL::text AS email";
    let both_null =
        "SELECT 1::int8 AS id, 'a'::text AS name, NULL::text AS email, NULL::text AS email";
    for sql in [null_first, null_second, both_null] {
        assert_duplicate_column(conn.query_collect::<UserWithOptional>(sql));
        let stmt = conn.prepare(sql)?;
        assert_duplicate_column(conn.exec_collect::<UserWithOptional, _, _>(&stmt, ()));
    }

    let rows: Vec<UserWithOptional> = conn.exec_collect(
        "SELECT 1::int8 AS id, 'a'::text AS name, NULL::text AS email",
        (),
    )?;
    assert_eq!(
        rows,
        vec![UserWithOptional {
            id: 1,
            name: "a".to_string(),
            email: None
        }]
    );
    Ok(())
}

#[test]
fn duplicate_unknown_column_skipped() -> Result<(), Error> {
    let mut conn = get_conn()?;

    let sql = "SELECT 1 AS extra, 'Alice'::text AS name, 2 AS extra, NULL::text AS extra";
    let users: Vec<PartialUser> = conn.query_collect(sql)?;
    assert_eq!(
        users,
        vec![PartialUser {
            name: "Alice".to_string()
        }]
    );
    let stmt = conn.prepare(sql)?;
    let users: Vec<PartialUser> = conn.exec_collect(&stmt, ())?;
    assert_eq!(
        users,
        vec![PartialUser {
            name: "Alice".to_string()
        }]
    );

    let result = conn.exec_collect::<StrictUser, _, _>(
        "SELECT 1::int8 AS id, 'a'::text AS name, 1 AS extra, 2 AS extra",
        (),
    );
    let err = result.unwrap_err();
    assert!(
        matches!(&err, Error::Decode(RowDecodeError::Shape { reason, .. }) if reason.contains("unknown column")),
        "{err}"
    );

    let users: Vec<PartialUser> = conn.exec_collect(&stmt, ())?;
    assert_eq!(users.len(), 1);
    Ok(())
}

#[tokio::test]
async fn duplicate_column_async() -> Result<(), Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    let mut conn = zero_postgres::tokio::Conn::new(db_url.as_str()).await?;

    let sql = "SELECT 1::int8 AS id, 'a'::text AS name, 'b'::text AS name, 3::int4 AS age";
    assert_duplicate_column(conn.query_collect::<User>(sql).await);
    assert_duplicate_column(conn.query_first::<User>(sql).await);
    let stmt = conn.prepare(sql).await?;
    assert_duplicate_column(conn.exec_collect::<User, _, _>(&stmt, ()).await);
    assert_duplicate_column(conn.exec_first::<User, _, _>(&stmt, ()).await);

    let null_first =
        "SELECT 1::int8 AS id, 'a'::text AS name, NULL::text AS email, 'x'::text AS email";
    assert_duplicate_column(conn.query_collect::<UserWithOptional>(null_first).await);
    assert_duplicate_column(
        conn.exec_collect::<UserWithOptional, _, _>(null_first, ())
            .await,
    );
    assert_duplicate_column(
        conn.exec_collect::<StrictUser, _, _>(
            "SELECT 1::int8 AS id, 2::int8 AS id, 'a'::text AS name",
            (),
        )
        .await,
    );

    let unknown = "SELECT 1 AS extra, 'Alice'::text AS name, 2 AS extra";
    let users: Vec<PartialUser> = conn.query_collect(unknown).await?;
    assert_eq!(users.len(), 1);
    let users: Vec<PartialUser> = conn.exec_collect(unknown, ()).await?;
    assert_eq!(users.len(), 1);

    let user: Option<User> = conn
        .exec_first(
            "SELECT 1::int8 AS id, 'Alice'::text AS name, 25::int4 AS age",
            (),
        )
        .await?;
    assert_eq!(
        user,
        Some(User {
            id: 1,
            name: "Alice".to_string(),
            age: 25
        })
    );
    Ok(())
}

#[test]
fn column_order_independence() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_order")?;
    conn.query_drop(
        "CREATE TABLE test_derive_order (
            id BIGINT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            age INT NOT NULL
        )",
    )?;

    let stmt = conn.prepare("INSERT INTO test_derive_order (id, name, age) VALUES ($1, $2, $3)")?;
    conn.exec_drop(&stmt, (1i64, "Alice", 25i32))?;

    // Select columns in different order than struct definition
    let stmt = conn.prepare("SELECT age, id, name FROM test_derive_order")?;
    let users: Vec<User> = conn.exec_collect(&stmt, ())?;

    assert_eq!(
        users[0],
        User {
            id: 1,
            name: "Alice".to_string(),
            age: 25
        }
    );

    conn.query_drop("DROP TABLE test_derive_order")?;
    Ok(())
}

#[test]
fn int_types() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_ints")?;
    conn.query_drop(
        "CREATE TABLE test_derive_ints (
            tiny SMALLINT,
            small SMALLINT,
            medium INT,
            big BIGINT
        )",
    )?;

    let stmt = conn.prepare(
        "INSERT INTO test_derive_ints (tiny, small, medium, big) VALUES ($1, $2, $3, $4)",
    )?;
    conn.exec_drop(&stmt, (-1i16, -100i16, -10000i32, -1000000i64))?;

    let stmt = conn.prepare("SELECT tiny, small, medium, big FROM test_derive_ints")?;
    let rows: Vec<IntTypes> = conn.exec_collect(&stmt, ())?;

    assert_eq!(
        rows[0],
        IntTypes {
            tiny: -1,
            small: -100,
            medium: -10000,
            big: -1000000
        }
    );

    conn.query_drop("DROP TABLE test_derive_ints")?;
    Ok(())
}

#[test]
fn float_types() -> Result<(), Error> {
    let mut conn = get_conn()?;

    conn.query_drop("DROP TABLE IF EXISTS test_derive_floats")?;
    conn.query_drop(
        "CREATE TABLE test_derive_floats (
            float_val REAL,
            double_val DOUBLE PRECISION
        )",
    )?;

    let stmt =
        conn.prepare("INSERT INTO test_derive_floats (float_val, double_val) VALUES ($1, $2)")?;
    conn.exec_drop(&stmt, (1.23f32, 4.56f64))?;

    let stmt = conn.prepare("SELECT float_val, double_val FROM test_derive_floats")?;
    let rows: Vec<FloatTypes> = conn.exec_collect(&stmt, ())?;

    assert!((rows[0].float_val - 1.23).abs() < 0.001);
    assert!((rows[0].double_val - 4.56).abs() < 0.00001);

    conn.query_drop("DROP TABLE test_derive_floats")?;
    Ok(())
}

#[test]
fn raw_identifier_field() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let expected = RawIdentifier {
        r#type: "admin".to_string(),
    };

    let text: Option<RawIdentifier> = conn.query_first("SELECT 'admin' AS type")?;
    assert_eq!(text.as_ref(), Some(&expected));

    let binary: Option<RawIdentifier> = conn.exec_first("SELECT 'admin'::text AS type", ())?;
    assert_eq!(binary, Some(expected));
    Ok(())
}

#[test]
fn field_named_like_another_field_with_set_suffix() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let expected = SetSuffixedField { a: 1, a_set: 2 };

    let text: Option<SetSuffixedField> = conn.query_first("SELECT 1 AS a, 2 AS a_set")?;
    assert_eq!(text.as_ref(), Some(&expected));

    let binary: Option<SetSuffixedField> = conn.exec_first("SELECT 1 AS a, 2 AS a_set", ())?;
    assert_eq!(binary, Some(expected));
    Ok(())
}

fn text_tail() -> FieldDescriptionTail {
    FieldDescriptionTail {
        table_oid: Oid::new(0),
        column_id: I16BE::new(0),
        type_oid: oid::TEXT,
        type_size: I16BE::new(-1),
        type_modifier: I32BE::new(-1),
        format: U16BE::new(0),
    }
}

fn decode_user_with_optional(
    payload: &[u8],
    binary: bool,
) -> Result<UserWithOptional, RowDecodeError> {
    let tail = text_tail();
    let mut id_tail = text_tail();
    id_tail.type_oid = oid::INT8;
    let cols = [
        FieldDescription {
            name: "id",
            tail: &id_tail,
        },
        FieldDescription {
            name: "name",
            tail: &tail,
        },
        FieldDescription {
            name: "email",
            tail: &tail,
        },
    ];
    let row = DataRow::parse(payload).unwrap();
    let context = ConnContext::default();
    if binary {
        UserWithOptional::from_row_binary(&cols, row, &context)
    } else {
        UserWithOptional::from_row_text(&cols, row, &context)
    }
}

fn decode_user(payload: &[u8], binary: bool) -> Result<User, RowDecodeError> {
    let tail = text_tail();
    let mut id_tail = text_tail();
    id_tail.type_oid = oid::INT8;
    let mut age_tail = text_tail();
    age_tail.type_oid = oid::INT4;
    let cols = [
        FieldDescription {
            name: "id",
            tail: &id_tail,
        },
        FieldDescription {
            name: "name",
            tail: &tail,
        },
        FieldDescription {
            name: "age",
            tail: &age_tail,
        },
    ];
    let row = DataRow::parse(payload).unwrap();
    let context = ConnContext::default();
    if binary {
        User::from_row_binary(&cols, row, &context)
    } else {
        User::from_row_text(&cols, row, &context)
    }
}

fn assert_malformed_column<T: std::fmt::Debug>(
    result: Result<T, RowDecodeError>,
    expected_index: usize,
    expected_oid: Oid,
    expected: &str,
) {
    assert!(
        matches!(
            &result,
            Err(RowDecodeError::Column {
                index,
                source: ValueDecodeError {
                    oid,
                    reason: ConversionReason::Malformed(message),
                    ..
                },
            }) if *index == expected_index && *oid == expected_oid && *message == expected
        ),
        "expected column {expected_index} Malformed({expected:?}), got {result:?}"
    );
}

const TEXT_ID_AND_NAME: &[u8] = &[0, 2, 0, 0, 0, 1, b'1', 0, 0, 0, 1, b'a'];
const BINARY_ID_AND_NAME: &[u8] = &[0, 2, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, b'a'];

#[test]
fn derive_decodes_data_row_without_server() {
    let text = [0, 3, 0, 0, 0, 1, b'1', 0, 0, 0, 1, b'a', 255, 255, 255, 255];
    assert_eq!(
        decode_user_with_optional(&text, false).unwrap(),
        UserWithOptional {
            id: 1,
            name: "a".to_string(),
            email: None,
        }
    );
    let binary = [
        0, 3, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, b'a', 255, 255, 255, 255,
    ];
    assert_eq!(
        decode_user_with_optional(&binary, true).unwrap(),
        UserWithOptional {
            id: 1,
            name: "a".to_string(),
            email: None,
        }
    );
}

#[test]
fn derive_rejects_missing_value_for_option_field() {
    assert_malformed_column(
        decode_user_with_optional(TEXT_ID_AND_NAME, false),
        2,
        Oid::new(25),
        "DataRow: missing value",
    );
    assert_malformed_column(
        decode_user_with_optional(BINARY_ID_AND_NAME, true),
        2,
        Oid::new(25),
        "DataRow: missing value",
    );
}

#[test]
fn derive_rejects_missing_value_for_non_option_field() {
    assert_malformed_column(
        decode_user(TEXT_ID_AND_NAME, false),
        2,
        Oid::new(23),
        "DataRow: missing value",
    );
    assert_malformed_column(
        decode_user(BINARY_ID_AND_NAME, true),
        2,
        Oid::new(23),
        "DataRow: missing value",
    );
}

#[test]
fn derive_rejects_negative_value_length_other_than_null() {
    let mut text = TEXT_ID_AND_NAME.to_vec();
    text[1] = 3;
    text.extend_from_slice(&(-2i32).to_be_bytes());
    let mut binary = BINARY_ID_AND_NAME.to_vec();
    binary[1] = 3;
    binary.extend_from_slice(&(-2i32).to_be_bytes());
    assert_malformed_column(
        decode_user_with_optional(&text, false),
        2,
        Oid::new(25),
        "DataRow: invalid value length",
    );
    assert_malformed_column(
        decode_user_with_optional(&binary, true),
        2,
        Oid::new(25),
        "DataRow: invalid value length",
    );
    assert_malformed_column(
        decode_user(&text, false),
        2,
        Oid::new(23),
        "DataRow: invalid value length",
    );
    assert_malformed_column(
        decode_user(&binary, true),
        2,
        Oid::new(23),
        "DataRow: invalid value length",
    );
}

#[test]
fn derive_rejects_truncated_value() {
    let mut text = TEXT_ID_AND_NAME.to_vec();
    text[1] = 3;
    text.extend_from_slice(&[0, 0, 0, 2, b'x']);
    let mut binary = BINARY_ID_AND_NAME.to_vec();
    binary[1] = 3;
    binary.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0]);
    assert_malformed_column(
        decode_user_with_optional(&text, false),
        2,
        Oid::new(25),
        "DataRow: truncated value",
    );
    assert_malformed_column(
        decode_user_with_optional(&binary, true),
        2,
        Oid::new(25),
        "DataRow: truncated value",
    );
    assert_malformed_column(
        decode_user(&text, false),
        2,
        Oid::new(23),
        "DataRow: truncated value",
    );
    assert_malformed_column(
        decode_user(&binary, true),
        2,
        Oid::new(23),
        "DataRow: truncated value",
    );
}

#[test]
fn derive_rejects_malformed_value_in_skipped_column() {
    let tail = text_tail();
    let cols = [
        FieldDescription {
            name: "unknown",
            tail: &tail,
        },
        FieldDescription {
            name: "name",
            tail: &tail,
        },
    ];
    let payload = [0, 2, 255, 255, 255, 254, 0, 0, 0, 1, b'a'];
    let context = ConnContext::default();
    assert_malformed_column(
        PartialUser::from_row_text(&cols, DataRow::parse(&payload).unwrap(), &context),
        0,
        Oid::new(25),
        "DataRow: invalid value length",
    );
    assert_malformed_column(
        PartialUser::from_row_binary(&cols, DataRow::parse(&payload).unwrap(), &context),
        0,
        Oid::new(25),
        "DataRow: invalid value length",
    );
}
