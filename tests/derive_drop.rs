#![allow(dead_code, clippy::panic_in_result_fn)]

use std::env;
use std::sync::atomic::{AtomicUsize, Ordering};

use zero_postgres::conversion::{ConnContext, FromRow, FromWireValue};
use zero_postgres::r#macro::FromRow;
use zero_postgres::protocol::types::Oid;
use zero_postgres::{Error, RowDecodeError, ValueDecodeError};

// ─── Drop Tracking ──────────────────────────────────────────────────────────

struct Counter {
    constructed: AtomicUsize,
    dropped: AtomicUsize,
}

static COUNTERS: [Counter; 32] = [const {
    Counter {
        constructed: AtomicUsize::new(0),
        dropped: AtomicUsize::new(0),
    }
}; 32];

fn counts(id: usize) -> (usize, usize) {
    (
        COUNTERS[id].constructed.load(Ordering::SeqCst),
        COUNTERS[id].dropped.load(Ordering::SeqCst),
    )
}

#[derive(Debug)]
struct Tracked<const ID: usize>(String);

impl<const ID: usize> Tracked<ID> {
    fn new(value: String) -> Self {
        COUNTERS[ID].constructed.fetch_add(1, Ordering::SeqCst);
        Self(value)
    }
}

impl<const ID: usize> Drop for Tracked<ID> {
    fn drop(&mut self) {
        COUNTERS[ID].dropped.fetch_add(1, Ordering::SeqCst);
    }
}

impl<'a, const ID: usize> FromWireValue<'a> for Tracked<ID> {
    fn from_text(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        String::from_text(oid, bytes, context).map(Self::new)
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        String::from_binary(oid, bytes, context).map(Self::new)
    }
}

#[derive(Debug, FromRow)]
struct Pair<const ID: usize> {
    a: Tracked<ID>,
    b: Tracked<ID>,
}

#[derive(Debug, FromRow)]
struct PairThenInt<const ID: usize> {
    a: Tracked<ID>,
    b: Tracked<ID>,
    n: i32,
}

#[derive(Debug, FromRow)]
#[from_row(strict)]
struct StrictPair<const ID: usize> {
    a: Tracked<ID>,
    b: Tracked<ID>,
}

#[derive(Debug, FromRow)]
struct OptionalPair<const ID: usize> {
    a: Option<Tracked<ID>>,
    b: Tracked<ID>,
}

// ─── Scenarios ──────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
enum Mode {
    QueryCollect,
    QueryFirst,
    QueryForeach,
    ExecCollect,
    ExecFirst,
    ExecForeach,
}

const MODES: [Mode; 6] = [
    Mode::QueryCollect,
    Mode::ExecCollect,
    Mode::QueryFirst,
    Mode::ExecFirst,
    Mode::QueryForeach,
    Mode::ExecForeach,
];

enum Expected {
    Column(usize),
    Shape(&'static str),
}

fn assert_error(err: &Error, expected: &Expected, context: &str) {
    let matched = match (err, expected) {
        (Error::Decode(RowDecodeError::Column { index, .. }), Expected::Column(want)) => {
            index == want
        }
        (Error::Decode(RowDecodeError::Shape { reason, .. }), Expected::Shape(want)) => {
            reason == want
        }
        _ => false,
    };
    assert!(matched, "{context}: unexpected error {err:?}");
}

fn get_url() -> String {
    env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string())
}

fn assert_balanced(id: usize, before: (usize, usize), decoded: usize, context: &str) {
    let (constructed, dropped) = counts(id);
    assert_eq!(constructed - before.0, decoded, "{context}: constructed");
    assert_eq!(dropped - before.1, decoded, "{context}: dropped");
    assert!(decoded > 0, "{context}: scenario decodes nothing");
}

// ─── Sync ───────────────────────────────────────────────────────────────────

mod sync_api {
    use super::*;
    use zero_postgres::sync::Conn;

    fn get_conn() -> Result<Conn, Error> {
        Conn::new(get_url().as_str())
    }

    fn fetch<T: for<'a> FromRow<'a>>(
        conn: &mut Conn,
        sql: &str,
        mode: Mode,
    ) -> Result<Vec<T>, Error> {
        match mode {
            Mode::QueryCollect => conn.query_collect(sql),
            Mode::QueryFirst => conn.query_first(sql).map(|row| row.into_iter().collect()),
            Mode::QueryForeach => {
                let mut rows = Vec::new();
                conn.query_foreach(sql, |row: T| {
                    rows.push(row);
                    Ok::<_, Error>(())
                })?;
                Ok(rows)
            }
            Mode::ExecCollect => conn.exec_collect(sql, ()),
            Mode::ExecFirst => conn
                .exec_first(sql, ())
                .map(|row| row.into_iter().collect()),
            Mode::ExecForeach => {
                let mut rows = Vec::new();
                conn.exec_foreach(sql, (), |row: T| {
                    rows.push(row);
                    Ok::<_, Error>(())
                })?;
                Ok(rows)
            }
        }
    }

    fn check_ok_after<const ID: usize>(conn: &mut Conn, mode: Mode) -> Result<(), Error> {
        let before = counts(ID);
        let rows: Vec<Pair<ID>> = fetch(conn, "SELECT 'x'::text AS a, 'y'::text AS b", mode)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].a.0, "x");
        assert_eq!(rows[0].b.0, "y");
        assert_eq!(
            counts(ID),
            (before.0 + 2, before.1),
            "{mode:?}: ok rows alive"
        );
        drop(rows);
        assert_eq!(
            counts(ID),
            (before.0 + 2, before.1 + 2),
            "{mode:?}: ok rows dropped"
        );
        Ok(())
    }

    fn check_err<const ID: usize, T: for<'a> FromRow<'a> + std::fmt::Debug>(
        sql: &str,
        expected: &Expected,
        decoded: usize,
    ) -> Result<(), Error> {
        let mut conn = get_conn()?;
        for mode in MODES {
            let context = format!("{mode:?} {sql}");
            let before = counts(ID);
            let err = fetch::<T>(&mut conn, sql, mode).unwrap_err();
            assert_error(&err, expected, &context);
            assert_balanced(ID, before, decoded, &context);
            check_ok_after::<ID>(&mut conn, mode)?;
        }
        Ok(())
    }

    #[test]
    fn ok_path_drops_each_field_once() -> Result<(), Error> {
        const ID: usize = 0;
        let mut conn = get_conn()?;
        for mode in MODES {
            check_ok_after::<ID>(&mut conn, mode)?;
        }
        for mode in [
            Mode::QueryCollect,
            Mode::ExecCollect,
            Mode::QueryForeach,
            Mode::ExecForeach,
        ] {
            let before = counts(ID);
            let rows: Vec<Pair<ID>> = fetch(
                &mut conn,
                "SELECT 'r' || g AS a, '' AS b FROM generate_series(1, 5) AS g",
                mode,
            )?;
            assert_eq!(rows.len(), 5);
            assert_eq!(rows[4].a.0, "r5");
            assert_eq!(rows[4].b.0, "");
            assert_eq!(counts(ID), (before.0 + 10, before.1), "{mode:?}");
            drop(rows);
            assert_eq!(counts(ID), (before.0 + 10, before.1 + 10), "{mode:?}");
        }
        for mode in MODES {
            let before = counts(ID);
            let rows: Vec<OptionalPair<ID>> =
                fetch(&mut conn, "SELECT NULL::text AS a, 'y'::text AS b", mode)?;
            assert!(rows[0].a.is_none());
            assert_eq!(counts(ID), (before.0 + 1, before.1), "{mode:?}");
            drop(rows);
            assert_eq!(counts(ID), (before.0 + 1, before.1 + 1), "{mode:?}");
        }
        Ok(())
    }

    #[test]
    fn later_column_null() -> Result<(), Error> {
        check_err::<1, Pair<1>>(
            "SELECT 'x'::text AS a, NULL::text AS b",
            &Expected::Column(1),
            1,
        )?;
        check_err::<1, PairThenInt<1>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, NULL::int4 AS n",
            &Expected::Column(2),
            2,
        )?;
        check_err::<1, OptionalPair<1>>(
            "SELECT 'x'::text AS a, NULL::text AS b",
            &Expected::Column(1),
            1,
        )
    }

    #[test]
    fn later_column_type_mismatch() -> Result<(), Error> {
        check_err::<2, PairThenInt<2>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 'abc'::text AS n",
            &Expected::Column(2),
            2,
        )?;
        check_err::<2, PairThenInt<2>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 1::int8 << 40 AS n",
            &Expected::Column(2),
            2,
        )
    }

    #[test]
    fn missing_column() -> Result<(), Error> {
        check_err::<3, Pair<3>>(
            "SELECT 'x'::text AS a",
            &Expected::Shape("missing column: b"),
            1,
        )?;
        check_err::<3, Pair<3>>(
            "SELECT 'y'::text AS b",
            &Expected::Shape("missing column: a"),
            1,
        )?;
        check_err::<3, PairThenInt<3>>(
            "SELECT 'y'::text AS b, 'x'::text AS a",
            &Expected::Shape("missing column: n"),
            2,
        )
    }

    #[test]
    fn strict_unknown_column() -> Result<(), Error> {
        check_err::<4, StrictPair<4>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 1 AS extra",
            &Expected::Shape("unknown column: extra"),
            2,
        )?;
        check_err::<4, StrictPair<4>>(
            "SELECT 'x'::text AS a, 1 AS extra, 'y'::text AS b",
            &Expected::Shape("unknown column: extra"),
            1,
        )
    }

    #[test]
    fn duplicate_column() -> Result<(), Error> {
        check_err::<5, Pair<5>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 'z'::text AS a",
            &Expected::Shape("duplicate column: a"),
            2,
        )?;
        check_err::<5, Pair<5>>(
            "SELECT 'x'::text AS a, 'z'::text AS a, 'y'::text AS b",
            &Expected::Shape("duplicate column: a"),
            1,
        )?;
        check_err::<5, StrictPair<5>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 'z'::text AS b",
            &Expected::Shape("duplicate column: b"),
            2,
        )
    }

    #[test]
    fn later_row_fails_after_earlier_rows() -> Result<(), Error> {
        const ID: usize = 6;
        let mut conn = get_conn()?;
        let sql = "SELECT a, b FROM (VALUES ('x', 'y'), ('p', 'q'), ('r', NULL)) AS v(a, b)";
        for mode in [
            Mode::QueryCollect,
            Mode::ExecCollect,
            Mode::QueryForeach,
            Mode::ExecForeach,
        ] {
            let context = format!("{mode:?}");
            let before = counts(ID);
            let err = fetch::<Pair<ID>>(&mut conn, sql, mode).unwrap_err();
            assert_error(&err, &Expected::Column(1), &context);
            assert_balanced(ID, before, 5, &context);
            check_ok_after::<ID>(&mut conn, mode)?;
        }
        for mode in [Mode::QueryFirst, Mode::ExecFirst] {
            let before = counts(ID);
            let rows: Vec<Pair<ID>> = fetch(&mut conn, sql, mode)?;
            assert_eq!(rows.len(), 1);
            drop(rows);
            assert_balanced(ID, before, 2, &format!("{mode:?}"));
            check_ok_after::<ID>(&mut conn, mode)?;
        }
        Ok(())
    }
}

// ─── Tokio ──────────────────────────────────────────────────────────────────

mod tokio_api {
    use super::*;
    use zero_postgres::tokio::Conn;

    async fn get_conn() -> Result<Conn, Error> {
        Conn::new(get_url().as_str()).await
    }

    async fn fetch<T: for<'a> FromRow<'a>>(
        conn: &mut Conn,
        sql: &str,
        mode: Mode,
    ) -> Result<Vec<T>, Error> {
        match mode {
            Mode::QueryCollect => conn.query_collect(sql).await,
            Mode::QueryFirst => conn
                .query_first(sql)
                .await
                .map(|row| row.into_iter().collect()),
            Mode::QueryForeach => {
                let mut rows = Vec::new();
                conn.query_foreach(sql, |row: T| {
                    rows.push(row);
                    Ok::<_, Error>(())
                })
                .await?;
                Ok(rows)
            }
            Mode::ExecCollect => conn.exec_collect(sql, ()).await,
            Mode::ExecFirst => conn
                .exec_first(sql, ())
                .await
                .map(|row| row.into_iter().collect()),
            Mode::ExecForeach => {
                let mut rows = Vec::new();
                conn.exec_foreach(sql, (), |row: T| {
                    rows.push(row);
                    Ok::<_, Error>(())
                })
                .await?;
                Ok(rows)
            }
        }
    }

    async fn check_ok_after<const ID: usize>(conn: &mut Conn, mode: Mode) -> Result<(), Error> {
        let before = counts(ID);
        let rows: Vec<Pair<ID>> =
            fetch(conn, "SELECT 'x'::text AS a, 'y'::text AS b", mode).await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].a.0, "x");
        assert_eq!(rows[0].b.0, "y");
        assert_eq!(
            counts(ID),
            (before.0 + 2, before.1),
            "{mode:?}: ok rows alive"
        );
        drop(rows);
        assert_eq!(
            counts(ID),
            (before.0 + 2, before.1 + 2),
            "{mode:?}: ok rows dropped"
        );
        Ok(())
    }

    async fn check_err<const ID: usize, T: for<'a> FromRow<'a> + std::fmt::Debug>(
        sql: &str,
        expected: &Expected,
        decoded: usize,
    ) -> Result<(), Error> {
        let mut conn = get_conn().await?;
        for mode in MODES {
            let context = format!("{mode:?} {sql}");
            let before = counts(ID);
            let err = fetch::<T>(&mut conn, sql, mode).await.unwrap_err();
            assert_error(&err, expected, &context);
            assert_balanced(ID, before, decoded, &context);
            check_ok_after::<ID>(&mut conn, mode).await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn ok_path_drops_each_field_once() -> Result<(), Error> {
        const ID: usize = 16;
        let mut conn = get_conn().await?;
        for mode in MODES {
            check_ok_after::<ID>(&mut conn, mode).await?;
        }
        for mode in [
            Mode::QueryCollect,
            Mode::ExecCollect,
            Mode::QueryForeach,
            Mode::ExecForeach,
        ] {
            let before = counts(ID);
            let rows: Vec<Pair<ID>> = fetch(
                &mut conn,
                "SELECT 'r' || g AS a, '' AS b FROM generate_series(1, 5) AS g",
                mode,
            )
            .await?;
            assert_eq!(rows.len(), 5);
            assert_eq!(rows[4].a.0, "r5");
            assert_eq!(rows[4].b.0, "");
            assert_eq!(counts(ID), (before.0 + 10, before.1), "{mode:?}");
            drop(rows);
            assert_eq!(counts(ID), (before.0 + 10, before.1 + 10), "{mode:?}");
        }
        for mode in MODES {
            let before = counts(ID);
            let rows: Vec<OptionalPair<ID>> =
                fetch(&mut conn, "SELECT NULL::text AS a, 'y'::text AS b", mode).await?;
            assert!(rows[0].a.is_none());
            assert_eq!(counts(ID), (before.0 + 1, before.1), "{mode:?}");
            drop(rows);
            assert_eq!(counts(ID), (before.0 + 1, before.1 + 1), "{mode:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn later_column_null() -> Result<(), Error> {
        check_err::<17, Pair<17>>(
            "SELECT 'x'::text AS a, NULL::text AS b",
            &Expected::Column(1),
            1,
        )
        .await?;
        check_err::<17, PairThenInt<17>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, NULL::int4 AS n",
            &Expected::Column(2),
            2,
        )
        .await?;
        check_err::<17, OptionalPair<17>>(
            "SELECT 'x'::text AS a, NULL::text AS b",
            &Expected::Column(1),
            1,
        )
        .await
    }

    #[tokio::test]
    async fn later_column_type_mismatch() -> Result<(), Error> {
        check_err::<18, PairThenInt<18>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 'abc'::text AS n",
            &Expected::Column(2),
            2,
        )
        .await?;
        check_err::<18, PairThenInt<18>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 1::int8 << 40 AS n",
            &Expected::Column(2),
            2,
        )
        .await
    }

    #[tokio::test]
    async fn missing_column() -> Result<(), Error> {
        check_err::<19, Pair<19>>(
            "SELECT 'x'::text AS a",
            &Expected::Shape("missing column: b"),
            1,
        )
        .await?;
        check_err::<19, Pair<19>>(
            "SELECT 'y'::text AS b",
            &Expected::Shape("missing column: a"),
            1,
        )
        .await?;
        check_err::<19, PairThenInt<19>>(
            "SELECT 'y'::text AS b, 'x'::text AS a",
            &Expected::Shape("missing column: n"),
            2,
        )
        .await
    }

    #[tokio::test]
    async fn strict_unknown_column() -> Result<(), Error> {
        check_err::<20, StrictPair<20>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 1 AS extra",
            &Expected::Shape("unknown column: extra"),
            2,
        )
        .await?;
        check_err::<20, StrictPair<20>>(
            "SELECT 'x'::text AS a, 1 AS extra, 'y'::text AS b",
            &Expected::Shape("unknown column: extra"),
            1,
        )
        .await
    }

    #[tokio::test]
    async fn duplicate_column() -> Result<(), Error> {
        check_err::<21, Pair<21>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 'z'::text AS a",
            &Expected::Shape("duplicate column: a"),
            2,
        )
        .await?;
        check_err::<21, Pair<21>>(
            "SELECT 'x'::text AS a, 'z'::text AS a, 'y'::text AS b",
            &Expected::Shape("duplicate column: a"),
            1,
        )
        .await?;
        check_err::<21, StrictPair<21>>(
            "SELECT 'x'::text AS a, 'y'::text AS b, 'z'::text AS b",
            &Expected::Shape("duplicate column: b"),
            2,
        )
        .await
    }

    #[tokio::test]
    async fn later_row_fails_after_earlier_rows() -> Result<(), Error> {
        const ID: usize = 22;
        let mut conn = get_conn().await?;
        let sql = "SELECT a, b FROM (VALUES ('x', 'y'), ('p', 'q'), ('r', NULL)) AS v(a, b)";
        for mode in [
            Mode::QueryCollect,
            Mode::ExecCollect,
            Mode::QueryForeach,
            Mode::ExecForeach,
        ] {
            let context = format!("{mode:?}");
            let before = counts(ID);
            let err = fetch::<Pair<ID>>(&mut conn, sql, mode).await.unwrap_err();
            assert_error(&err, &Expected::Column(1), &context);
            assert_balanced(ID, before, 5, &context);
            check_ok_after::<ID>(&mut conn, mode).await?;
        }
        for mode in [Mode::QueryFirst, Mode::ExecFirst] {
            let before = counts(ID);
            let rows: Vec<Pair<ID>> = fetch(&mut conn, sql, mode).await?;
            assert_eq!(rows.len(), 1);
            drop(rows);
            assert_balanced(ID, before, 2, &format!("{mode:?}"));
            check_ok_after::<ID>(&mut conn, mode).await?;
        }
        Ok(())
    }
}
