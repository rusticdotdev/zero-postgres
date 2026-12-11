#![cfg(all(feature = "sync", feature = "tokio", feature = "compio"))]
#![allow(clippy::panic_in_result_fn)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use zero_postgres::consts::LARGE_MESSAGE_LIMIT_FROM_SERVER;
use zero_postgres::{Error, Opts};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const UPPER_BOUND: Duration = Duration::from_secs(5);
const SSL_REQUEST_CODE: u32 = 80_877_103;
const AUTHENTICATION_OK: [u8; 9] = [b'R', 0, 0, 0, 8, 0, 0, 0, 0];
const READY_FOR_QUERY_IDLE: [u8; 6] = [b'Z', 0, 0, 0, 5, b'I'];

// ─── Fake Server ──────────────────────────────────────────────────────────────

struct FakeServer {
    port: u16,
    handle: JoinHandle<std::io::Result<()>>,
}

impl FakeServer {
    fn header_after_query(type_byte: u8, length: u32) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept()?;
            read_startup(&mut stream)?;
            stream.write_all(&AUTHENTICATION_OK)?;
            stream.write_all(&READY_FOR_QUERY_IDLE)?;
            match read_typed_packet(&mut stream)? {
                (b'Q', _) => {}
                (other, _) => {
                    return Err(std::io::Error::other(format!(
                        "expected a Query message, got '{}'",
                        other as char
                    )));
                }
            }
            let [first, second, third, fourth] = length.to_be_bytes();
            stream.write_all(&[type_byte, first, second, third, fourth])?;
            stream.shutdown(Shutdown::Write)?;
            stream.set_read_timeout(Some(UPPER_BOUND))?;
            std::io::copy(&mut stream, &mut std::io::sink())?;
            Ok(())
        });
        Ok(Self { port, handle })
    }

    fn opts(&self) -> Opts {
        Opts {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "u".into(),
            upgrade_to_unix_socket: false,
            ..Opts::default()
        }
    }

    async fn join_on_compio(self) -> TestResult {
        let started = Instant::now();
        while !self.handle.is_finished() {
            if started.elapsed() >= UPPER_BOUND {
                return Err("fake server did not see the client disconnect".into());
            }
            compio::time::sleep(Duration::from_millis(10)).await;
        }
        self.join()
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

fn read_typed_packet(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut type_byte = [0u8; 1];
    stream.read_exact(&mut type_byte)?;
    let body = read_untyped_packet(stream)?;
    Ok((type_byte[0], body))
}

fn read_startup(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let packet = read_untyped_packet(stream)?;
    if packet.as_slice() == SSL_REQUEST_CODE.to_be_bytes() {
        stream.write_all(b"N")?;
        return read_untyped_packet(stream);
    }
    Ok(packet)
}

enum Expected {
    ProtocolBug(String),
    WithinLimit,
}

fn header_cases() -> [(u8, u32, Expected); 27] {
    let exceeds = |length: u32, limit: u32| {
        Expected::ProtocolBug(format!(
            "message length {length} exceeds the limit of {limit}"
        ))
    };
    let shorter = |length: u32| {
        Expected::ProtocolBug(format!(
            "message length {length} is shorter than its own 4-byte length field"
        ))
    };
    let large = LARGE_MESSAGE_LIMIT_FROM_SERVER;
    let parameter_description = 4 + 2 + 4 * u32::from(u16::MAX);
    [
        (b'S', large + 1, exceeds(large + 1, large)),
        (b'S', u32::MAX, exceeds(u32::MAX, large)),
        (b'S', 5, Expected::WithinLimit),
        (b'K', 265, exceeds(265, 264)),
        (b'K', 264, Expected::WithinLimit),
        (b'C', 69, exceeds(69, 68)),
        (b'C', 68, Expected::WithinLimit),
        (b'c', 5, exceeds(5, 4)),
        (b'v', 10_013, exceeds(10_013, 10_012)),
        (b'v', 10_012, Expected::WithinLimit),
        (b'R', 2_001, exceeds(2_001, 2_000)),
        (b'R', 2_000, Expected::WithinLimit),
        (
            b't',
            parameter_description + 1,
            exceeds(parameter_description + 1, parameter_description),
        ),
        (b't', parameter_description, Expected::WithinLimit),
        (b'G', 3_336, exceeds(3_336, 3_335)),
        (b'H', 3_336, exceeds(3_336, 3_335)),
        (b'W', 3_336, exceeds(3_336, 3_335)),
        (b'Z', 6, exceeds(6, 5)),
        (b'Z', large, exceeds(large, 5)),
        (b'Z', 5, Expected::WithinLimit),
        (b'1', 5, exceeds(5, 4)),
        (b'I', u32::MAX, exceeds(u32::MAX, 4)),
        (b'D', 5, Expected::WithinLimit),
        (b'D', large + 1, exceeds(large + 1, large)),
        (b'E', u32::MAX, exceeds(u32::MAX, large)),
        (b'Z', 3, shorter(3)),
        (
            b'?',
            5,
            Expected::ProtocolBug("unknown backend message type".into()),
        ),
    ]
}

// ─── Assertions ───────────────────────────────────────────────────────────────

fn assert_error<T>(
    result: Result<T, Error>,
    elapsed: Duration,
    type_byte: u8,
    length: u32,
    expected: Expected,
) {
    let case = format!("type '{}' length {length}", type_byte as char);
    let error = result.err();
    match expected {
        Expected::ProtocolBug(message) => {
            assert!(
                matches!(&error, Some(Error::ProtocolBug(_))),
                "{case}: expected Error::ProtocolBug, got {error:?}"
            );
            assert_eq!(
                error.map(|error| error.to_string()),
                Some(format!("Protocol bug: {message}")),
                "{case}"
            );
        }
        Expected::WithinLimit => assert!(
            error.is_some()
                && !matches!(&error, Some(Error::ProtocolBug(message)) if message.contains("exceeds the limit")),
            "{case}: expected an error other than a message length limit Error::ProtocolBug, got {error:?}"
        ),
    }
    assert!(
        elapsed < UPPER_BOUND,
        "{case}: failed too late: {elapsed:?}"
    );
}

// ─── Message Length After Startup ─────────────────────────────────────────────

#[test]
fn sync_message_length_after_startup() -> TestResult {
    for (type_byte, length, expected) in header_cases() {
        let server = FakeServer::header_after_query(type_byte, length)?;
        let mut conn = zero_postgres::sync::Conn::new(server.opts())?;
        let started = Instant::now();
        let result = conn.query_drop("SELECT 1");
        let elapsed = started.elapsed();
        drop(conn);
        assert_error(result, elapsed, type_byte, length, expected);
        server.join()?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_message_length_after_startup() -> TestResult {
    for (type_byte, length, expected) in header_cases() {
        let server = FakeServer::header_after_query(type_byte, length)?;
        let mut opts = server.opts();
        opts.client_timeout.connect = Some(UPPER_BOUND);
        opts.client_timeout.query = Some(UPPER_BOUND);
        let mut conn = zero_postgres::tokio::Conn::new(opts).await?;
        let started = Instant::now();
        let result = conn.query_drop("SELECT 1").await;
        let elapsed = started.elapsed();
        drop(conn);
        assert_error(result, elapsed, type_byte, length, expected);
        server.join()?;
    }
    Ok(())
}

#[compio::test]
async fn compio_message_length_after_startup() -> TestResult {
    for (type_byte, length, expected) in header_cases() {
        let server = FakeServer::header_after_query(type_byte, length)?;
        let mut opts = server.opts();
        opts.client_timeout.connect = Some(UPPER_BOUND);
        opts.client_timeout.query = Some(UPPER_BOUND);
        let mut conn = zero_postgres::compio::Conn::new(opts).await?;
        let started = Instant::now();
        let result = conn.query_drop("SELECT 1").await;
        let elapsed = started.elapsed();
        drop(conn);
        assert_error(result, elapsed, type_byte, length, expected);
        server.join_on_compio().await?;
    }
    Ok(())
}
