#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;

use zero_postgres::Error;
use zero_postgres::protocol::types::oid;
use zero_postgres::sync::Conn;

fn get_conn() -> Result<Conn, Error> {
    let db_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
    Conn::new(db_url.as_str())
}

fn server_supports_xml(conn: &mut Conn) -> Result<bool, Error> {
    match conn.query_first::<(String,)>("SELECT '<a/>'::xml::text") {
        Ok(_) => Ok(true),
        Err(Error::Server(error)) if error.message().contains("unsupported XML feature") => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn server_xml_text(conn: &mut Conn, document: &str) -> Result<Result<String, String>, Error> {
    let sql = format!("SELECT '{}'::xml::text", document.replace('\'', "''"));
    match conn.query_first::<(String,)>(&sql) {
        Ok(row) => Ok(Ok(row.map(|(text,)| text).unwrap_or_default())),
        Err(Error::Server(error)) => Ok(Err(error.sqlstate_code().to_string())),
        Err(error) => Err(error),
    }
}

fn client_xml_text(
    conn: &mut Conn,
    stmt: &zero_postgres::PreparedStatement,
    document: &str,
) -> Result<Result<String, String>, Error> {
    match conn.exec_first::<(String,), _, _>(stmt, (document,)) {
        Ok(row) => Ok(Ok(row.map(|(text,)| text).unwrap_or_default())),
        Err(Error::Server(error)) => Ok(Err(error.sqlstate_code().to_string())),
        Err(error) => Err(error),
    }
}

#[test]
fn str_binds_to_xml_like_server_text_input() -> Result<(), Error> {
    let mut conn = get_conn()?;
    if !server_supports_xml(&mut conn)? {
        return Ok(());
    }
    let stmt = conn.prepare("SELECT $1::xml::text")?;
    assert_eq!(stmt.param_oids, vec![oid::XML]);

    let documents = [
        "<a/>",
        "<a>text</a>",
        "<a x=\"1\"><b>c</b><!-- note --></a>",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><a>b</a>",
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<a>b</a>",
        "<?xml version=\"1.0\"?><a>b</a>",
        "<?xml version=\"1.0\" standalone=\"yes\"?><a>b</a>",
        "<a>h\u{e9}llo \u{65e5}\u{672c} \u{1f600}</a>",
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><a>h\u{e9}llo \u{65e5}\u{672c}</a>",
        "<\u{e9}t\u{e9} attr=\"\u{e9}\"/>",
        "plain text content",
        "",
        "<a>&amp;&lt;&#233;</a>",
        "<a>",
        "<a></b>",
    ];
    let mut mismatches = Vec::new();
    for document in documents {
        let server = server_xml_text(&mut conn, document)?;
        let client = client_xml_text(&mut conn, &stmt, document)?;
        if server != client {
            mismatches.push(format!(
                "document {document:?}: server {server:?}, client {client:?}"
            ));
        }
        let row: Option<(String,)> = conn.exec_first(&stmt, ("<ok/>",))?;
        assert_eq!(row, Some(("<ok/>".to_string(),)));
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
    Ok(())
}

#[test]
fn str_binds_to_xml_with_latin1_declaration() -> Result<(), Error> {
    let mut conn = get_conn()?;
    if !server_supports_xml(&mut conn)? {
        return Ok(());
    }
    let stmt = conn.prepare_typed("SELECT $1::text", &[oid::XML])?;
    let document = "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\u{e9}</a>";

    let client = client_xml_text(&mut conn, &stmt, document)?;
    let server = server_xml_text(&mut conn, document)?;
    assert_eq!(server, Ok(document.to_string()));
    assert_eq!(
        client,
        Ok("<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\u{c3}\u{a9}</a>".to_string())
    );

    let bogus = "<?xml version=\"1.0\" encoding=\"bogus-encoding\"?><a/>";
    assert_eq!(server_xml_text(&mut conn, bogus)?, Ok(bogus.to_string()));
    assert_eq!(
        client_xml_text(&mut conn, &stmt, bogus)?,
        Err("22023".to_string())
    );

    let row: Option<(String,)> = conn.exec_first(&stmt, ("<b>\u{e9}</b>",))?;
    assert_eq!(row, Some(("<b>\u{e9}</b>".to_string(),)));
    Ok(())
}
