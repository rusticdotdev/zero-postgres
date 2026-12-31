#![cfg(feature = "sync")]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use zero_postgres::sync::Conn;
use zero_postgres::{Error, Opts};

fn test_opts() -> Result<Opts, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Opts::try_from(db_url.as_str())
}

fn get_conn() -> Result<Conn, Error> {
    Conn::new(test_opts()?)
}

fn connect_with_param(name: &str, value: &str) -> Result<Conn, Error> {
    let mut opts = test_opts()?;
    opts.server_params.push((name.to_owned(), value.to_owned()));
    Conn::new(opts)
}

fn assert_unsupported<T>(result: Result<T, Error>, expected: &str) {
    let err = result.err();
    assert!(
        matches!(&err, Some(Error::Unsupported(message)) if message == expected),
        "{expected}: {err:?}"
    );
}

fn assert_broken(conn: &mut Conn) {
    assert!(conn.is_broken());
    let next = conn.query_collect::<(i32,)>("SELECT 1");
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
    let next = conn.exec_drop("SELECT $1::int", (1_i32,));
    assert!(matches!(next, Err(Error::ConnectionBroken)), "{next:?}");
    assert!(conn.is_broken());
}

fn assert_usable(conn: &mut Conn) -> Result<(), Error> {
    assert!(!conn.is_broken());
    let rows: Vec<(i32,)> = conn.query_collect("SELECT 7919")?;
    assert_eq!(rows, [(7919,)]);
    let rows: Vec<(i32,)> = conn.exec_collect("SELECT $1::int", (7_i32,))?;
    assert_eq!(rows, [(7,)]);
    Ok(())
}

const UNSUPPORTED_SETS: [(&str, &str); 6] = [
    ("SET DateStyle = 'German, DMY'", "DateStyle German, DMY"),
    ("SET DateStyle = 'SQL, DMY'", "DateStyle SQL, DMY"),
    ("SET DateStyle = 'Postgres, MDY'", "DateStyle Postgres, MDY"),
    ("SET client_encoding = 'LATIN1'", "client_encoding LATIN1"),
    (
        "SET client_encoding = 'SQL_ASCII'",
        "client_encoding SQL_ASCII",
    ),
    ("SET client_encoding = 'EUC_KR'", "client_encoding EUC_KR"),
];

#[test]
fn unsupported_set_in_simple_query_breaks_connection() -> Result<(), Error> {
    for (sql, expected) in UNSUPPORTED_SETS {
        let mut conn = get_conn()?;
        assert_usable(&mut conn)?;
        assert_unsupported(conn.query_drop(sql), expected);
        assert_broken(&mut conn);
    }
    Ok(())
}

#[test]
fn unsupported_set_in_extended_query_breaks_connection() -> Result<(), Error> {
    for (sql, expected) in UNSUPPORTED_SETS {
        let mut conn = get_conn()?;
        assert_usable(&mut conn)?;
        assert_unsupported(conn.exec_drop(sql, ()), expected);
        assert_broken(&mut conn);
    }
    Ok(())
}

#[test]
fn style_only_unsupported_set_breaks_connection() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("SET DateStyle = 'ISO, YMD'")?;
    assert_unsupported(
        conn.query_drop("SET DateStyle = 'German'"),
        "DateStyle German, DMY",
    );
    assert_broken(&mut conn);

    let mut conn = get_conn()?;
    conn.exec_drop("SET DateStyle = 'ISO, YMD'", ())?;
    assert_unsupported(
        conn.exec_drop("SET DateStyle = 'German'", ()),
        "DateStyle German, DMY",
    );
    assert_broken(&mut conn);

    let mut conn = get_conn()?;
    conn.query_drop("SET DateStyle = 'ISO, YMD'")?;
    assert_unsupported(
        conn.query_drop("SET DateStyle = 'Postgres'"),
        "DateStyle Postgres, YMD",
    );
    assert_broken(&mut conn);

    let mut conn = get_conn()?;
    conn.exec_drop("SET DateStyle = 'ISO, DMY'", ())?;
    assert_unsupported(
        conn.exec_drop("SET DateStyle = 'SQL'", ()),
        "DateStyle SQL, DMY",
    );
    assert_broken(&mut conn);
    Ok(())
}

#[test]
fn unsupported_set_in_prepared_statement_breaks_connection() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let stmt = conn.prepare("SET DateStyle = 'German, DMY'")?;
    assert_usable(&mut conn)?;
    assert_unsupported(conn.exec_drop(&stmt, ()), "DateStyle German, DMY");
    assert_broken(&mut conn);
    Ok(())
}

#[test]
fn unsupported_set_config_in_select_breaks_connection() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let result = conn.exec_collect::<(String,), _, _>(
        "SELECT set_config($1, $2, false)",
        ("DateStyle", "SQL, DMY"),
    );
    assert_unsupported(result, "DateStyle SQL, DMY");
    assert_broken(&mut conn);

    let mut conn = get_conn()?;
    let result =
        conn.query_collect::<(String,)>("SELECT set_config('client_encoding', 'LATIN1', false)");
    assert_unsupported(result, "client_encoding LATIN1");
    assert_broken(&mut conn);
    Ok(())
}

#[test]
fn unsupported_set_in_transaction_breaks_connection() -> Result<(), Error> {
    let mut conn = get_conn()?;
    conn.query_drop("BEGIN")?;
    assert_unsupported(
        conn.query_drop("SET LOCAL DateStyle = 'German, DMY'"),
        "DateStyle German, DMY",
    );
    assert_broken(&mut conn);

    let mut conn = get_conn()?;
    let result = conn.transaction(|conn, _transaction| {
        conn.exec_drop("SET LOCAL client_encoding = 'LATIN1'", ())
    });
    assert_unsupported(result, "client_encoding LATIN1");
    assert_broken(&mut conn);
    Ok(())
}

#[test]
fn unsupported_set_in_pipeline_breaks_connection() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let result = conn.pipeline(|p| {
        p.exec("SET DateStyle = 'German, DMY'", ())?;
        p.exec("SELECT $1::int", (1_i32,))?;
        p.sync();
        p.read_drop()?;
        let rows: Vec<(i32,)> = p.read_collect()?;
        Ok::<_, Error>(rows)
    });
    assert_unsupported(result, "DateStyle German, DMY");
    assert_broken(&mut conn);
    Ok(())
}

#[test]
fn unsupported_set_reverted_in_same_simple_query_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let date_style = conn.server_params().date_style.clone();
    conn.query_drop("SET DateStyle = 'German, DMY'; RESET DateStyle")?;
    assert_usable(&mut conn)?;
    assert_eq!(conn.server_params().date_style, date_style);

    conn.query_drop("BEGIN; SET LOCAL client_encoding = 'LATIN1'; ROLLBACK")?;
    assert_usable(&mut conn)?;
    assert_eq!(
        conn.server_params().client_encoding.as_deref(),
        Some("UTF8")
    );
    Ok(())
}

#[test]
fn supported_set_keeps_connection_usable() -> Result<(), Error> {
    let mut conn = get_conn()?;
    let date_style = conn.server_params().date_style.clone();
    assert_eq!(
        conn.server_params().client_encoding.as_deref(),
        Some("UTF8")
    );
    assert!(
        conn.server_params()
            .date_style
            .as_deref()
            .is_some_and(|date_style| date_style.starts_with("ISO, ")),
        "{:?}",
        conn.server_params().date_style
    );

    conn.query_drop("SET DateStyle = 'ISO, DMY'")?;
    assert_eq!(conn.server_params().date_style.as_deref(), Some("ISO, DMY"));
    assert_usable(&mut conn)?;

    conn.exec_drop("SET DateStyle = 'ISO, YMD'", ())?;
    assert_eq!(conn.server_params().date_style.as_deref(), Some("ISO, YMD"));
    assert_usable(&mut conn)?;

    conn.query_drop("SET DateStyle = 'DMY'")?;
    assert_eq!(conn.server_params().date_style.as_deref(), Some("ISO, DMY"));
    assert_usable(&mut conn)?;

    conn.query_drop("SET client_encoding = 'UNICODE'")?;
    assert_eq!(
        conn.server_params().client_encoding.as_deref(),
        Some("UNICODE")
    );
    assert_usable(&mut conn)?;

    conn.exec_drop("SET client_encoding = 'utf-8'", ())?;
    assert_eq!(
        conn.server_params().client_encoding.as_deref(),
        Some("UTF8")
    );
    assert_usable(&mut conn)?;

    conn.query_drop("SET client_encoding = 'unicode'")?;
    assert_eq!(
        conn.server_params().client_encoding.as_deref(),
        Some("UTF8")
    );
    let rows: Vec<(String,)> = conn.query_collect("SELECT '\u{d55c}\u{ae00} \u{fc}n\u{ef}code'")?;
    assert_eq!(rows, [("\u{d55c}\u{ae00} \u{fc}n\u{ef}code".to_owned(),)]);

    conn.query_drop("RESET DateStyle")?;
    assert_eq!(conn.server_params().date_style, date_style);
    assert_usable(&mut conn)?;
    Ok(())
}

#[test]
fn unsupported_date_style_at_startup_fails_connect() {
    for (value, expected) in [
        ("German", "DateStyle German, DMY"),
        ("SQL, DMY", "DateStyle SQL, DMY"),
        ("Postgres, MDY", "DateStyle Postgres, MDY"),
    ] {
        assert_unsupported(connect_with_param("DateStyle", value), expected);
    }
}

#[test]
fn supported_date_style_at_startup_connects() -> Result<(), Error> {
    let mut conn = connect_with_param("DateStyle", "ISO, DMY")?;
    assert_eq!(conn.server_params().date_style.as_deref(), Some("ISO, DMY"));
    assert_usable(&mut conn)?;
    Ok(())
}

#[test]
fn unsupported_client_encoding_at_startup_fails_connect() {
    assert_unsupported(
        connect_with_param("client_encoding", "LATIN1"),
        "client_encoding LATIN1",
    );
    assert_unsupported(
        connect_with_param("client_encoding", "SQL_ASCII"),
        "client_encoding SQL_ASCII",
    );
}

#[test]
fn supported_client_encoding_at_startup_connects() -> Result<(), Error> {
    let mut conn = connect_with_param("client_encoding", "UNICODE")?;
    assert_eq!(
        conn.server_params().client_encoding.as_deref(),
        Some("UNICODE")
    );
    assert_usable(&mut conn)?;
    Ok(())
}

// ─── Server Parameters From URL ───────────────────────────────────────────────

fn connect_with_url_option(option: &str) -> Result<Conn, Error> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    let separator = if db_url.contains('?') { '&' } else { '?' };
    Conn::new(Opts::try_from(
        format!("{db_url}{separator}{option}").as_str(),
    )?)
}

#[test]
fn server_decides_whether_a_url_server_param_is_valid() -> Result<(), Error> {
    for (name, value) in [("statement_timeout", "7s"), ("myapp.tenant", "7")] {
        let mut conn = connect_with_url_option(&format!("server_params.{name}={value}"))?;
        let rows: Vec<(String,)> = conn.exec_collect("SELECT current_setting($1)", (name,))?;
        assert_eq!(rows, [(value.to_owned(),)]);
    }
    let unrecognized = connect_with_url_option("server_params.statement_timeoutx=7s").err();
    assert_eq!(
        unrecognized.as_ref().and_then(Error::sqlstate_code),
        Some("42704"),
        "{unrecognized:?}"
    );
    Ok(())
}
