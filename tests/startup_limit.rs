#![cfg(all(feature = "sync", feature = "tokio", feature = "compio"))]
#![allow(clippy::panic_in_result_fn)]

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use zero_postgres::consts::{
    SERVER_CONNECTION_PHASE_AUTHENTICATION_LENGTH, SERVER_CONNECTION_PHASE_MESSAGE_LENGTH,
};
use zero_postgres::{Error, Opts};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const UPPER_BOUND: Duration = Duration::from_secs(5);
const SSL_REQUEST_CODE: u32 = 80_877_103;

// ─── Fake Server ──────────────────────────────────────────────────────────────

struct FakeServer {
    port: u16,
    handle: JoinHandle<std::io::Result<()>>,
}

impl FakeServer {
    fn header_only(type_byte: u8, length: u32) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept()?;
            read_startup(&mut stream)?;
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
    UnexpectedEof,
    NotMessageLength,
}

fn length_cases() -> Result<[(u8, u32, Expected); 12], Box<dyn std::error::Error>> {
    let authentication = SERVER_CONNECTION_PHASE_AUTHENTICATION_LENGTH;
    let connection_phase = SERVER_CONNECTION_PHASE_MESSAGE_LENGTH;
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
    Ok([
        (
            b'R',
            authentication + 1,
            exceeds(authentication + 1, authentication),
        ),
        (b'R', u32::MAX, exceeds(u32::MAX, authentication)),
        (b'R', authentication, Expected::UnexpectedEof),
        (b'R', 0, shorter(0)),
        (b'R', 3, shorter(3)),
        (b'R', 4, Expected::NotMessageLength),
        (b'K', 265, exceeds(265, 264)),
        (b'K', 264, Expected::UnexpectedEof),
        (b'v', 10_013, exceeds(10_013, 10_012)),
        (b'v', 10_012, Expected::UnexpectedEof),
        (
            b'S',
            connection_phase + 1,
            exceeds(connection_phase + 1, connection_phase),
        ),
        (b'S', connection_phase, Expected::UnexpectedEof),
    ])
}

// ─── Assertions ───────────────────────────────────────────────────────────────

fn assert_error<T>(result: Result<T, Error>, elapsed: Duration, length: u32, expected: Expected) {
    let error = result.err();
    match expected {
        Expected::ProtocolBug(message) => {
            assert!(
                matches!(&error, Some(Error::ProtocolBug(_))),
                "length {length}: expected Error::ProtocolBug, got {error:?}"
            );
            assert_eq!(
                error.map(|error| error.to_string()),
                Some(format!("Protocol bug: {message}"))
            );
        }
        Expected::UnexpectedEof => assert!(
            matches!(&error, Some(Error::Network(io_error)) if io_error.kind() == ErrorKind::UnexpectedEof),
            "length {length}: expected Error::Network(UnexpectedEof), got {error:?}"
        ),
        Expected::NotMessageLength => assert!(
            error.is_some()
                && !matches!(&error, Some(Error::ProtocolBug(message)) if message.starts_with("message length")),
            "length {length}: expected an error other than a message length Error::ProtocolBug, got {error:?}"
        ),
    }
    assert!(
        elapsed < UPPER_BOUND,
        "length {length}: failed too late: {elapsed:?}"
    );
}

// ─── Startup Message Length ───────────────────────────────────────────────────

#[test]
fn sync_startup_message_length() -> TestResult {
    for (type_byte, length, expected) in length_cases()? {
        let server = FakeServer::header_only(type_byte, length)?;
        let started = Instant::now();
        let result = zero_postgres::sync::Conn::new(server.opts());
        assert_error(result, started.elapsed(), length, expected);
        server.join()?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_startup_message_length() -> TestResult {
    for (type_byte, length, expected) in length_cases()? {
        let server = FakeServer::header_only(type_byte, length)?;
        let mut opts = server.opts();
        opts.client_timeout.connect = Some(UPPER_BOUND);
        let started = Instant::now();
        let result = zero_postgres::tokio::Conn::new(opts).await;
        assert_error(result, started.elapsed(), length, expected);
        server.join()?;
    }
    Ok(())
}

#[compio::test]
async fn compio_startup_message_length() -> TestResult {
    for (type_byte, length, expected) in length_cases()? {
        let server = FakeServer::header_only(type_byte, length)?;
        let mut opts = server.opts();
        opts.client_timeout.connect = Some(UPPER_BOUND);
        let started = Instant::now();
        let result = zero_postgres::compio::Conn::new(opts).await;
        assert_error(result, started.elapsed(), length, expected);
        server.join_on_compio().await?;
    }
    Ok(())
}
