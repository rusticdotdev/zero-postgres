#![cfg(feature = "compio")]
#![allow(clippy::panic_in_result_fn)]

use std::env;
use std::sync::Arc;

use zero_postgres::compio::Conn;
use zero_postgres::r#macro::PgEnum;
use zero_postgres::protocol::types::Oid;
use zero_postgres::{Error, PgTypeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "compio_mood", case = "lowercase")]
enum Mood {
    Sad,
    Ok,
    Happy,
}

async fn conn_in_new_schema(schema: &str) -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    let mut conn = Conn::new(db_url.as_str()).await?;
    conn.query_drop(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
        .await?;
    conn.query_drop(&format!("CREATE SCHEMA {schema}")).await?;
    conn.query_drop(&format!("SET search_path = {schema}, public"))
        .await?;
    Ok(conn)
}

async fn oid_of(conn: &mut Conn, type_name: &str) -> Result<Oid, Error> {
    let row: Option<(Oid,)> = conn
        .exec_first("SELECT $1::text::regtype::oid", (type_name,))
        .await?;
    Ok(row.map_or(Oid::new(0), |(oid,)| oid))
}

#[compio::test]
async fn load_all_types_and_load_types() -> Result<(), Error> {
    let mut conn = conn_in_new_schema("zero_postgres_compio_registry").await?;
    conn.query_drop("CREATE TYPE compio_mood AS ENUM ('sad', 'ok', 'happy')")
        .await?;
    conn.query_drop("CREATE DOMAIN compio_best_mood AS compio_mood")
        .await?;
    conn.query_drop("CREATE TYPE compio_unrelated AS ENUM ('a', 'b')")
        .await?;
    let mood_oid = oid_of(&mut conn, "compio_mood").await?;
    let mood_array_oid = oid_of(&mut conn, "compio_mood[]").await?;
    let best_mood_oid = oid_of(&mut conn, "compio_best_mood").await?;
    let unrelated_oid = oid_of(&mut conn, "compio_unrelated").await?;

    let all = conn.load_all_types().await?;
    assert_eq!(all.get(mood_oid).map(|t| &t.kind), Some(&PgTypeKind::Enum));
    assert_eq!(
        all.get(mood_array_oid).map(|t| &t.kind),
        Some(&PgTypeKind::Array {
            element: mood_oid,
            delimiter: b','
        })
    );
    assert_eq!(
        all.get(best_mood_oid).map(|t| &t.kind),
        Some(&PgTypeKind::Domain { base: mood_oid })
    );
    assert_eq!(all.root_oid(best_mood_oid), mood_oid);
    assert!(all.get(unrelated_oid).is_some());

    let named = conn.load_types(&["compio_best_mood"]).await?;
    for loaded in [mood_oid, mood_array_oid, best_mood_oid] {
        assert_eq!(named.get(loaded), all.get(loaded), "oid {loaded}");
    }
    assert!(named.get(unrelated_oid).is_none());

    conn.set_type_registry(Arc::new(named));
    let row: Option<(Mood, String)> = conn
        .exec_first("SELECT $1, $1::text", (Mood::Happy,))
        .await?;
    assert_eq!(row, Some((Mood::Happy, "happy".to_owned())));
    Ok(())
}
