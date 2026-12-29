#![cfg(all(feature = "sync", feature = "tokio", feature = "compio"))]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use zero_postgres::{Error, Opts};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const UPPER_BOUND: Duration = Duration::from_secs(5);
const SSL_REQUEST_CODE: u32 = 80_877_103;

// ─── Fake Server ──────────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
enum Reply {
    Complete(&'static str),
    ErrorInTransaction(&'static str),
    ErrorEndingTransaction(&'static str),
    Fatal(&'static str),
}

struct FakeServer {
    port: u16,
    handle: JoinHandle<std::io::Result<()>>,
}

impl FakeServer {
    fn after_begin(exchanges: &'static [(&'static str, Reply)]) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(UPPER_BOUND))?;
            read_startup(&mut stream)?;
            write_message(&mut stream, b'R', &[0, 0, 0, 0])?;
            write_message(&mut stream, b'Z', b"I")?;
            expect_query(&mut stream, "BEGIN")?;
            write_message(&mut stream, b'C', b"BEGIN\0")?;
            write_message(&mut stream, b'Z', b"T")?;
            for (query, reply) in exchanges {
                expect_query(&mut stream, query)?;
                write_reply(&mut stream, *reply)?;
            }
            Ok(())
        });
        Ok(Self { port, handle })
    }

    fn opts(&self) -> Opts {
        Opts {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "u".into(),
            ..Opts::default()
        }
    }

    fn join(self) -> TestResult {
        self.handle
            .join()
            .map_err(|_panic| "fake server thread panicked")??;
        Ok(())
    }
}

fn read_untyped_packet(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut length = [0u8; 4];
    stream.read_exact(&mut length)?;
    let mut body = vec![0u8; (u32::from_be_bytes(length) as usize).saturating_sub(4)];
    stream.read_exact(&mut body)?;
    Ok(body)
}

fn read_startup(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let packet = read_untyped_packet(stream)?;
    if packet.as_slice() == SSL_REQUEST_CODE.to_be_bytes() {
        stream.write_all(b"N")?;
        return read_untyped_packet(stream);
    }
    Ok(packet)
}

fn expect_query(stream: &mut TcpStream, expected: &str) -> std::io::Result<()> {
    let mut type_byte = [0u8; 1];
    stream.read_exact(&mut type_byte)?;
    let body = read_untyped_packet(stream)?;
    match (
        type_byte,
        body.strip_suffix(b"\0") == Some(expected.as_bytes()),
    ) {
        ([b'Q'], true) => Ok(()),
        _ => Err(std::io::Error::other(format!(
            "expected Query {expected:?}, got {type_byte:?} {body:?}"
        ))),
    }
}

fn write_reply(stream: &mut TcpStream, reply: Reply) -> std::io::Result<()> {
    match reply {
        Reply::Complete(tag) => {
            write_message(stream, b'C', format!("{tag}\0").as_bytes())?;
            write_message(stream, b'Z', b"I")
        }
        Reply::ErrorInTransaction(sqlstate) => {
            write_error(stream, "ERROR", sqlstate)?;
            write_message(stream, b'Z', b"E")
        }
        Reply::ErrorEndingTransaction(sqlstate) => {
            write_error(stream, "ERROR", sqlstate)?;
            write_message(stream, b'Z', b"I")
        }
        Reply::Fatal(sqlstate) => write_error(stream, "FATAL", sqlstate),
    }
}

fn write_error(stream: &mut TcpStream, severity: &str, sqlstate: &str) -> std::io::Result<()> {
    let fields = format!("S{severity}\0V{severity}\0C{sqlstate}\0Mfailed\0\0");
    write_message(stream, b'E', fields.as_bytes())
}

fn write_message(stream: &mut TcpStream, type_byte: u8, body: &[u8]) -> std::io::Result<()> {
    let length = u32::try_from(body.len() + 4).map_err(std::io::Error::other)?;
    let mut message = vec![type_byte];
    message.extend_from_slice(&length.to_be_bytes());
    message.extend_from_slice(body);
    stream.write_all(&message)
}

// ─── Cases ────────────────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
enum UserError {
    #[error("stopped")]
    Stopped,
    #[error(transparent)]
    Library(#[from] Error),
}

#[derive(Clone, Copy)]
enum Closure {
    Succeeds,
    Stops,
    Queries,
    IgnoresQueryError,
}

#[derive(Debug, PartialEq)]
enum Returned {
    UserError,
    ServerError(String),
    ProtocolBug,
    InvalidUsage,
    Other(String),
}

struct Case {
    name: &'static str,
    closure: Closure,
    exchanges: &'static [(&'static str, Reply)],
    returned: Returned,
    is_broken: bool,
}

fn cases() -> [Case; 10] {
    let server_error = |sqlstate: &str| Returned::ServerError(sqlstate.into());
    [
        Case {
            name: "COMMIT error that ends the transaction",
            closure: Closure::Succeeds,
            exchanges: &[("COMMIT", Reply::ErrorEndingTransaction("40001"))],
            returned: server_error("40001"),
            is_broken: false,
        },
        Case {
            name: "canceled COMMIT",
            closure: Closure::Succeeds,
            exchanges: &[
                ("COMMIT", Reply::ErrorInTransaction("57014")),
                ("ROLLBACK", Reply::Complete("ROLLBACK")),
            ],
            returned: server_error("57014"),
            is_broken: false,
        },
        Case {
            name: "connection broken by COMMIT",
            closure: Closure::Succeeds,
            exchanges: &[("COMMIT", Reply::Fatal("57P01"))],
            returned: server_error("57P01"),
            is_broken: true,
        },
        Case {
            name: "canceled ROLLBACK",
            closure: Closure::Stops,
            exchanges: &[
                ("ROLLBACK", Reply::ErrorInTransaction("57014")),
                ("ROLLBACK", Reply::Complete("ROLLBACK")),
            ],
            returned: Returned::UserError,
            is_broken: false,
        },
        Case {
            name: "ROLLBACK canceled twice",
            closure: Closure::Stops,
            exchanges: &[
                ("ROLLBACK", Reply::ErrorInTransaction("57014")),
                ("ROLLBACK", Reply::ErrorInTransaction("57014")),
                ("ROLLBACK", Reply::Complete("ROLLBACK")),
            ],
            returned: Returned::UserError,
            is_broken: false,
        },
        Case {
            name: "ROLLBACK error other than cancellation",
            closure: Closure::Stops,
            exchanges: &[("ROLLBACK", Reply::ErrorInTransaction("XX000"))],
            returned: Returned::ProtocolBug,
            is_broken: true,
        },
        Case {
            name: "connection broken by ROLLBACK",
            closure: Closure::Stops,
            exchanges: &[("ROLLBACK", Reply::Fatal("57P01"))],
            returned: server_error("57P01"),
            is_broken: true,
        },
        Case {
            name: "Ok after a failed query",
            closure: Closure::IgnoresQueryError,
            exchanges: &[
                ("SELECT 1", Reply::ErrorInTransaction("22012")),
                ("ROLLBACK", Reply::Complete("ROLLBACK")),
            ],
            returned: Returned::InvalidUsage,
            is_broken: false,
        },
        Case {
            name: "Ok after a failed query and connection broken by ROLLBACK",
            closure: Closure::IgnoresQueryError,
            exchanges: &[
                ("SELECT 1", Reply::ErrorInTransaction("22012")),
                ("ROLLBACK", Reply::Fatal("57P01")),
            ],
            returned: server_error("57P01"),
            is_broken: true,
        },
        Case {
            name: "connection broken in the closure",
            closure: Closure::Queries,
            exchanges: &[("SELECT 1", Reply::Fatal("57P01"))],
            returned: server_error("57P01"),
            is_broken: true,
        },
    ]
}

impl Case {
    fn check(&self, result: Result<(), UserError>, is_broken: bool, in_transaction: bool) {
        let returned = match result {
            Err(UserError::Stopped) => Returned::UserError,
            Err(UserError::Library(Error::Server(server))) => {
                Returned::ServerError(server.sqlstate_code().into())
            }
            Err(UserError::Library(Error::InvalidUsage(_))) => Returned::InvalidUsage,
            Err(UserError::Library(Error::ProtocolBug(message))) if message.contains("XX000") => {
                Returned::ProtocolBug
            }
            other => Returned::Other(format!("{other:?}")),
        };
        assert_eq!(returned, self.returned, "{}", self.name);
        assert_eq!(is_broken, self.is_broken, "{}", self.name);
        assert!(is_broken || !in_transaction, "{}", self.name);
    }
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[test]
fn sync_transaction_end_errors() -> TestResult {
    for case in cases() {
        let server = FakeServer::after_begin(case.exchanges)?;
        let mut conn = zero_postgres::sync::Conn::new(server.opts())?;
        let result = conn.transaction(|conn, _tx| match case.closure {
            Closure::Succeeds => Ok(()),
            Closure::Stops => Err(UserError::Stopped),
            Closure::Queries => Ok(conn.query_drop("SELECT 1").map(|_| ())?),
            Closure::IgnoresQueryError => {
                conn.query_drop("SELECT 1").unwrap_err();
                Ok(())
            }
        });
        case.check(result, conn.is_broken(), conn.in_transaction());
        server.join()?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_transaction_end_errors() -> TestResult {
    for case in cases() {
        let server = FakeServer::after_begin(case.exchanges)?;
        let mut conn = zero_postgres::tokio::Conn::new(server.opts()).await?;
        let result = conn
            .transaction(async |conn, _tx| match case.closure {
                Closure::Succeeds => Ok(()),
                Closure::Stops => Err(UserError::Stopped),
                Closure::Queries => Ok(conn.query_drop("SELECT 1").await.map(|_| ())?),
                Closure::IgnoresQueryError => {
                    conn.query_drop("SELECT 1").await.unwrap_err();
                    Ok(())
                }
            })
            .await;
        case.check(result, conn.is_broken(), conn.in_transaction());
        server.join()?;
    }
    Ok(())
}

#[compio::test]
async fn compio_transaction_end_errors() -> TestResult {
    for case in cases() {
        let server = FakeServer::after_begin(case.exchanges)?;
        let mut conn = zero_postgres::compio::Conn::new(server.opts()).await?;
        let result = conn
            .transaction(async |conn, _tx| match case.closure {
                Closure::Succeeds => Ok(()),
                Closure::Stops => Err(UserError::Stopped),
                Closure::Queries => Ok(conn.query_drop("SELECT 1").await.map(|_| ())?),
                Closure::IgnoresQueryError => {
                    conn.query_drop("SELECT 1").await.unwrap_err();
                    Ok(())
                }
            })
            .await;
        case.check(result, conn.is_broken(), conn.in_transaction());
        server.join()?;
    }
    Ok(())
}
