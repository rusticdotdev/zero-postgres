#![cfg(all(feature = "sync", feature = "tokio", feature = "compio"))]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use zero_postgres::protocol::types::{FormatCode, TransactionStatus};
use zero_postgres::{AsyncMessage, Error, Opts, ServerError};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const UPPER_BOUND: Duration = Duration::from_secs(5);
const SSL_REQUEST_CODE: u32 = 80_877_103;
const BACKEND_PID: u32 = 4_321;
const NOTIFYING_PID: u32 = 8_765;
const INT4_OID: u32 = 23;
const INT4_SIZE: i16 = 4;
const LONGEST_NOTIFY_PAYLOAD: usize = 7_999;
const LONGER_THAN_READ_BUFFER: usize = 20_000;
const NOTICE_FIELD_CODES: &[u8] = b"SVCMDHPpqWstcdnFLR";

// ─── Backend Messages ────────────────────────────────────────────────────────

#[derive(Default)]
struct BackendMessages {
    bytes: Vec<u8>,
}

impl BackendMessages {
    fn message(&mut self, type_byte: u8, payload: &[u8]) -> &mut Self {
        let length = u32::try_from(payload.len() + 4).expect("message length fits in Int32");
        self.bytes.push(type_byte);
        self.bytes.extend_from_slice(&length.to_be_bytes());
        self.bytes.extend_from_slice(payload);
        self
    }

    fn authentication_ok(&mut self) -> &mut Self {
        self.message(b'R', &0u32.to_be_bytes())
    }

    fn backend_key_data(&mut self) -> &mut Self {
        let mut payload = BACKEND_PID.to_be_bytes().to_vec();
        payload.extend_from_slice(&[1, 2, 3, 4]);
        self.message(b'K', &payload)
    }

    fn ready_for_query(&mut self, status: TransactionStatus) -> &mut Self {
        self.message(b'Z', &[status as u8])
    }

    fn fields(&mut self, type_byte: u8, fields: &[(u8, String)]) -> &mut Self {
        let mut payload = Vec::new();
        for (code, value) in fields {
            payload.push(*code);
            payload.extend_from_slice(value.as_bytes());
            payload.push(0);
        }
        payload.push(0);
        self.message(type_byte, &payload)
    }

    fn parse_complete(&mut self) -> &mut Self {
        self.message(b'1', &[])
    }

    fn bind_complete(&mut self) -> &mut Self {
        self.message(b'2', &[])
    }

    fn row_description(&mut self, format: FormatCode) -> &mut Self {
        let mut payload = 1u16.to_be_bytes().to_vec();
        payload.extend_from_slice(b"value\0");
        payload.extend_from_slice(&0u32.to_be_bytes());
        payload.extend_from_slice(&0i16.to_be_bytes());
        payload.extend_from_slice(&INT4_OID.to_be_bytes());
        payload.extend_from_slice(&INT4_SIZE.to_be_bytes());
        payload.extend_from_slice(&(-1i32).to_be_bytes());
        payload.extend_from_slice(&(format as u16).to_be_bytes());
        self.message(b'T', &payload)
    }

    fn data_row(&mut self, format: FormatCode, value: i32) -> &mut Self {
        let column = match format {
            FormatCode::Text => value.to_string().into_bytes(),
            FormatCode::Binary => value.to_be_bytes().to_vec(),
        };
        let length = u32::try_from(column.len()).expect("column length fits in Int32");
        let mut payload = 1u16.to_be_bytes().to_vec();
        payload.extend_from_slice(&length.to_be_bytes());
        payload.extend_from_slice(&column);
        self.message(b'D', &payload)
    }

    fn command_complete(&mut self, tag: &str) -> &mut Self {
        self.message(b'C', format!("{tag}\0").as_bytes())
    }

    fn event(&mut self, event: &Event) -> &mut Self {
        match event {
            Event::Notice { fields } => self.fields(b'N', fields),
            Event::Notification {
                pid,
                channel,
                payload: notify_payload,
            } => {
                let mut payload = pid.to_be_bytes().to_vec();
                payload.extend_from_slice(format!("{channel}\0{notify_payload}\0").as_bytes());
                self.message(b'A', &payload)
            }
            Event::ParameterChanged { name, value } => {
                self.message(b'S', format!("{name}\0{value}\0").as_bytes())
            }
            Event::Row(value) => self.data_row(FormatCode::Text, *value),
        }
    }
}

// ─── Events ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Notice {
        fields: Vec<(u8, String)>,
    },
    Notification {
        pid: u32,
        channel: String,
        payload: String,
    },
    ParameterChanged {
        name: String,
        value: String,
    },
    Row(i32),
}

impl Event {
    fn notice(message: impl Into<String>) -> Self {
        Self::Notice {
            fields: vec![
                (b'S', "NOTICE".into()),
                (b'V', "NOTICE".into()),
                (b'C', "00000".into()),
                (b'M', message.into()),
            ],
        }
    }

    fn warning_with_every_field() -> Self {
        Self::Notice {
            fields: NOTICE_FIELD_CODES
                .iter()
                .map(|code| {
                    let value = match code {
                        b'S' => "\u{acbd}\u{ace0}".into(),
                        b'V' => "WARNING".into(),
                        b'C' => "01000".into(),
                        b'P' | b'p' | b'L' => "17".into(),
                        _ => format!("field {} \u{d55c}\n", char::from(*code)),
                    };
                    (*code, value)
                })
                .collect(),
        }
    }

    fn notification(payload: impl Into<String>) -> Self {
        Self::Notification {
            pid: NOTIFYING_PID,
            channel: "jobs".into(),
            payload: payload.into(),
        }
    }

    fn parameter_changed(name: &str, value: &str) -> Self {
        Self::ParameterChanged {
            name: name.into(),
            value: value.into(),
        }
    }

    fn one_of_each_type() -> [Self; 3] {
        [
            Self::notice("split notice"),
            Self::notification("split payload"),
            Self::parameter_changed("application_name", "split"),
        ]
    }

    fn mixed() -> Vec<Self> {
        vec![
            Self::notice("first"),
            Self::notification("created"),
            Self::parameter_changed("application_name", "before"),
            Self::warning_with_every_field(),
            Self::notification(""),
            Self::notification("x".repeat(LONGEST_NOTIFY_PAYLOAD)),
            Self::parameter_changed("extension.setting", ""),
            Self::notice("y".repeat(LONGER_THAN_READ_BUFFER)),
            Self::notice(""),
            Self::parameter_changed("application_name", "after"),
        ]
    }

    fn unread_before_close() -> [Vec<u8>; 4] {
        let notice = Self::notice("unread");
        let encoded = notice.encode();
        [
            encoded.clone(),
            Self::mixed().iter().flat_map(Self::encode).collect(),
            encoded[..3].to_vec(),
            encoded[..encoded.len() / 2].to_vec(),
        ]
    }

    fn encode(&self) -> Vec<u8> {
        let mut messages = BackendMessages::default();
        messages.event(self);
        messages.bytes
    }
}

impl From<&ServerError> for Event {
    fn from(notice: &ServerError) -> Self {
        Self::Notice {
            fields: NOTICE_FIELD_CODES
                .iter()
                .filter_map(|code| {
                    let value = match code {
                        b'S' => Some(notice.severity_localized()),
                        b'C' => Some(notice.sqlstate_code()),
                        b'M' => Some(notice.message()),
                        _ => notice.get(*code),
                    };
                    value.map(|value| (*code, value.to_string()))
                })
                .collect(),
        }
    }
}

impl From<&AsyncMessage> for Event {
    fn from(async_message: &AsyncMessage) -> Self {
        match async_message {
            AsyncMessage::Notice(notice) => Self::from(notice),
            AsyncMessage::Notification {
                pid,
                channel,
                payload,
            } => Self::Notification {
                pid: *pid,
                channel: channel.clone(),
                payload: payload.clone(),
            },
            AsyncMessage::ParameterChanged { name, value } => Self::parameter_changed(name, value),
        }
    }
}

#[derive(Clone, Default)]
struct EventLog {
    shared: Arc<(Mutex<Vec<Event>>, Condvar)>,
}

impl EventLog {
    fn push(&self, event: Event) {
        let (events, delivered) = &*self.shared;
        events.lock().expect("event log lock").push(event);
        delivered.notify_all();
    }

    fn take(&self) -> Vec<Event> {
        let (events, _) = &*self.shared;
        std::mem::take(&mut *events.lock().expect("event log lock"))
    }

    fn snapshot(&self) -> Vec<Event> {
        let (events, _) = &*self.shared;
        events.lock().expect("event log lock").clone()
    }

    fn wait_for_length(&self, length: usize) -> std::io::Result<()> {
        let (events, delivered) = &*self.shared;
        let (events, timeout) = delivered
            .wait_timeout_while(
                events.lock().expect("event log lock"),
                UPPER_BOUND,
                |events| events.len() < length,
            )
            .expect("event log lock");
        match timeout.timed_out() {
            true => Err(std::io::Error::other(format!(
                "the client delivered {} of {length} events",
                events.len()
            ))),
            false => Ok(()),
        }
    }

    fn async_message_recorder(&self) -> impl FnMut(&AsyncMessage) + Send + use<> {
        let events = self.clone();
        move |async_message: &AsyncMessage| events.push(Event::from(async_message))
    }

    fn row_recorder(&self) -> impl FnMut((i32,)) -> Result<(), Error> + use<> {
        let events = self.clone();
        move |(value,)| {
            events.push(Event::Row(value));
            Ok(())
        }
    }
}

// ─── Fake Server ─────────────────────────────────────────────────────────────

enum Step {
    Write(Vec<u8>),
    ReadMessageTypes(&'static [u8]),
    ReadQuery(&'static str),
    ReadTerminate,
    WaitForDelivery(usize),
    Confirm(Sender<()>),
}

struct ClientSocket {
    stream: TcpStream,
    events: EventLog,
}

impl ClientSocket {
    fn accept(listener: &TcpListener, events: EventLog) -> std::io::Result<Self> {
        let (stream, _) = listener.accept()?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(UPPER_BOUND))?;
        stream.set_write_timeout(Some(UPPER_BOUND))?;
        Ok(Self { stream, events })
    }

    fn read_untyped_packet(&mut self) -> std::io::Result<Vec<u8>> {
        let mut length = [0u8; 4];
        self.stream.read_exact(&mut length)?;
        let mut body = vec![0u8; (u32::from_be_bytes(length) as usize).saturating_sub(4)];
        self.stream.read_exact(&mut body)?;
        Ok(body)
    }

    fn read_startup(&mut self) -> std::io::Result<()> {
        let packet = self.read_untyped_packet()?;
        if packet.as_slice() == SSL_REQUEST_CODE.to_be_bytes() {
            self.stream.write_all(b"N")?;
            self.read_untyped_packet()?;
        }
        Ok(())
    }

    fn read_message(&mut self, expected_type: u8) -> std::io::Result<Vec<u8>> {
        let mut type_byte = [0u8; 1];
        self.stream.read_exact(&mut type_byte)?;
        let body = self.read_untyped_packet()?;
        match type_byte[0] == expected_type {
            true => Ok(body),
            false => Err(std::io::Error::other(format!(
                "expected a '{}' message, got '{}'",
                char::from(expected_type),
                char::from(type_byte[0])
            ))),
        }
    }

    fn run_step(&mut self, step: Step) -> std::io::Result<()> {
        match step {
            Step::Write(bytes) => self.stream.write_all(&bytes),
            Step::ReadMessageTypes(types) => {
                for expected_type in types {
                    self.read_message(*expected_type)?;
                }
                Ok(())
            }
            Step::ReadQuery(sql) => {
                let body = self.read_message(b'Q')?;
                match body == format!("{sql}\0").as_bytes() {
                    true => Ok(()),
                    false => Err(std::io::Error::other(format!(
                        "expected the query {sql:?}, got {:?}",
                        String::from_utf8_lossy(&body)
                    ))),
                }
            }
            Step::ReadTerminate => match self.read_message(b'X') {
                Err(error) if cfg!(windows) && error.kind() == ErrorKind::ConnectionReset => Ok(()),
                result => result.map(drop),
            },
            Step::WaitForDelivery(length) => self.events.wait_for_length(length),
            Step::Confirm(confirmation) => confirmation
                .send(())
                .map_err(|error| std::io::Error::other(error.to_string())),
        }
    }

    fn run_steps(&mut self, steps: &Receiver<Step>) -> std::io::Result<()> {
        loop {
            match steps.recv_timeout(UPPER_BOUND) {
                Ok(step) => self.run_step(step)?,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {
                    return Err(std::io::Error::other(
                        "the client did not return although every step was finished",
                    ));
                }
            }
        }
    }
}

struct FakeServer {
    port: u16,
    events: EventLog,
    expected: Vec<Event>,
    unsent: BackendMessages,
    steps: Sender<Step>,
    handle: JoinHandle<std::io::Result<()>>,
}

impl FakeServer {
    fn listen() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let events = EventLog::default();
        let (steps, received_steps) = mpsc::channel();
        let socket_events = events.clone();
        let handle = thread::spawn(move || {
            let mut socket = ClientSocket::accept(&listener, socket_events)?;
            let result = socket
                .read_startup()
                .and_then(|()| socket.run_steps(&received_steps));
            if let Err(error) = &result {
                eprintln!("fake server stopped: {error}");
            }
            result
        });
        Ok(Self {
            port,
            events,
            expected: Vec::new(),
            unsent: BackendMessages::default(),
            steps,
            handle,
        })
    }

    fn accept_startup() -> std::io::Result<Self> {
        let mut server = Self::listen()?;
        server
            .unsent
            .authentication_ok()
            .event(&Event::parameter_changed("server_version", "19.0"))
            .backend_key_data()
            .ready_for_query(TransactionStatus::Idle);
        server.send();
        Ok(server)
    }

    fn accept_startup_with_notices() -> std::io::Result<Self> {
        let mut server = Self::listen()?;
        server
            .unsent
            .authentication_ok()
            .event(&Event::notice("before ParameterStatus"))
            .event(&Event::parameter_changed("server_version", "19.0"))
            .event(&Event::warning_with_every_field())
            .event(&Event::parameter_changed("extension.setting", "on"))
            .event(&Event::notice("before BackendKeyData"))
            .backend_key_data()
            .event(&Event::notice("after BackendKeyData"))
            .event(&Event::parameter_changed("application_name", "startup"))
            .event(&Event::notice("before ReadyForQuery"))
            .ready_for_query(TransactionStatus::Idle);
        server.write_events([
            Event::notice("after ReadyForQuery"),
            Event::notification("after ReadyForQuery"),
        ]);
        server.send();
        Ok(server)
    }

    fn opts(&self) -> Opts {
        let mut opts = Opts {
            host: "127.0.0.1".into(),
            port: self.port,
            user: "u".into(),
            ..Opts::default()
        };
        opts.client_timeout.async_startup = Some(UPPER_BOUND);
        opts.client_timeout.async_query = Some(UPPER_BOUND);
        opts
    }

    fn add_step(&self, step: Step) {
        self.steps.send(step).expect("fake server stopped early");
    }

    fn send(&mut self) {
        let messages = std::mem::take(&mut self.unsent);
        self.add_step(Step::Write(messages.bytes));
    }

    fn wait_until_written(&mut self) -> TestResult {
        self.send();
        let (confirmation, confirmed) = mpsc::channel();
        self.add_step(Step::Confirm(confirmation));
        confirmed.recv_timeout(UPPER_BOUND)?;
        Ok(())
    }

    fn wait_for_delivery(&mut self) {
        self.send();
        self.add_step(Step::WaitForDelivery(self.expected.len()));
    }

    fn read_message_types(&self, types: &'static [u8]) {
        self.add_step(Step::ReadMessageTypes(types));
    }

    fn read_terminate(&self) {
        self.add_step(Step::ReadTerminate);
    }

    fn read_query(&self, sql: &'static str) {
        self.add_step(Step::ReadQuery(sql));
    }

    fn write_events(&mut self, events: impl IntoIterator<Item = Event>) {
        for event in events {
            self.unsent.event(&event);
            self.expected.push(event);
        }
    }

    fn write_events_while_client_is_idle(
        &mut self,
        events: impl IntoIterator<Item = Event>,
    ) -> TestResult {
        let delivered = self.events.snapshot();
        self.write_events(events);
        self.wait_until_written()?;
        assert_eq!(self.events.snapshot(), delivered);
        Ok(())
    }

    fn write_event_start(&mut self, event: &Event, cut: usize) {
        self.write_events([Event::notice("precedes the split message")]);
        self.unsent.bytes.extend_from_slice(&event.encode()[..cut]);
    }

    fn write_event_end(&mut self, event: &Event, cut: usize) {
        self.wait_for_delivery();
        self.unsent.bytes.extend_from_slice(&event.encode()[cut..]);
        self.expected.push(event.clone());
        self.wait_for_delivery();
    }

    fn write_select_response(&mut self) {
        self.unsent.row_description(FormatCode::Text);
        self.write_events([Event::Row(1)]);
        self.unsent
            .command_complete("SELECT 1")
            .ready_for_query(TransactionStatus::Idle);
        self.send();
    }

    fn answer_select(&mut self) {
        self.read_query("SELECT 1");
        self.write_select_response();
    }

    fn write_select_response_with_split_events(&mut self, event: &Event, cut: usize) {
        self.write_event_end(event, cut);
        self.unsent.row_description(FormatCode::Text);
        self.write_event_start(event, cut);
        self.write_event_end(event, cut);
        self.write_events([Event::Row(1)]);
        self.unsent
            .command_complete("SELECT 1")
            .ready_for_query(TransactionStatus::Idle);
        self.send();
    }

    fn write_statement_response(&mut self, value: i32) {
        self.unsent
            .parse_complete()
            .bind_complete()
            .row_description(FormatCode::Binary)
            .data_row(FormatCode::Binary, value)
            .command_complete("SELECT 1");
    }

    fn assert_delivered(&mut self) {
        assert_eq!(self.events.take(), std::mem::take(&mut self.expected));
    }

    fn join(self) -> TestResult {
        let Self { steps, handle, .. } = self;
        drop(steps);
        handle
            .join()
            .map_err(|_panic| "fake server thread panicked")??;
        Ok(())
    }
}

// ─── Startup ─────────────────────────────────────────────────────────────────

#[test]
fn sync_startup_with_notices() -> TestResult {
    let mut server = FakeServer::accept_startup_with_notices()?;
    let mut conn = zero_postgres::sync::Conn::new(server.opts())?;
    assert_eq!(conn.backend_key().unwrap().process_id(), BACKEND_PID);
    assert_eq!(conn.server_params().server_version.as_deref(), Some("19.0"));
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("startup")
    );
    assert_eq!(
        conn.server_params().unknowns,
        [("extension.setting".into(), "on".into())]
    );
    conn.set_async_message_handler(server.events.async_message_recorder());
    for _ in 0..2 {
        server.answer_select();
        conn.query_foreach("SELECT 1", server.events.row_recorder())?;
        server.assert_delivered();
    }
    server.read_message_types(b"X");
    conn.close()?;
    server.join()
}

#[tokio::test]
async fn tokio_startup_with_notices() -> TestResult {
    let mut server = FakeServer::accept_startup_with_notices()?;
    let mut conn = zero_postgres::tokio::Conn::new(server.opts()).await?;
    assert_eq!(conn.backend_key().unwrap().process_id(), BACKEND_PID);
    assert_eq!(conn.server_params().server_version.as_deref(), Some("19.0"));
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("startup")
    );
    assert_eq!(
        conn.server_params().unknowns,
        [("extension.setting".into(), "on".into())]
    );
    conn.set_async_message_handler(server.events.async_message_recorder());
    for _ in 0..2 {
        server.answer_select();
        conn.query_foreach("SELECT 1", server.events.row_recorder())
            .await?;
        server.assert_delivered();
    }
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

#[compio::test]
async fn compio_startup_with_notices() -> TestResult {
    let mut server = FakeServer::accept_startup_with_notices()?;
    let mut conn = zero_postgres::compio::Conn::new(server.opts()).await?;
    assert_eq!(conn.backend_key().unwrap().process_id(), BACKEND_PID);
    assert_eq!(conn.server_params().server_version.as_deref(), Some("19.0"));
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("startup")
    );
    assert_eq!(
        conn.server_params().unknowns,
        [("extension.setting".into(), "on".into())]
    );
    conn.set_async_message_handler(server.events.async_message_recorder());
    for _ in 0..2 {
        server.answer_select();
        conn.query_foreach("SELECT 1", server.events.row_recorder())
            .await?;
        server.assert_delivered();
    }
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

// ─── Queued Before a Query ───────────────────────────────────────────────────

#[test]
fn sync_events_queued_before_a_query() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::sync::Conn::new(server.opts())?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    server.write_events_while_client_is_idle(Event::mixed())?;
    server.read_query("SELECT 1");
    server.wait_for_delivery();
    server.write_select_response();
    conn.query_foreach("SELECT 1", server.events.row_recorder())?;
    server.assert_delivered();
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("after")
    );

    server.write_events_while_client_is_idle(Event::mixed())?;
    server.read_message_types(b"PBDES");
    server.wait_for_delivery();
    server.write_statement_response(2);
    server.unsent.ready_for_query(TransactionStatus::Idle);
    server.send();
    let row: Option<(i32,)> = conn.exec_first("SELECT 2", ())?;
    assert_eq!(row, Some((2,)));
    server.assert_delivered();

    conn.clear_async_message_handler();
    server
        .unsent
        .event(&Event::notice("no handler"))
        .event(&Event::parameter_changed("application_name", "no handler"));
    server.wait_until_written()?;
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())?;
    server.assert_delivered();
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("no handler")
    );

    conn.set_async_message_handler(server.events.async_message_recorder());
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close()?;
    server.join()
}

#[tokio::test]
async fn tokio_events_queued_before_a_query() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::tokio::Conn::new(server.opts()).await?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    server.write_events_while_client_is_idle(Event::mixed())?;
    server.read_query("SELECT 1");
    server.wait_for_delivery();
    server.write_select_response();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("after")
    );

    server.write_events_while_client_is_idle(Event::mixed())?;
    server.read_message_types(b"PBDES");
    server.wait_for_delivery();
    server.write_statement_response(2);
    server.unsent.ready_for_query(TransactionStatus::Idle);
    server.send();
    let row: Option<(i32,)> = conn.exec_first("SELECT 2", ()).await?;
    assert_eq!(row, Some((2,)));
    server.assert_delivered();

    conn.clear_async_message_handler();
    server
        .unsent
        .event(&Event::notice("no handler"))
        .event(&Event::parameter_changed("application_name", "no handler"));
    server.wait_until_written()?;
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("no handler")
    );

    conn.set_async_message_handler(server.events.async_message_recorder());
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

#[compio::test]
async fn compio_events_queued_before_a_query() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::compio::Conn::new(server.opts()).await?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    server.write_events_while_client_is_idle(Event::mixed())?;
    server.read_query("SELECT 1");
    server.wait_for_delivery();
    server.write_select_response();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("after")
    );

    server.write_events_while_client_is_idle(Event::mixed())?;
    server.read_message_types(b"PBDES");
    server.wait_for_delivery();
    server.write_statement_response(2);
    server.unsent.ready_for_query(TransactionStatus::Idle);
    server.send();
    let row: Option<(i32,)> = conn.exec_first("SELECT 2", ()).await?;
    assert_eq!(row, Some((2,)));
    server.assert_delivered();

    conn.clear_async_message_handler();
    server
        .unsent
        .event(&Event::notice("no handler"))
        .event(&Event::parameter_changed("application_name", "no handler"));
    server.wait_until_written()?;
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    assert_eq!(
        conn.server_params().application_name.as_deref(),
        Some("no handler")
    );

    conn.set_async_message_handler(server.events.async_message_recorder());
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

// ─── Split Message ───────────────────────────────────────────────────────────

#[test]
fn sync_message_split_across_writes() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::sync::Conn::new(server.opts())?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    for event in Event::one_of_each_type() {
        for cut in 1..event.encode().len() {
            server.write_event_start(&event, cut);
            server.wait_until_written()?;
            server.read_query("SELECT 1");
            server.write_select_response_with_split_events(&event, cut);
            conn.query_foreach("SELECT 1", server.events.row_recorder())?;
            server.assert_delivered();
        }
    }
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close()?;
    server.join()
}

#[tokio::test]
async fn tokio_message_split_across_writes() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::tokio::Conn::new(server.opts()).await?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    for event in Event::one_of_each_type() {
        for cut in 1..event.encode().len() {
            server.write_event_start(&event, cut);
            server.wait_until_written()?;
            server.read_query("SELECT 1");
            server.write_select_response_with_split_events(&event, cut);
            conn.query_foreach("SELECT 1", server.events.row_recorder())
                .await?;
            server.assert_delivered();
        }
    }
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

#[compio::test]
async fn compio_message_split_across_writes() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::compio::Conn::new(server.opts()).await?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    for event in Event::one_of_each_type() {
        for cut in 1..event.encode().len() {
            server.write_event_start(&event, cut);
            server.wait_until_written()?;
            server.read_query("SELECT 1");
            server.write_select_response_with_split_events(&event, cut);
            conn.query_foreach("SELECT 1", server.events.row_recorder())
                .await?;
            server.assert_delivered();
        }
    }
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

// ─── Pipeline ────────────────────────────────────────────────────────────────

#[test]
fn sync_events_between_pipeline_reads() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::sync::Conn::new(server.opts())?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    let rows = conn.pipeline(|pipeline| {
        pipeline.exec("SELECT 1", ())?;
        pipeline.exec("SELECT 2", ())?;
        pipeline.exec("SELECT 3", ())?;
        pipeline.sync();

        server.read_message_types(b"PBDEPBDEPBDES");
        server.write_statement_response(1);
        server.send();
        let first: Option<(i32,)> = pipeline.read_first()?;

        server.write_events_while_client_is_idle(Event::mixed())?;
        server.wait_for_delivery();
        server.write_statement_response(2);
        server.send();
        let second: Option<(i32,)> = pipeline.read_first()?;

        server.write_events_while_client_is_idle([Event::notice("before the last statement")])?;
        server.wait_for_delivery();
        server.write_statement_response(3);
        server.unsent.ready_for_query(TransactionStatus::Idle);
        server.send();
        let third: Option<(i32,)> = pipeline.read_first()?;
        Ok::<_, Box<dyn std::error::Error>>([first, second, third])
    })?;
    assert_eq!(rows, [Some((1,)), Some((2,)), Some((3,))]);
    server.assert_delivered();

    let row = conn.pipeline(|pipeline| {
        pipeline.exec("SELECT 4", ())?;
        pipeline.exec("SELECT 5", ())?;
        pipeline.sync();

        server.read_message_types(b"PBDEPBDES");
        server.write_statement_response(4);
        server.send();
        let row: Option<(i32,)> = pipeline.read_first()?;

        server.write_events_while_client_is_idle([Event::notice("before the unread statement")])?;
        server.write_statement_response(5);
        server.unsent.ready_for_query(TransactionStatus::Idle);
        server.send();
        Ok::<_, Box<dyn std::error::Error>>(row)
    })?;
    assert_eq!(row, Some((4,)));
    server.assert_delivered();
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close()?;
    server.join()
}

#[tokio::test]
async fn tokio_events_between_pipeline_reads() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::tokio::Conn::new(server.opts()).await?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    let rows = conn
        .pipeline(async |pipeline| {
            pipeline.exec("SELECT 1", ())?;
            pipeline.exec("SELECT 2", ())?;
            pipeline.exec("SELECT 3", ())?;
            pipeline.sync();

            server.read_message_types(b"PBDEPBDEPBDES");
            server.write_statement_response(1);
            server.send();
            let first: Option<(i32,)> = pipeline.read_first().await?;

            server.write_events_while_client_is_idle(Event::mixed())?;
            server.wait_for_delivery();
            server.write_statement_response(2);
            server.send();
            let second: Option<(i32,)> = pipeline.read_first().await?;

            server
                .write_events_while_client_is_idle([Event::notice("before the last statement")])?;
            server.wait_for_delivery();
            server.write_statement_response(3);
            server.unsent.ready_for_query(TransactionStatus::Idle);
            server.send();
            let third: Option<(i32,)> = pipeline.read_first().await?;
            Ok::<_, Box<dyn std::error::Error>>([first, second, third])
        })
        .await?;
    assert_eq!(rows, [Some((1,)), Some((2,)), Some((3,))]);
    server.assert_delivered();

    let row = conn
        .pipeline(async |pipeline| {
            pipeline.exec("SELECT 4", ())?;
            pipeline.exec("SELECT 5", ())?;
            pipeline.sync();

            server.read_message_types(b"PBDEPBDES");
            server.write_statement_response(4);
            server.send();
            let row: Option<(i32,)> = pipeline.read_first().await?;

            server.write_events_while_client_is_idle([Event::notice(
                "before the unread statement",
            )])?;
            server.write_statement_response(5);
            server.unsent.ready_for_query(TransactionStatus::Idle);
            server.send();
            Ok::<_, Box<dyn std::error::Error>>(row)
        })
        .await?;
    assert_eq!(row, Some((4,)));
    server.assert_delivered();
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

#[compio::test]
async fn compio_events_between_pipeline_reads() -> TestResult {
    let mut server = FakeServer::accept_startup()?;
    let mut conn = zero_postgres::compio::Conn::new(server.opts()).await?;
    conn.set_async_message_handler(server.events.async_message_recorder());

    let rows = conn
        .pipeline(async |pipeline| {
            pipeline.exec("SELECT 1", ())?;
            pipeline.exec("SELECT 2", ())?;
            pipeline.exec("SELECT 3", ())?;
            pipeline.sync();

            server.read_message_types(b"PBDEPBDEPBDES");
            server.write_statement_response(1);
            server.send();
            let first: Option<(i32,)> = pipeline.read_first().await?;

            server.write_events_while_client_is_idle(Event::mixed())?;
            server.wait_for_delivery();
            server.write_statement_response(2);
            server.send();
            let second: Option<(i32,)> = pipeline.read_first().await?;

            server
                .write_events_while_client_is_idle([Event::notice("before the last statement")])?;
            server.wait_for_delivery();
            server.write_statement_response(3);
            server.unsent.ready_for_query(TransactionStatus::Idle);
            server.send();
            let third: Option<(i32,)> = pipeline.read_first().await?;
            Ok::<_, Box<dyn std::error::Error>>([first, second, third])
        })
        .await?;
    assert_eq!(rows, [Some((1,)), Some((2,)), Some((3,))]);
    server.assert_delivered();

    let row = conn
        .pipeline(async |pipeline| {
            pipeline.exec("SELECT 4", ())?;
            pipeline.exec("SELECT 5", ())?;
            pipeline.sync();

            server.read_message_types(b"PBDEPBDES");
            server.write_statement_response(4);
            server.send();
            let row: Option<(i32,)> = pipeline.read_first().await?;

            server.write_events_while_client_is_idle([Event::notice(
                "before the unread statement",
            )])?;
            server.write_statement_response(5);
            server.unsent.ready_for_query(TransactionStatus::Idle);
            server.send();
            Ok::<_, Box<dyn std::error::Error>>(row)
        })
        .await?;
    assert_eq!(row, Some((4,)));
    server.assert_delivered();
    server.answer_select();
    conn.query_foreach("SELECT 1", server.events.row_recorder())
        .await?;
    server.assert_delivered();
    server.read_message_types(b"X");
    conn.close().await?;
    server.join()
}

// ─── Close ───────────────────────────────────────────────────────────────────

#[test]
fn sync_close_with_unread_events() -> TestResult {
    for unread in Event::unread_before_close() {
        let mut server = FakeServer::accept_startup()?;
        let mut conn = zero_postgres::sync::Conn::new(server.opts())?;
        conn.set_async_message_handler(server.events.async_message_recorder());
        server.answer_select();
        conn.query_foreach("SELECT 1", server.events.row_recorder())?;
        server.assert_delivered();

        server.unsent.bytes.extend_from_slice(&unread);
        server.wait_until_written()?;
        server.read_terminate();
        conn.close()?;
        server.join()?;
    }
    Ok(())
}

#[tokio::test]
async fn tokio_close_with_unread_events() -> TestResult {
    for unread in Event::unread_before_close() {
        let mut server = FakeServer::accept_startup()?;
        let mut conn = zero_postgres::tokio::Conn::new(server.opts()).await?;
        conn.set_async_message_handler(server.events.async_message_recorder());
        server.answer_select();
        conn.query_foreach("SELECT 1", server.events.row_recorder())
            .await?;
        server.assert_delivered();

        server.unsent.bytes.extend_from_slice(&unread);
        server.wait_until_written()?;
        server.read_terminate();
        conn.close().await?;
        server.join()?;
    }
    Ok(())
}

#[compio::test]
async fn compio_close_with_unread_events() -> TestResult {
    for unread in Event::unread_before_close() {
        let mut server = FakeServer::accept_startup()?;
        let mut conn = zero_postgres::compio::Conn::new(server.opts()).await?;
        conn.set_async_message_handler(server.events.async_message_recorder());
        server.answer_select();
        conn.query_foreach("SELECT 1", server.events.row_recorder())
            .await?;
        server.assert_delivered();

        server.unsent.bytes.extend_from_slice(&unread);
        server.wait_until_written()?;
        server.read_terminate();
        conn.close().await?;
        server.join()?;
    }
    Ok(())
}
