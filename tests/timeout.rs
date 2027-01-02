#![cfg(all(feature = "tokio", feature = "compio"))]
#![allow(clippy::panic_in_result_fn)]

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use zero_postgres::handler::DropHandler;
use zero_postgres::{ClientTimeout, Error, Opts};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TIMEOUT: Duration = Duration::from_millis(300);
const RESTARTED_TIMEOUT: Duration = Duration::from_secs(1);
const TIMEOUT_TOLERANCE: Duration = Duration::from_millis(20);
const UPPER_BOUND: Duration = Duration::from_secs(5);
const SSL_REQUEST_CODE: u32 = 80_877_103;
const RECEIVE_BUFFER_SIZE: usize = 64 * 1024;

// ─── Fake Server ──────────────────────────────────────────────────────────────

struct FakeServer {
    port: u16,
    handle: JoinHandle<std::io::Result<()>>,
}

impl FakeServer {
    fn spawn<F>(behavior: F) -> std::io::Result<Self>
    where
        F: FnOnce(TcpStream) -> std::io::Result<()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        socket2::SockRef::from(&listener).set_recv_buffer_size(RECEIVE_BUFFER_SIZE)?;
        let port = listener.local_addr()?.port();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept()?;
            behavior(stream)
        });
        Ok(Self { port, handle })
    }

    fn silent() -> std::io::Result<Self> {
        Self::spawn(drain)
    }

    fn unresponsive_after_startup() -> std::io::Result<Self> {
        Self::spawn(|mut stream| {
            read_startup(&mut stream)?;
            write_ready(&mut stream)?;
            drain(stream)
        })
    }

    fn silent_after_responses(responses: &'static [&'static [u8]]) -> std::io::Result<Self> {
        Self::spawn(move |mut stream| {
            read_startup(&mut stream)?;
            write_ready(&mut stream)?;
            for response in responses {
                read_request(&mut stream)?;
                stream.write_all(response)?;
            }
            read_request(&mut stream)?;
            drain(stream)
        })
    }

    fn slow_responder(delay: Duration) -> std::io::Result<Self> {
        Self::spawn(move |mut stream| {
            read_startup(&mut stream)?;
            write_ready(&mut stream)?;
            answer_queries(stream, delay)
        })
    }

    fn opts(&self) -> Opts {
        Opts {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "u".into(),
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

fn drain(mut stream: TcpStream) -> std::io::Result<()> {
    std::io::copy(&mut stream, &mut std::io::sink())?;
    Ok(())
}

fn answer_queries(mut stream: TcpStream, delay: Duration) -> std::io::Result<()> {
    loop {
        let mut header = [0u8; 5];
        match stream.read_exact(&mut header) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        }
        let [tag, length @ ..] = header;
        let mut body = vec![0u8; (u32::from_be_bytes(length) as usize).saturating_sub(4)];
        stream.read_exact(&mut body)?;
        match tag {
            b'Q' => {
                thread::sleep(delay);
                write_command_complete(&mut stream, "SELECT 1")?;
                write_ready_for_query(&mut stream)?;
            }
            b'X' => return drain(stream),
            _ => {}
        }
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

fn read_request(stream: &mut TcpStream) -> std::io::Result<()> {
    loop {
        let mut tag = [0];
        stream.read_exact(&mut tag)?;
        read_untyped_packet(stream)?;
        if matches!(&tag, b"Q" | b"S" | b"H" | b"c") {
            return Ok(());
        }
    }
}

fn write_ready(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0])?;
    write_ready_for_query(stream)
}

fn write_ready_for_query(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(&[b'Z', 0, 0, 0, 5, b'I'])
}

fn write_command_complete(stream: &mut TcpStream, tag: &str) -> std::io::Result<()> {
    let length = u32::try_from(4 + tag.len() + 1)
        .map_err(|_overflow| std::io::Error::from(ErrorKind::InvalidInput))?;
    let mut message = vec![b'C'];
    message.extend_from_slice(&length.to_be_bytes());
    message.extend_from_slice(tag.as_bytes());
    message.push(0);
    stream.write_all(&message)
}

// ─── Assertions ───────────────────────────────────────────────────────────────

fn assert_timed_out<T>(result: Result<T, Error>, elapsed: Duration, timeout: Duration) {
    let error = result.err();
    assert!(
        matches!(&error, Some(Error::Timeout)),
        "expected Error::Timeout, got {error:?}"
    );
    assert!(
        elapsed >= timeout.saturating_sub(TIMEOUT_TOLERANCE),
        "timed out too early: {elapsed:?} < {timeout:?}"
    );
    assert!(
        elapsed < UPPER_BOUND,
        "timed out too late: {elapsed:?} >= {UPPER_BOUND:?}"
    );
}

// ─── Async Startup Timeout ────────────────────────────────────────────────────

#[tokio::test]
async fn tokio_async_startup_timeout_against_silent_server() -> TestResult {
    let server = FakeServer::silent()?;
    let mut opts = server.opts();
    opts.client_timeout.async_startup = Some(TIMEOUT);
    let started = Instant::now();
    let result = zero_postgres::tokio::Conn::new(opts).await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    server.join()
}

#[compio::test]
async fn compio_async_startup_timeout_against_silent_server() -> TestResult {
    let server = FakeServer::silent()?;
    let mut opts = server.opts();
    opts.client_timeout.async_startup = Some(TIMEOUT);
    let started = Instant::now();
    let result = zero_postgres::compio::Conn::new(opts).await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    server.join_on_compio().await
}

// ─── Async Query Timeout ──────────────────────────────────────────────────────

const SHORT_STARTUP_TIMEOUT: Duration = Duration::from_millis(100);
const PAST_STARTUP_DEADLINE: Duration = Duration::from_millis(250);

#[tokio::test]
async fn tokio_async_query_timeout_breaks_connection() -> TestResult {
    let server = FakeServer::unresponsive_after_startup()?;
    let mut opts = server.opts();
    opts.client_timeout.async_startup = Some(SHORT_STARTUP_TIMEOUT);
    opts.client_timeout.async_query = Some(TIMEOUT);
    let mut conn = zero_postgres::tokio::Conn::new(opts).await?;
    assert!(!conn.is_broken());
    tokio::time::sleep(PAST_STARTUP_DEADLINE).await;

    let started = Instant::now();
    let result = tokio::time::timeout(UPPER_BOUND, conn.query_drop("SELECT 1")).await?;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());

    let retried = Instant::now();
    let second = conn.query_drop("SELECT 2").await;
    assert!(second.is_err(), "query on broken connection succeeded");
    assert!(retried.elapsed() < UPPER_BOUND);
    assert!(conn.is_broken());

    drop(conn);
    server.join()
}

#[compio::test]
async fn compio_async_query_timeout_breaks_connection() -> TestResult {
    let server = FakeServer::unresponsive_after_startup()?;
    let mut opts = server.opts();
    opts.client_timeout.async_startup = Some(SHORT_STARTUP_TIMEOUT);
    opts.client_timeout.async_query = Some(TIMEOUT);
    let mut conn = zero_postgres::compio::Conn::new(opts).await?;
    assert!(!conn.is_broken());
    compio::time::sleep(PAST_STARTUP_DEADLINE).await;

    let started = Instant::now();
    let result = compio::time::timeout(UPPER_BOUND, conn.query_drop("SELECT 1")).await?;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());

    let retried = Instant::now();
    let second = conn.query_drop("SELECT 2").await;
    assert!(second.is_err(), "query on broken connection succeeded");
    assert!(retried.elapsed() < UPPER_BOUND);
    assert!(conn.is_broken());

    drop(conn);
    server.join_on_compio().await
}

const RESPONSE_DELAY: Duration = Duration::from_millis(150);
const QUERY_COUNT: u32 = 8;

#[tokio::test]
async fn tokio_async_query_timeout_is_per_request() -> TestResult {
    let server = FakeServer::slow_responder(RESPONSE_DELAY)?;
    let mut opts = server.opts();
    opts.client_timeout.async_query = Some(RESTARTED_TIMEOUT);
    let mut conn = zero_postgres::tokio::Conn::new(opts).await?;
    let started = Instant::now();
    for _ in 0..QUERY_COUNT {
        conn.query_drop("SELECT 1").await?;
    }
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    assert!(!conn.is_broken());
    drop(conn);
    server.join()
}

#[compio::test]
async fn compio_async_query_timeout_is_per_request() -> TestResult {
    let server = FakeServer::slow_responder(RESPONSE_DELAY)?;
    let mut opts = server.opts();
    opts.client_timeout.async_query = Some(RESTARTED_TIMEOUT);
    let mut conn = zero_postgres::compio::Conn::new(opts).await?;
    let started = Instant::now();
    for _ in 0..QUERY_COUNT {
        conn.query_drop("SELECT 1").await?;
    }
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    assert!(!conn.is_broken());
    drop(conn);
    server.join_on_compio().await
}

const PREPARE_RESPONSE: &[u8] = b"1\0\0\0\x04t\0\0\0\x06\0\0n\0\0\0\x04Z\0\0\0\x05I";
const BIND_RESPONSE: &[u8] = b"1\0\0\0\x042\0\0\0\x04";
const BEGIN_RESPONSE: &[u8] = b"C\0\0\0\x0aBEGIN\0Z\0\0\0\x05T";
const BIND_IN_TRANSACTION_RESPONSE: &[u8] = b"1\0\0\0\x042\0\0\0\x04Z\0\0\0\x05T";
const COPY_IN_RESPONSE: &[u8] = b"G\0\0\0\x07\0\0\0";

fn check_operation_timed_out(
    result: Result<(), Error>,
    elapsed: Duration,
    is_broken: bool,
) -> TestResult {
    match (result, is_broken) {
        (Err(Error::Timeout), true) if elapsed >= TIMEOUT.saturating_sub(TIMEOUT_TOLERANCE) => {
            Ok(())
        }
        (result, is_broken) => {
            Err(format!("{result:?} after {elapsed:?}, is_broken: {is_broken}").into())
        }
    }
}

macro_rules! assert_operations_time_out {
    ($runtime:ident; $($name:literal, $responses:expr, |$conn:ident| $operation:expr;)+) => {{
        let failures = std::cell::RefCell::new(Vec::new());
        tokio::join!($(async {
            let outcome = $runtime::time::timeout(UPPER_BOUND, async {
                let server = FakeServer::silent_after_responses(&$responses)?;
                let mut opts = server.opts();
                opts.client_timeout.async_query = Some(TIMEOUT);
                let mut connected = zero_postgres::$runtime::Conn::new(opts).await?;
                let started = Instant::now();
                let result = {
                    let $conn = &mut connected;
                    async { $operation }.await
                };
                check_operation_timed_out(result, started.elapsed(), connected.is_broken())?;
                drop(connected);
                while !server.handle.is_finished() {
                    $runtime::time::sleep(Duration::from_millis(10)).await;
                }
                server.join()
            })
            .await;
            let failure = match outcome {
                Ok(Ok(())) => return,
                Ok(Err(error)) => error.to_string(),
                Err(_elapsed) => format!("still waiting after {UPPER_BOUND:?}"),
            };
            failures.borrow_mut().push(format!("{}: {failure}", $name));
        }),+);
        let failures = failures.into_inner();
        assert!(failures.is_empty(), "{failures:#?}");
    }};
}

macro_rules! assert_every_operation_times_out {
    ($runtime:ident; $($runtime_specific:tt)*) => {
        assert_operations_time_out! {
            $runtime;
            "query", [], |conn| conn.query_drop("SELECT 1").await.map(drop);
            "prepare", [], |conn| conn.prepare("SELECT 1").await.map(drop);
            "prepare_batch", [], |conn| conn.prepare_batch(&["SELECT 1"]).await.map(drop);
            "exec", [], |conn| conn.exec_drop("SELECT 1", ()).await.map(drop);
            "exec_batch", [], |conn| conn.exec_batch_drop("SELECT 1", &[(), ()]).await;
            "close_statement", [PREPARE_RESPONSE], |conn| {
                let statement = conn.prepare("SELECT 1").await?;
                conn.close_statement(&statement).await
            };
            "exec_portal bind", [], |conn| {
                conn.exec_portal("SELECT 1", (), async |_portal| Ok(())).await
            };
            "exec_portal sync", [BIND_RESPONSE], |conn| {
                conn.exec_portal("SELECT 1", (), async |_portal| Ok(())).await
            };
            "UnnamedPortal::exec", [BIND_RESPONSE], |conn| {
                conn.exec_portal("SELECT 1", (), async |portal| {
                    portal.exec(1, &mut DropHandler::new()).await.map(drop)
                })
                .await
            };
            "exec_portal_named", [BEGIN_RESPONSE], |conn| {
                conn.transaction(async |conn, tx| {
                    tx.exec_portal_named(conn, "SELECT 1", ()).await.map(drop)
                })
                .await
            };
            "NamedPortal::exec", [BEGIN_RESPONSE, BIND_IN_TRANSACTION_RESPONSE], |conn| {
                conn.transaction(async |conn, tx| {
                    let mut portal = tx.exec_portal_named(conn, "SELECT 1", ()).await?;
                    portal.exec(conn, 1, &mut DropHandler::new()).await
                })
                .await
            };
            "NamedPortal::close", [BEGIN_RESPONSE, BIND_IN_TRANSACTION_RESPONSE], |conn| {
                conn.transaction(async |conn, tx| {
                    let portal = tx.exec_portal_named(conn, "SELECT 1", ()).await?;
                    portal.close(conn).await
                })
                .await
            };
            "pipeline read", [], |conn| {
                conn.pipeline(async |pipeline| {
                    pipeline.exec("SELECT 1", ())?;
                    pipeline.read_drop().await
                })
                .await
            };
            "pipeline cleanup", [], |conn| {
                conn.pipeline(async |pipeline| pipeline.exec("SELECT 1", ())).await
            };
            $($runtime_specific)*
        }
    };
}

#[tokio::test]
async fn tokio_async_query_timeout_applies_to_every_operation() {
    assert_every_operation_times_out! {
        tokio;
        "copy_in start", [], |conn| {
            conn.copy_in("COPY t FROM STDIN", async |_copy| Ok(())).await.map(drop)
        };
        "copy_in finish", [COPY_IN_RESPONSE], |conn| {
            conn.copy_in("COPY t FROM STDIN", async |_copy| Ok(())).await.map(drop)
        };
        "CopyOut::read_row_bytes", [], |conn| {
            conn.copy_out("COPY t TO STDOUT", async |copy| copy.read_row_bytes().await.map(drop))
                .await
                .map(drop)
        };
        "copy_out finish", [], |conn| {
            conn.copy_out("COPY t TO STDOUT", async |_copy| Ok(())).await.map(drop)
        };
    }
}

#[compio::test]
async fn compio_async_query_timeout_applies_to_every_operation() {
    assert_every_operation_times_out! { compio; }
}

#[cfg(not(windows))]
#[tokio::test]
async fn tokio_async_query_timeout_applies_to_close() -> TestResult {
    let (server, release) = stop_reading_after_responding_to_partial_query()?;
    let mut opts = server.opts();
    opts.client_timeout.async_query = Some(TIMEOUT);
    let mut conn = zero_postgres::tokio::Conn::new(opts).await?;
    conn.query_drop(&" ".repeat(UNSENDABLE_SQL_LENGTH)).await?;
    let started = Instant::now();
    let result = tokio::time::timeout(UPPER_BOUND, conn.close()).await?;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    drop(release);
    server.join()
}

#[cfg(not(windows))]
#[compio::test]
async fn compio_async_query_timeout_applies_to_close() -> TestResult {
    let (server, release) = stop_reading_after_responding_to_partial_query()?;
    let mut opts = server.opts();
    opts.client_timeout.async_query = Some(TIMEOUT);
    let mut conn = zero_postgres::compio::Conn::new(opts).await?;
    conn.query_drop(&" ".repeat(UNSENDABLE_SQL_LENGTH)).await?;
    let started = Instant::now();
    let result = compio::time::timeout(UPPER_BOUND, conn.close()).await?;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    drop(release);
    server.join_on_compio().await
}

// ─── Socket Timeouts ──────────────────────────────────────────────────────────

const TIMEOUT_MS: Option<u32> = Some(300);
const RESTARTED_TIMEOUT_MS: Option<u32> = Some(1_000);
const READ_TIMEOUT_MS: Option<u32> = Some(10_000);
const UNSENDABLE_SQL_LENGTH: usize = 8 * 1024 * 1024;
const PARTIAL_WRITE_DELAY: Duration = Duration::from_millis(200);
const PARTIAL_READ_DELAY: Duration = Duration::from_millis(100);
const PARTIAL_READ_LENGTH: usize = 512 * 1024;

#[cfg(not(windows))]
fn stop_reading_after_startup() -> std::io::Result<(FakeServer, mpsc::Sender<()>)> {
    let (release, released) = mpsc::channel::<()>();
    let server = FakeServer::spawn(move |mut stream| {
        read_startup(&mut stream)?;
        write_ready(&mut stream)?;
        let _ = released.recv();
        Ok(())
    })?;
    Ok((server, release))
}

#[cfg(not(windows))]
fn stop_reading_after_responding_to_partial_query()
-> std::io::Result<(FakeServer, mpsc::Sender<()>)> {
    let (release, released) = mpsc::channel::<()>();
    let server = FakeServer::spawn(move |mut stream| {
        read_startup(&mut stream)?;
        write_ready(&mut stream)?;
        stream.read_exact(&mut [0])?;
        write_command_complete(&mut stream, "SELECT 1")?;
        write_ready_for_query(&mut stream)?;
        let _ = released.recv();
        Ok(())
    })?;
    Ok((server, release))
}

fn stop_reading_after_copy_in_response() -> std::io::Result<(FakeServer, mpsc::Sender<()>)> {
    let (release, released) = mpsc::channel::<()>();
    let server = FakeServer::spawn(move |mut stream| {
        read_startup(&mut stream)?;
        write_ready(&mut stream)?;
        let mut query_tag = [0];
        stream.read_exact(&mut query_tag)?;
        read_untyped_packet(&mut stream)?;
        stream.write_all(&[b'G', 0, 0, 0, 7, 0, 0, 0])?;
        let _ = released.recv();
        Ok(())
    })?;
    Ok((server, release))
}

fn trickle_response_after_startup() -> std::io::Result<FakeServer> {
    FakeServer::spawn(|mut stream| {
        stream.set_nodelay(true)?;
        read_startup(&mut stream)?;
        write_ready(&mut stream)?;
        let mut tag = [0];
        stream.read_exact(&mut tag)?;
        read_untyped_packet(&mut stream)?;
        for byte in b"Z\x00\x00\x00\x05I" {
            thread::sleep(PARTIAL_WRITE_DELAY);
            stream.write_all(&[*byte])?;
        }
        drain(stream)
    })
}

fn read_slowly_after_startup() -> std::io::Result<FakeServer> {
    FakeServer::spawn(|mut stream| {
        let mut part = vec![0u8; PARTIAL_READ_LENGTH];
        read_startup(&mut stream)?;
        write_ready(&mut stream)?;
        let mut header = [0u8; 5];
        stream.read_exact(&mut header)?;
        let [_, length @ ..] = header;
        let mut remaining = (u32::from_be_bytes(length) as usize).saturating_sub(4);
        while remaining > 0 {
            thread::sleep(PARTIAL_READ_DELAY);
            let part_length = remaining.min(PARTIAL_READ_LENGTH);
            stream.read_exact(&mut part[..part_length])?;
            remaining -= part_length;
        }
        write_command_complete(&mut stream, "SELECT 1")?;
        write_ready_for_query(&mut stream)?;
        drain(stream)
    })
}

fn socket_read_opts(server: &FakeServer) -> Opts {
    let mut opts = server.opts();
    opts.client_timeout = ClientTimeout {
        async_startup: None,
        async_query: None,
        socket_read_ms: TIMEOUT_MS,
        ..ClientTimeout::default()
    };
    opts
}

fn socket_write_opts(server: &FakeServer) -> Opts {
    let mut opts = server.opts();
    opts.client_timeout = ClientTimeout {
        async_startup: None,
        async_query: None,
        socket_read_ms: READ_TIMEOUT_MS,
        socket_write_ms: TIMEOUT_MS,
        ..ClientTimeout::default()
    };
    opts
}

#[cfg(feature = "sync")]
#[test]
fn sync_socket_read_timeout_breaks_connection() -> TestResult {
    let server = FakeServer::unresponsive_after_startup()?;
    let mut conn = zero_postgres::sync::Conn::new(socket_read_opts(&server))?;
    let started = Instant::now();
    let result = conn.query_drop("SELECT 1");
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(conn);
    server.join()
}

#[tokio::test]
async fn tokio_socket_read_timeout_breaks_connection() -> TestResult {
    let server = FakeServer::unresponsive_after_startup()?;
    let mut conn = zero_postgres::tokio::Conn::new(socket_read_opts(&server)).await?;
    let started = Instant::now();
    let result = conn.query_drop("SELECT 1").await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(conn);
    server.join()
}

#[compio::test]
async fn compio_socket_read_timeout_breaks_connection() -> TestResult {
    let server = FakeServer::unresponsive_after_startup()?;
    let mut conn = zero_postgres::compio::Conn::new(socket_read_opts(&server)).await?;
    let started = Instant::now();
    let result = conn.query_drop("SELECT 1").await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(conn);
    server.join_on_compio().await
}

#[cfg(feature = "sync")]
#[test]
fn sync_socket_read_timeout_applies_during_startup() -> TestResult {
    let server = FakeServer::silent()?;
    let started = Instant::now();
    let result = zero_postgres::sync::Conn::new(socket_read_opts(&server));
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    server.join()
}

#[cfg(feature = "sync")]
#[test]
fn sync_socket_read_timeout_restarts_on_every_read() -> TestResult {
    let server = trickle_response_after_startup()?;
    let mut opts = socket_read_opts(&server);
    opts.client_timeout.socket_read_ms = RESTARTED_TIMEOUT_MS;
    let mut conn = zero_postgres::sync::Conn::new(opts)?;
    let started = Instant::now();
    conn.query_drop("SELECT 1")?;
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    drop(conn);
    server.join()
}

#[tokio::test]
async fn tokio_socket_read_timeout_restarts_on_every_read() -> TestResult {
    let server = trickle_response_after_startup()?;
    let mut opts = socket_read_opts(&server);
    opts.client_timeout.socket_read_ms = RESTARTED_TIMEOUT_MS;
    let mut conn = zero_postgres::tokio::Conn::new(opts).await?;
    let started = Instant::now();
    conn.query_drop("SELECT 1").await?;
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    drop(conn);
    server.join()
}

#[compio::test]
async fn compio_socket_read_timeout_restarts_on_every_read() -> TestResult {
    let server = trickle_response_after_startup()?;
    let mut opts = socket_read_opts(&server);
    opts.client_timeout.socket_read_ms = RESTARTED_TIMEOUT_MS;
    let mut conn = zero_postgres::compio::Conn::new(opts).await?;
    let started = Instant::now();
    conn.query_drop("SELECT 1").await?;
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    drop(conn);
    server.join_on_compio().await
}

#[cfg(all(feature = "sync", not(windows)))]
#[test]
fn sync_socket_write_timeout_breaks_connection() -> TestResult {
    let (server, release) = stop_reading_after_startup()?;
    let mut conn = zero_postgres::sync::Conn::new(socket_write_opts(&server))?;
    let sql = " ".repeat(UNSENDABLE_SQL_LENGTH);
    let started = Instant::now();
    let result = conn.query_drop(&sql);
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(release);
    server.join()
}

#[cfg(not(windows))]
#[tokio::test]
async fn tokio_socket_write_timeout_breaks_connection() -> TestResult {
    let (server, release) = stop_reading_after_startup()?;
    let mut conn = zero_postgres::tokio::Conn::new(socket_write_opts(&server)).await?;
    let sql = " ".repeat(UNSENDABLE_SQL_LENGTH);
    let started = Instant::now();
    let result = conn.query_drop(&sql).await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(release);
    server.join()
}

#[cfg(not(windows))]
#[compio::test]
async fn compio_socket_write_timeout_breaks_connection() -> TestResult {
    let (server, release) = stop_reading_after_startup()?;
    let mut conn = zero_postgres::compio::Conn::new(socket_write_opts(&server)).await?;
    let sql = " ".repeat(UNSENDABLE_SQL_LENGTH);
    let started = Instant::now();
    let result = conn.query_drop(&sql).await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(release);
    server.join_on_compio().await
}

#[cfg(feature = "sync")]
#[test]
fn sync_socket_write_timeout_during_copy_in_breaks_connection() -> TestResult {
    let (server, release) = stop_reading_after_copy_in_response()?;
    let mut conn = zero_postgres::sync::Conn::new(socket_write_opts(&server))?;
    let rows = vec![b' '; UNSENDABLE_SQL_LENGTH];
    let started = Instant::now();
    let result = conn.copy_in("COPY t FROM STDIN", |copy| copy.push_bytes(&rows));
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(release);
    server.join()
}

#[tokio::test]
async fn tokio_socket_write_timeout_during_copy_in_breaks_connection() -> TestResult {
    let (server, release) = stop_reading_after_copy_in_response()?;
    let mut conn = zero_postgres::tokio::Conn::new(socket_write_opts(&server)).await?;
    let rows = vec![b' '; UNSENDABLE_SQL_LENGTH];
    let started = Instant::now();
    let result = conn
        .copy_in("COPY t FROM STDIN", async |copy| {
            copy.push_bytes(&rows).await
        })
        .await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    assert!(conn.is_broken());
    drop(release);
    server.join()
}

#[cfg(feature = "sync")]
#[test]
fn sync_socket_write_timeout_restarts_on_every_write() -> TestResult {
    let server = read_slowly_after_startup()?;
    let mut opts = socket_write_opts(&server);
    opts.client_timeout.socket_write_ms = RESTARTED_TIMEOUT_MS;
    let mut conn = zero_postgres::sync::Conn::new(opts)?;
    let sql = " ".repeat(UNSENDABLE_SQL_LENGTH);
    let started = Instant::now();
    conn.query_drop(&sql)?;
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    drop(conn);
    server.join()
}

#[tokio::test]
async fn tokio_socket_write_timeout_restarts_on_every_write() -> TestResult {
    let server = read_slowly_after_startup()?;
    let mut opts = socket_write_opts(&server);
    opts.client_timeout.socket_write_ms = RESTARTED_TIMEOUT_MS;
    let mut conn = zero_postgres::tokio::Conn::new(opts).await?;
    let sql = " ".repeat(UNSENDABLE_SQL_LENGTH);
    let started = Instant::now();
    conn.query_drop(&sql).await?;
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    drop(conn);
    server.join()
}

#[compio::test]
async fn compio_socket_write_timeout_restarts_on_every_write() -> TestResult {
    let server = read_slowly_after_startup()?;
    let mut opts = socket_write_opts(&server);
    opts.client_timeout.socket_write_ms = RESTARTED_TIMEOUT_MS;
    let mut conn = zero_postgres::compio::Conn::new(opts).await?;
    let sql = " ".repeat(UNSENDABLE_SQL_LENGTH);
    let started = Instant::now();
    conn.query_drop(&sql).await?;
    assert!(started.elapsed() > RESTARTED_TIMEOUT);
    drop(conn);
    server.join_on_compio().await
}

fn zero_socket_timeout_opts(server: &FakeServer) -> Opts {
    let mut opts = server.opts();
    opts.client_timeout.tcp_connect_ms = Some(0);
    opts.client_timeout.socket_read_ms = Some(0);
    opts.client_timeout.socket_write_ms = Some(0);
    opts
}

#[cfg(feature = "sync")]
#[test]
fn sync_zero_socket_timeouts_are_unlimited() -> TestResult {
    let server = FakeServer::slow_responder(RESPONSE_DELAY)?;
    let mut conn = zero_postgres::sync::Conn::new(zero_socket_timeout_opts(&server))?;
    conn.query_drop("SELECT 1")?;
    drop(conn);
    server.join()
}

#[tokio::test]
async fn tokio_zero_socket_timeouts_are_unlimited() -> TestResult {
    let server = FakeServer::slow_responder(RESPONSE_DELAY)?;
    let mut conn = zero_postgres::tokio::Conn::new(zero_socket_timeout_opts(&server)).await?;
    conn.query_drop("SELECT 1").await?;
    drop(conn);
    server.join()
}

#[compio::test]
async fn compio_zero_socket_timeouts_are_unlimited() -> TestResult {
    let server = FakeServer::slow_responder(RESPONSE_DELAY)?;
    let mut conn = zero_postgres::compio::Conn::new(zero_socket_timeout_opts(&server)).await?;
    conn.query_drop("SELECT 1").await?;
    drop(conn);
    server.join_on_compio().await
}

#[cfg(target_os = "linux")]
struct FullListener {
    opts: Opts,
    _listener: TcpListener,
    _queued: Vec<socket2::Socket>,
}

#[cfg(target_os = "linux")]
impl FullListener {
    fn spawn() -> std::io::Result<Self> {
        let listener = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
        listener.bind(&std::net::SocketAddr::from(([127, 0, 0, 1], 0)).into())?;
        listener.listen(0)?;
        let listener = TcpListener::from(listener);
        let address = listener.local_addr()?;
        let mut queued = Vec::new();
        for _ in 0..4 {
            let client = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
            client.set_nonblocking(true)?;
            let _ = client.connect(&address.into());
            queued.push(client);
        }
        Ok(Self {
            opts: Opts {
                host: "127.0.0.1".into(),
                port: address.port(),
                user: "u".into(),
                client_timeout: ClientTimeout {
                    async_startup: None,
                    tcp_connect_ms: TIMEOUT_MS,
                    ..ClientTimeout::default()
                },
                ..Opts::default()
            },
            _listener: listener,
            _queued: queued,
        })
    }
}

#[cfg(all(feature = "sync", target_os = "linux"))]
#[test]
fn sync_tcp_connect_timeout() -> TestResult {
    let full = FullListener::spawn()?;
    let started = Instant::now();
    let result = zero_postgres::sync::Conn::new(full.opts.clone());
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn tokio_tcp_connect_timeout() -> TestResult {
    let full = FullListener::spawn()?;
    let started = Instant::now();
    let result = zero_postgres::tokio::Conn::new(full.opts.clone()).await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    Ok(())
}

#[cfg(target_os = "linux")]
#[compio::test]
async fn compio_tcp_connect_timeout() -> TestResult {
    let full = FullListener::spawn()?;
    let started = Instant::now();
    let result = zero_postgres::compio::Conn::new(full.opts.clone()).await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    Ok(())
}

fn unreachable_opts() -> Result<Opts, Box<dyn std::error::Error>> {
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    Ok(Opts {
        host: "127.0.0.1".into(),
        port,
        user: "u".into(),
        ..Opts::default()
    })
}

#[cfg(feature = "sync")]
#[test]
fn sync_invalid_keepalive_is_rejected_before_connecting() -> TestResult {
    let mut opts = unreachable_opts()?;
    opts.client_timeout.tcp_keepalive_count = 0;
    let result = zero_postgres::sync::Conn::new(opts);
    assert!(matches!(result, Err(Error::InvalidOpts(_))));
    Ok(())
}

#[tokio::test]
async fn tokio_invalid_keepalive_is_rejected_before_connecting() -> TestResult {
    let mut opts = unreachable_opts()?;
    opts.client_timeout.tcp_keepalive_count = 0;
    let result = zero_postgres::tokio::Conn::new(opts).await;
    assert!(matches!(result, Err(Error::InvalidOpts(_))));
    Ok(())
}

#[compio::test]
async fn compio_invalid_keepalive_is_rejected_before_connecting() -> TestResult {
    let mut opts = unreachable_opts()?;
    opts.client_timeout.tcp_keepalive_count = 0;
    let result = zero_postgres::compio::Conn::new(opts).await;
    assert!(matches!(result, Err(Error::InvalidOpts(_))));
    Ok(())
}

// ─── Pool Get Timeout ─────────────────────────────────────────────────────────

const POOL_GET_TIMEOUT: Duration = Duration::from_millis(500);
const MIN_CONNECT_ATTEMPTS: usize = 3;
const PERMANENT_ERROR_BOUND: Duration = Duration::from_millis(50);

struct ClosingServer {
    port: u16,
    accepted: Arc<AtomicUsize>,
}

impl ClosingServer {
    fn spawn() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&accepted);
        thread::spawn(move || {
            for stream in listener.incoming() {
                counter.fetch_add(1, Ordering::SeqCst);
                drop(stream);
            }
        });
        Ok(Self { port, accepted })
    }

    fn opts(&self) -> Opts {
        Opts {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "u".into(),
            client_timeout: ClientTimeout {
                pool_get: Some(POOL_GET_TIMEOUT),
                ..ClientTimeout::default()
            },
            ..Opts::default()
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

fn invalid_opts() -> Opts {
    Opts {
        host: String::new(),
        user: "u".into(),
        client_timeout: ClientTimeout {
            pool_get: None,
            ..ClientTimeout::default()
        },
        ..Opts::default()
    }
}

fn assert_retried_until_deadline<T>(result: Result<T, Error>, elapsed: Duration, attempts: usize) {
    assert_timed_out(result, elapsed, POOL_GET_TIMEOUT);
    assert!(
        attempts >= MIN_CONNECT_ATTEMPTS,
        "only {attempts} connect attempts"
    );
}

fn assert_failed_immediately<T>(result: Result<T, Error>, elapsed: Duration) {
    let error = result.err();
    assert!(
        matches!(&error, Some(Error::InvalidOpts(_))),
        "expected Error::InvalidOpts, got {error:?}"
    );
    assert!(
        elapsed < PERMANENT_ERROR_BOUND,
        "permanent error was retried: {elapsed:?}"
    );
}

#[tokio::test]
async fn tokio_pool_get_retries_until_deadline() -> TestResult {
    let server = ClosingServer::spawn()?;
    let pool = Arc::new(zero_postgres::tokio::Pool::new(server.opts())?);
    let started = Instant::now();
    let result = pool.get().await;
    assert_retried_until_deadline(result, started.elapsed(), server.accepted());
    Ok(())
}

#[compio::test]
async fn compio_pool_get_retries_until_deadline() -> TestResult {
    let server = ClosingServer::spawn()?;
    let pool = zero_postgres::compio::Pool::new(server.opts())?;
    let started = Instant::now();
    let result = pool.get().await;
    assert_retried_until_deadline(result, started.elapsed(), server.accepted());
    Ok(())
}

#[cfg(feature = "sync")]
#[test]
fn sync_pool_get_retries_until_deadline() -> TestResult {
    let server = ClosingServer::spawn()?;
    let pool = Arc::new(zero_postgres::sync::Pool::new(server.opts())?);
    let started = Instant::now();
    let result = pool.get();
    assert_retried_until_deadline(result, started.elapsed(), server.accepted());
    Ok(())
}

#[tokio::test]
async fn tokio_pool_get_does_not_retry_invalid_opts() -> TestResult {
    let pool = Arc::new(zero_postgres::tokio::Pool::new(invalid_opts())?);
    let started = Instant::now();
    let result = pool.get().await;
    assert_failed_immediately(result, started.elapsed());
    Ok(())
}

#[compio::test]
async fn compio_pool_get_does_not_retry_invalid_opts() -> TestResult {
    let pool = zero_postgres::compio::Pool::new(invalid_opts())?;
    let started = Instant::now();
    let result = pool.get().await;
    assert_failed_immediately(result, started.elapsed());
    Ok(())
}

#[tokio::test]
async fn tokio_pool_get_times_out_waiting_for_permit() -> TestResult {
    let server = FakeServer::unresponsive_after_startup()?;
    let mut opts = server.opts();
    opts.pool_max_concurrency = Some(1);
    opts.client_timeout.pool_get = Some(TIMEOUT);
    let pool = Arc::new(zero_postgres::tokio::Pool::new(opts)?);
    let held = pool.get().await?;
    let started = Instant::now();
    let result = pool.get().await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    drop(held);
    Ok(())
}

#[compio::test]
async fn compio_pool_get_times_out_waiting_for_permit() -> TestResult {
    let server = FakeServer::unresponsive_after_startup()?;
    let mut opts = server.opts();
    opts.pool_max_concurrency = Some(1);
    opts.client_timeout.pool_get = Some(TIMEOUT);
    let pool = zero_postgres::compio::Pool::new(opts)?;
    let held = pool.get().await?;
    let started = Instant::now();
    let result = pool.get().await;
    assert_timed_out(result, started.elapsed(), TIMEOUT);
    drop(held);
    Ok(())
}

// ─── Pool Get Under Server Connection Limit ───────────────────────────────────

const REFUSED_ATTEMPTS_BEFORE_CHECK_IN: usize = 2;
const REFUSED_ATTEMPT_POLL_INTERVAL: Duration = Duration::from_millis(10);

struct SingleConnectionServer {
    port: u16,
    refused: Arc<AtomicUsize>,
}

impl SingleConnectionServer {
    fn spawn() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let refused = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&refused);
        thread::spawn(move || -> std::io::Result<()> {
            let (mut served, _) = listener.accept()?;
            thread::spawn(move || -> std::io::Result<()> {
                read_startup(&mut served)?;
                write_ready(&mut served)?;
                answer_queries(served, Duration::ZERO)
            });
            for stream in listener.incoming() {
                drop(stream);
                counter.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        });
        Ok(Self { port, refused })
    }

    fn opts(&self) -> Opts {
        Opts {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "u".into(),
            client_timeout: ClientTimeout {
                pool_get: Some(UPPER_BOUND),
                ..ClientTimeout::default()
            },
            ..Opts::default()
        }
    }

    fn refused_enough(&self) -> bool {
        self.refused.load(Ordering::SeqCst) >= REFUSED_ATTEMPTS_BEFORE_CHECK_IN
    }
}

#[tokio::test]
async fn tokio_pool_get_reuses_conn_returned_while_retrying() -> TestResult {
    let server = SingleConnectionServer::spawn()?;
    let pool = Arc::new(zero_postgres::tokio::Pool::new(server.opts())?);
    let held = pool.get().await?;
    let return_held = async {
        while !server.refused_enough() {
            tokio::time::sleep(REFUSED_ATTEMPT_POLL_INTERVAL).await;
        }
        drop(held);
    };
    let (reused, ()) = tokio::join!(pool.get(), return_held);
    reused?;
    Ok(())
}

#[compio::test]
async fn compio_pool_get_reuses_conn_returned_while_retrying() -> TestResult {
    let server = SingleConnectionServer::spawn()?;
    let pool = zero_postgres::compio::Pool::new(server.opts())?;
    let held = pool.get().await?;
    let return_held = async {
        while !server.refused_enough() {
            compio::time::sleep(REFUSED_ATTEMPT_POLL_INTERVAL).await;
        }
        drop(held);
    };
    let (reused, ()) = tokio::join!(pool.get(), return_held);
    reused?;
    Ok(())
}

#[cfg(feature = "sync")]
#[test]
fn sync_pool_get_reuses_conn_returned_while_retrying() -> TestResult {
    let server = SingleConnectionServer::spawn()?;
    let pool = Arc::new(zero_postgres::sync::Pool::new(server.opts())?);
    let held = pool.get()?;
    thread::scope(|scope| {
        scope.spawn(|| {
            while !server.refused_enough() {
                thread::sleep(REFUSED_ATTEMPT_POLL_INTERVAL);
            }
            drop(held);
        });
        pool.get().map(drop)
    })?;
    Ok(())
}

// ─── URL Parsing ──────────────────────────────────────────────────────────────

#[test]
fn url_parses_timeout_options() -> TestResult {
    let opts = Opts::try_from(
        "postgres://u@localhost/db?client_timeout.async_startup=2.5&client_timeout.async_query=0&client_timeout.tcp_connect_ms=1500&client_timeout.socket_read_ms=0&client_timeout.socket_write_ms=20&client_timeout.pool_get=0.5&client_timeout.tcp_keepalive_idle_secs=30&client_timeout.tcp_keepalive_interval_secs=5&client_timeout.tcp_keepalive_count=3",
    )?;
    assert_eq!(
        opts.client_timeout.async_startup,
        Some(Duration::from_millis(2500))
    );
    assert_eq!(opts.client_timeout.async_query, None);
    assert_eq!(opts.client_timeout.tcp_connect_ms, Some(1500));
    assert_eq!(opts.client_timeout.socket_read_ms, Some(0));
    assert_eq!(opts.client_timeout.socket_write_ms, Some(20));
    assert_eq!(
        opts.client_timeout.pool_get,
        Some(Duration::from_millis(500))
    );
    assert_eq!(opts.client_timeout.tcp_keepalive_idle_secs, 30);
    assert_eq!(opts.client_timeout.tcp_keepalive_interval_secs, 5);
    assert_eq!(opts.client_timeout.tcp_keepalive_count, 3);
    Ok(())
}

fn assert_default_timeouts(opts: &Opts) {
    assert_eq!(
        opts.client_timeout.async_startup,
        Some(Duration::from_secs(5))
    );
    assert_eq!(
        opts.client_timeout.async_query,
        Some(Duration::from_secs(5))
    );
    assert_eq!(opts.client_timeout.tcp_connect_ms, None);
    assert_eq!(opts.client_timeout.socket_read_ms, None);
    assert_eq!(opts.client_timeout.socket_write_ms, None);
    assert_eq!(opts.client_timeout.pool_get, Some(Duration::from_secs(30)));
    assert_eq!(opts.client_timeout.tcp_keepalive_idle_secs, 1);
    assert_eq!(opts.client_timeout.tcp_keepalive_interval_secs, 1);
    assert_eq!(opts.client_timeout.tcp_keepalive_count, 5);
}

#[test]
fn default_timeout_options() -> TestResult {
    assert_default_timeouts(&Opts::default());
    let client_timeout = ClientTimeout::default();
    assert_eq!(client_timeout.async_startup, Some(Duration::from_secs(5)));
    assert_eq!(client_timeout.async_query, Some(Duration::from_secs(5)));
    assert_eq!(client_timeout.pool_get, Some(Duration::from_secs(30)));
    assert_eq!(client_timeout.tcp_keepalive_idle_secs, 1);
    assert_eq!(client_timeout.tcp_keepalive_interval_secs, 1);
    assert_eq!(client_timeout.tcp_keepalive_count, 5);
    assert_default_timeouts(&Opts::try_from("postgres://u@localhost/db")?);
    Ok(())
}

#[test]
fn url_last_timeout_option_wins() -> TestResult {
    let opts = Opts::try_from(
        "postgres://u@localhost/db?client_timeout.async_startup=1&client_timeout.async_startup=0&client_timeout.async_query=0&client_timeout.async_query=0.25&client_timeout.pool_get=1&client_timeout.pool_get=0",
    )?;
    assert_eq!(opts.client_timeout.async_startup, None);
    assert_eq!(
        opts.client_timeout.async_query,
        Some(Duration::from_millis(250))
    );
    assert_eq!(opts.client_timeout.pool_get, None);
    Ok(())
}

#[test]
fn url_rejects_invalid_timeout_options() {
    for query in [
        "client_timeout.async_startup=abc",
        "client_timeout.async_startup=",
        "client_timeout.async_startup=-1",
        "client_timeout.async_query=NaN",
        "client_timeout.async_query=inf",
        "client_timeout.tcp_connect_ms=abc",
        "client_timeout.socket_read_ms=1.5",
        "client_timeout.socket_write_ms=-1",
        "client_timeout.socket_write_ms=4294967296",
        "client_timeout.pool_get=abc",
        "client_timeout.pool_get=-1",
        "client_timeout.tcp_keepalive_idle_secs=0",
        "client_timeout.tcp_keepalive_interval_secs=0",
        "client_timeout.tcp_keepalive_idle_secs=1.5",
        "client_timeout.tcp_keepalive_interval_secs=1.5",
        "client_timeout.tcp_keepalive_count=0",
        "client_timeout.tcp_keepalive_count=-1",
        "client_timeout.tcp_keepalive_count=4294967296",
        "client_timeout.tcp_keepalive_count=1.5",
    ] {
        let result = Opts::try_from(format!("postgres://u@localhost/db?{query}").as_str());
        assert!(
            matches!(result, Err(Error::InvalidOpts(_))),
            "{query} gave {:?}",
            result.map(|opts| opts.client_timeout)
        );
    }
}
