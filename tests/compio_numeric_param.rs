#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;

use zero_postgres::compio::Conn;
use zero_postgres::conversion::PgArray;
use zero_postgres::protocol::types::oid;
use zero_postgres::{ConversionReason, Error, ParamsEncodeError};

async fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str()).await
}

#[compio::test]
async fn str_and_float_bind_to_numeric() -> Result<(), Error> {
    let mut conn = get_conn().await?;
    let stmt = conn.prepare("SELECT $1::numeric::text").await?;
    assert_eq!(stmt.param_oids, vec![oid::NUMERIC]);

    for (input, expected) in [
        ("1_000.50", "1000.50"),
        (" -0x1F ", "-31"),
        ("1.5e-3", "0.0015"),
        ("-inf", "-Infinity"),
    ] {
        let row: Option<(String,)> = conn.exec_first(&stmt, (input,)).await?;
        assert_eq!(row, Some((expected.to_string(),)), "input {input:?}");
    }
    let row: Option<(String,)> = conn.exec_first(&stmt, (0.1_f64,)).await?;
    assert_eq!(row, Some(("0.1".to_string(),)));

    let err = conn
        .exec_first::<(String,), _, _>(&stmt, ("1__0",))
        .await
        .err();
    assert!(
        matches!(
            &err,
            Some(Error::Encode(ParamsEncodeError::Parameter { source, .. }))
                if matches!(source.reason, ConversionReason::Malformed(_))
        ),
        "{err:?}"
    );
    let err = conn
        .exec_first::<(String,), _, _>(&stmt, ("1e131072",))
        .await
        .err();
    assert!(
        matches!(
            &err,
            Some(Error::Encode(ParamsEncodeError::Parameter { source, .. }))
                if matches!(source.reason, ConversionReason::OutOfRange(_))
        ),
        "{err:?}"
    );

    let row: Option<(String,)> = conn.exec_first(&stmt, ("2.50",)).await?;
    assert_eq!(row, Some(("2.50".to_string(),)));
    let array = PgArray::new(&[3], &[1], vec!["1.5", "NaN", "0x10"])?;
    let array_stmt = conn.prepare("SELECT $1::numeric[]::text").await?;
    assert_eq!(array_stmt.param_oids, vec![oid::NUMERIC_ARRAY]);
    let row: Option<(String,)> = conn.exec_first(&array_stmt, (array,)).await?;
    assert_eq!(row, Some(("{1.5,NaN,16}".to_string(),)));
    let row: Option<(i32, String, bool)> = conn
        .exec_first("SELECT $1 + 1, $2 || 'x', NOT $3", (1_i32, "a", false))
        .await?;
    assert_eq!(row, Some((2, "ax".to_string(), true)));
    let row: Option<(i32,)> = conn.exec_first("SELECT 7", ()).await?;
    assert_eq!(row, Some((7,)));
    Ok(())
}
