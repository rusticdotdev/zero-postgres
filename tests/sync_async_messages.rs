#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::panic::resume_unwind;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use zero_postgres::handler::CollectHandler;
use zero_postgres::protocol::types::{Oid, oid};
use zero_postgres::sync::Conn;
use zero_postgres::{AsyncMessage, Error, Opts, PreparedStatement};

const TIME_LIMIT: TimeLimit = TimeLimit(Duration::from_secs(60));
const DELIVERY_QUERY_LIMIT: usize = 10_000;
const LOGIN_NOTICE_COUNT: i32 = 10_000;
const NOTICES_PER_STATEMENT: i32 = 100;
const NOTICES_PER_ROW: i32 = 10;
const NOTIFICATIONS_PER_TRANSACTION: usize = 10;
const MIXED_OPERATION_ROUNDS: i32 = 100;
const MIXED_OPERATION_ROWS: i32 = 100;
const MIXED_TABLE_OIDS: [Oid; 2] = [oid::INT4, oid::BYTEA];

const CREATE_LOGIN_TRIGGER: &str = "
    CREATE FUNCTION raise_login_notices() RETURNS event_trigger LANGUAGE plpgsql AS $$
    BEGIN
        FOR notice_number IN 1..10000 LOOP
            RAISE NOTICE 'login notice %', notice_number;
        END LOOP;
        PERFORM set_config('async_messages.login_notice_count', '10000', false);
    END $$;
    CREATE EVENT TRIGGER raise_login_notices ON login EXECUTE FUNCTION raise_login_notices()";

const CREATE_RAISE_NOTICES: &str = "
    CREATE FUNCTION pg_temp.raise_notices(statement_number INT, notice_count INT, data BYTEA)
    RETURNS INT LANGUAGE plpgsql AS $$
    BEGIN
        FOR notice_number IN 1..notice_count LOOP
            RAISE NOTICE 'statement % notice %', statement_number, notice_number;
        END LOOP;
        RETURN octet_length(data);
    END $$";

const CREATE_RAISE_NOTICE_AND_EXCEPTION: &str = "
    CREATE FUNCTION pg_temp.raise_notice_and_exception() RETURNS INT LANGUAGE plpgsql AS $$
    BEGIN
        RAISE NOTICE 'before the exception';
        RAISE EXCEPTION 'the exception' USING ERRCODE = 'ZZ001';
    END $$";

const CREATE_NOISY_TABLE: &str = "
    CREATE TEMP TABLE noisy (id INT, data BYTEA);
    CREATE FUNCTION pg_temp.raise_row_notices() RETURNS trigger LANGUAGE plpgsql AS $$
    BEGIN
        FOR notice_number IN 1..10 LOOP
            RAISE NOTICE 'statement % notice %', NEW.id, notice_number;
        END LOOP;
        RETURN NEW;
    END $$;
    CREATE TRIGGER raise_row_notices BEFORE INSERT ON noisy
    FOR EACH ROW EXECUTE FUNCTION pg_temp.raise_row_notices()";

// ─── Time Limit ───────────────────────────────────────────────────────────────

struct TimeLimit(Duration);

impl TimeLimit {
    fn run(
        &self,
        scenario: impl FnOnce() -> Result<(), Error> + Send + 'static,
    ) -> Result<(), Error> {
        let (sender, receiver) = mpsc::channel();
        let running = thread::spawn(move || {
            let _ = sender.send(scenario());
        });
        match receiver.recv_timeout(self.0) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(Error::Timeout),
            Err(RecvTimeoutError::Disconnected) => match running.join() {
                Ok(()) => Err(Error::Timeout),
                Err(panic) => resume_unwind(panic),
            },
        }
    }
}

// ─── Received Messages ────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct ReceivedMessages(Arc<Mutex<Vec<AsyncMessage>>>);

impl ReceivedMessages {
    fn observe(&self, conn: &mut Conn) {
        let received = self.clone();
        conn.set_async_message_handler(move |message: &AsyncMessage| {
            received.0.lock().unwrap().push(message.clone());
        });
    }

    fn notices(&self) -> Vec<String> {
        let messages = self.0.lock().unwrap();
        messages
            .iter()
            .filter_map(|message| match message {
                AsyncMessage::Notice(notice) => Some(notice.message().to_string()),
                AsyncMessage::Notification { .. } | AsyncMessage::ParameterChanged { .. } => None,
            })
            .collect()
    }

    fn notifications(&self) -> Vec<(u32, String, String)> {
        let messages = self.0.lock().unwrap();
        messages
            .iter()
            .filter_map(|message| match message {
                AsyncMessage::Notification {
                    pid,
                    channel,
                    payload,
                } => Some((*pid, channel.clone(), payload.clone())),
                AsyncMessage::Notice(_) | AsyncMessage::ParameterChanged { .. } => None,
            })
            .collect()
    }

    fn notification_count(&self) -> usize {
        let messages = self.0.lock().unwrap();
        messages
            .iter()
            .filter(|message| matches!(message, AsyncMessage::Notification { .. }))
            .count()
    }

    fn changed_parameters(&self) -> Vec<(String, String)> {
        let messages = self.0.lock().unwrap();
        messages
            .iter()
            .filter_map(|message| match message {
                AsyncMessage::ParameterChanged { name, value } => {
                    Some((name.clone(), value.clone()))
                }
                AsyncMessage::Notice(_) | AsyncMessage::Notification { .. } => None,
            })
            .collect()
    }

    fn assert_notices(&self, expected: &[String]) {
        let notices = self.notices();
        assert_eq!(notices.len(), expected.len());
        let first_difference = notices
            .iter()
            .zip(expected)
            .find(|(notice, expected)| notice != expected);
        assert_eq!(first_difference, None);
    }

    fn assert_numbered_notices(&self, statement_count: i32, notices_per_statement: i32) {
        let expected: Vec<String> = (1..=statement_count)
            .flat_map(|statement_number| {
                (1..=notices_per_statement).map(move |notice_number| {
                    format!("statement {statement_number} notice {notice_number}")
                })
            })
            .collect();
        self.assert_notices(&expected);
    }
}

// ─── Connections ──────────────────────────────────────────────────────────────

struct ObservedConnection {
    conn: Conn,
    received: ReceivedMessages,
}

impl ObservedConnection {
    fn opts() -> Result<Opts, Error> {
        let db_url = env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://localhost/postgres".to_string());
        Opts::try_from(db_url.as_str())
    }

    fn connect(opts: Opts) -> Result<Self, Error> {
        let mut conn = Conn::new(opts)?;
        let received = ReceivedMessages::default();
        received.observe(&mut conn);
        Ok(Self { conn, received })
    }

    fn listen(channel: &str) -> Result<Self, Error> {
        let mut listener = Self::connect(Self::opts()?)?;
        listener.conn.query_drop(&format!("LISTEN {channel}"))?;
        Ok(listener)
    }

    fn assert_usable(&mut self) -> Result<(), Error> {
        assert!(!self.conn.is_broken());
        assert!(!self.conn.in_transaction());
        let queried: Vec<(i32,)> = self.conn.query_collect("SELECT 7919")?;
        assert_eq!(queried, [(7919,)]);
        let executed: Vec<(i32,)> = self.conn.exec_collect("SELECT $1::int", (7_i32,))?;
        assert_eq!(executed, [(7,)]);
        Ok(())
    }

    fn run_mixed_operations(
        &mut self,
        statement: &PreparedStatement,
        round: i32,
    ) -> Result<(), Error> {
        let queried: Vec<(i32,)> = self
            .conn
            .query_collect(&format!("SELECT {round} + n FROM generate_series(1, 3) n"))?;
        assert_eq!(queried, [(round + 1,), (round + 2,), (round + 3,)]);

        let large = vec![1_u8; 300_000];
        let executed: Option<(i32, i32)> =
            self.conn.exec_first(statement, (round, large.as_slice()))?;
        assert_eq!(executed, Some((round, 300_000)));

        let data = vec![2_u8; 1_000];
        let rows: Vec<(i32, &[u8])> = (1..=MIXED_OPERATION_ROWS)
            .map(|id| (id, data.as_slice()))
            .collect();
        self.conn
            .exec_batch_drop("INSERT INTO mixed VALUES ($1, $2)", &rows)?;

        let (ids, first, second): (Vec<(i32,)>, _, _) = self.conn.pipeline(|p| {
            p.exec("SELECT id FROM mixed ORDER BY id", ())?;
            p.exec(statement, (round, large.as_slice()))?;
            p.sync();
            p.exec(statement, (-round, data.as_slice()))?;
            p.sync();
            Ok::<_, Error>((
                p.read_collect()?,
                p.read_first::<(i32, i32)>()?,
                p.read_first::<(i32, i32)>()?,
            ))
        })?;
        assert!(
            ids.iter()
                .copied()
                .eq((1..=MIXED_OPERATION_ROWS).map(|id| (id,))),
            "{ids:?}"
        );
        assert_eq!(first, Some((round, 300_000)));
        assert_eq!(second, Some((-round, 1_000)));

        let deleted = self.conn.transaction(|conn, _tx| {
            let deleted = conn.exec_drop("DELETE FROM mixed WHERE id > $1", (0_i32,))?;
            Ok::<_, Error>(deleted)
        })?;
        assert_eq!(deleted, Some(MIXED_OPERATION_ROWS as u64));

        let copied_in = self
            .conn
            .copy_in("COPY mixed FROM STDIN (FORMAT binary)", |copy| {
                rows.iter().try_for_each(|row| copy.push(*row))
            })?;
        assert_eq!(copied_in, MIXED_OPERATION_ROWS as u64);

        let mut ids = Vec::new();
        let copied_out = self.conn.copy_out(
            "COPY (SELECT id, data FROM mixed ORDER BY id) TO STDOUT (FORMAT binary)",
            |copy| {
                copy.set_oids(&MIXED_TABLE_OIDS)?;
                while let Some((id, _)) = copy.read_row::<(i32, &[u8])>()? {
                    ids.push(id);
                }
                Ok::<_, Error>(())
            },
        )?;
        assert_eq!(copied_out, MIXED_OPERATION_ROWS as u64);
        assert!(ids.iter().copied().eq(1..=MIXED_OPERATION_ROWS), "{ids:?}");
        let deleted = self.conn.query_drop("DELETE FROM mixed")?;
        assert_eq!(deleted, Some(MIXED_OPERATION_ROWS as u64));
        Ok(())
    }
}

struct Notifier {
    conn: Conn,
    channel: String,
    padding: String,
    sent: usize,
}

impl Notifier {
    fn connect(channel: &str, padding_length: usize) -> Result<Self, Error> {
        Ok(Self {
            conn: Conn::new(ObservedConnection::opts()?)?,
            channel: channel.to_string(),
            padding: "x".repeat(padding_length),
            sent: 0,
        })
    }

    fn send(&mut self, count: usize) -> Result<(), Error> {
        self.conn.query_drop(&format!(
            "SELECT pg_notify('{}', n || ' ' || repeat('x', {})) \
             FROM generate_series({}, {}) n",
            self.channel,
            self.padding.len(),
            self.sent + 1,
            self.sent + count,
        ))?;
        self.sent += count;
        Ok(())
    }

    fn wait_until_server_blocks_on_write_to(
        &mut self,
        listener: &ObservedConnection,
    ) -> Result<(), Error> {
        let query = format!(
            "SELECT 1 FROM pg_stat_activity WHERE pid = {} AND wait_event = 'ClientWrite'",
            listener.conn.backend_key().unwrap().process_id()
        );
        while self.conn.query_first::<(i32,)>(&query)?.is_none() {}
        Ok(())
    }

    fn assert_all_received_by(&self, listener: &mut ObservedConnection) -> Result<(), Error> {
        for _ in 0..DELIVERY_QUERY_LIMIT {
            match listener.received.notification_count() < self.sent {
                true => listener.conn.query_drop("SELECT 1")?,
                false => break,
            };
        }
        listener.assert_usable()?;
        assert_eq!(listener.received.notification_count(), self.sent);
        let notifications = listener.received.notifications();
        let first_difference = notifications.into_iter().zip(1..).find(
            |((pid, channel, payload), number): &(_, usize)| {
                *pid != self.conn.backend_key().unwrap().process_id()
                    || *channel != self.channel
                    || *payload != format!("{number} {}", self.padding)
            },
        );
        assert_eq!(first_difference, None);
        Ok(())
    }

    fn send_until_stopped(mut self) -> SendingNotifier {
        let (stop, stopped) = mpsc::channel();
        let sending = thread::spawn(move || {
            while stopped.try_recv() == Err(TryRecvError::Empty) {
                self.send(NOTIFICATIONS_PER_TRANSACTION)?;
            }
            Ok(self)
        });
        SendingNotifier { stop, sending }
    }
}

struct SendingNotifier {
    stop: mpsc::Sender<()>,
    sending: JoinHandle<Result<Notifier, Error>>,
}

impl SendingNotifier {
    fn stop(self) -> Result<Notifier, Error> {
        drop(self.stop);
        match self.sending.join() {
            Ok(result) => result,
            Err(panic) => resume_unwind(panic),
        }
    }
}

// ─── Startup ──────────────────────────────────────────────────────────────────

struct StartupNoticeDatabase {
    name: &'static str,
    administrator: Conn,
    login_notice_count: Option<i32>,
}

impl StartupNoticeDatabase {
    fn create(name: &'static str) -> Result<Self, Error> {
        let mut administrator = Conn::new(ObservedConnection::opts()?)?;
        administrator.query_drop(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))?;
        administrator.query_drop(&format!("CREATE DATABASE {name} TEMPLATE template0"))?;
        administrator.query_drop(&format!(
            "ALTER DATABASE {name} SET default_text_search_config = 'nosuch_config'"
        ))?;
        let supports_login_trigger: Option<(bool,)> = administrator
            .query_first("SELECT current_setting('server_version_num')::int >= 170000")?;
        let mut database = Self {
            name,
            administrator,
            login_notice_count: None,
        };
        if let Some((true,)) = supports_login_trigger {
            Conn::new(database.opts()?)?.query_drop(CREATE_LOGIN_TRIGGER)?;
            database.login_notice_count = Some(LOGIN_NOTICE_COUNT);
        }
        Ok(database)
    }

    fn opts(&self) -> Result<Opts, Error> {
        Ok(Opts {
            database: Some(self.name.to_string()),
            ..ObservedConnection::opts()?
        })
    }

    fn remove(mut self) -> Result<(), Error> {
        self.administrator
            .query_drop(&format!("DROP DATABASE {} WITH (FORCE)", self.name))?;
        Ok(())
    }
}

#[test]
fn notices_during_startup_are_discarded() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let database = StartupNoticeDatabase::create("sync_async_messages_startup")?;

        let mut connection = ObservedConnection::connect(database.opts()?)?;
        let settings: Option<(bool, Option<i32>)> = connection.conn.query_first(
            "SELECT current_setting('default_text_search_config') = 'nosuch_config', \
             current_setting('async_messages.login_notice_count', true)::int",
        )?;
        assert_eq!(settings, Some((false, database.login_notice_count)));
        connection.assert_usable()?;
        connection.received.assert_notices(&[]);

        connection.conn.query_drop(CREATE_RAISE_NOTICES)?;
        connection
            .conn
            .query_drop("SELECT pg_temp.raise_notices(1, 1, '')")?;
        connection.received.assert_numbered_notices(1, 1);
        connection.conn.close()?;
        database.remove()
    })
}

// ─── Inside One Response ──────────────────────────────────────────────────────

#[test]
fn notices_between_rows() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES)?;
        let notice_before_each_row =
            "SELECT n, pg_temp.raise_notices(n, 1, 'data') FROM generate_series(1, 1000) n";
        let expected_rows: Vec<(i32, i32)> = (1..=1_000).map(|n| (n, 4)).collect();

        let received = ReceivedMessages::default();
        received.observe(&mut connection.conn);
        let mut rows = Vec::new();
        connection
            .conn
            .query_foreach(notice_before_each_row, |row: (i32, i32)| {
                rows.push(row);
                assert_eq!(received.notices().len(), rows.len());
                Ok::<_, Error>(())
            })?;
        assert_eq!(rows, expected_rows);
        received.assert_numbered_notices(1_000, 1);

        let received = ReceivedMessages::default();
        received.observe(&mut connection.conn);
        let mut rows = Vec::new();
        connection
            .conn
            .exec_foreach(notice_before_each_row, (), |row: (i32, i32)| {
                rows.push(row);
                assert_eq!(received.notices().len(), rows.len());
                Ok::<_, Error>(())
            })?;
        assert_eq!(rows, expected_rows);
        received.assert_numbered_notices(1_000, 1);

        let statement = connection.conn.prepare(notice_before_each_row)?;
        let received = ReceivedMessages::default();
        received.observe(&mut connection.conn);
        let rows = connection.conn.exec_portal(&statement, (), |portal| {
            let mut rows = CollectHandler::<(i32, i32)>::new();
            while portal.exec(300, &mut rows)? > 0 {
                assert_eq!(received.notices().len(), rows.len());
            }
            Ok::<_, Error>(rows.into_rows())
        })?;
        assert_eq!(rows, expected_rows);
        received.assert_numbered_notices(1_000, 1);
        connection.assert_usable()
    })
}

#[test]
fn parameter_changes_before_ready_for_query() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        let conn = &mut connection.conn;
        conn.query_drop(CREATE_RAISE_NOTICES)?;

        conn.query_drop("SET application_name = 'from query'")?;
        assert_eq!(
            conn.server_params().application_name.as_deref(),
            Some("from query")
        );

        let set_application_name = "SELECT set_config('application_name', $1, false)";
        let row: Option<(String,)> = conn.exec_first(set_application_name, ("from exec",))?;
        assert_eq!(row, Some(("from exec".to_string(),)));
        assert_eq!(
            conn.server_params().application_name.as_deref(),
            Some("from exec")
        );

        conn.exec_batch_drop(set_application_name, &[("skipped",), ("from batch",)])?;
        assert_eq!(
            conn.server_params().application_name.as_deref(),
            Some("from batch")
        );

        let (name, data_length, time_zone) = conn.pipeline(|p| {
            p.exec(set_application_name, ("from pipeline",))?;
            p.sync();
            p.exec("SELECT pg_temp.raise_notices(1, 1, 'data')", ())?;
            p.exec(
                "SELECT set_config('TimeZone', 'Pacific/Chatham', false)",
                (),
            )?;
            p.sync();
            Ok::<_, Error>((
                p.read_first::<(String,)>()?,
                p.read_first::<(i32,)>()?,
                p.read_first::<(String,)>()?,
            ))
        })?;
        assert_eq!(name, Some(("from pipeline".to_string(),)));
        assert_eq!(data_length, Some((4,)));
        assert_eq!(time_zone, Some(("Pacific/Chatham".to_string(),)));

        let changed_parameters: Vec<(String, String)> = [
            ("application_name", "from query"),
            ("application_name", "from exec"),
            ("application_name", "from batch"),
            ("application_name", "from pipeline"),
            ("TimeZone", "Pacific/Chatham"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .into();
        assert_eq!(connection.received.changed_parameters(), changed_parameters);
        connection.received.assert_numbered_notices(1, 1);
        connection.assert_usable()
    })
}

// ─── Before A Query ───────────────────────────────────────────────────────────

#[test]
fn notifications_queued_before_a_large_parameter() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut listener = ObservedConnection::listen("sync_queued_before_query")?;
        let mut notifier = Notifier::connect("sync_queued_before_query", 7_900)?;
        for _ in 0..20 {
            notifier.send(200)?;
        }
        notifier.wait_until_server_blocks_on_write_to(&listener)?;

        let parameter = vec![1_u8; 20_000_000];
        let row: Option<(i32,)> = listener
            .conn
            .exec_first("SELECT octet_length($1::bytea)", (parameter.as_slice(),))?;
        assert_eq!(row, Some((20_000_000,)));
        notifier.assert_all_received_by(&mut listener)?;

        notifier.send(1)?;
        notifier.assert_all_received_by(&mut listener)
    })
}

// ─── During A Batch ───────────────────────────────────────────────────────────

#[test]
fn batch_with_responses_larger_than_socket_buffers() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        connection
            .conn
            .query_drop("CREATE TEMP TABLE returned (id INT, data BYTEA)")?;
        let statement = connection
            .conn
            .prepare("INSERT INTO returned VALUES ($1, $2) RETURNING id, data")?;

        for (data_length, row_count) in [(1_000, 10_000), (20_000, 1_000)] {
            let data = vec![1_u8; data_length];
            let rows: Vec<(i32, &[u8])> = (1..=row_count).map(|id| (id, data.as_slice())).collect();
            connection.conn.exec_batch_drop(&statement, &rows)?;
            let inserted: Option<(i64, i64, i64)> = connection.conn.query_first(
                "SELECT count(*), count(DISTINCT id), sum(octet_length(data)) FROM returned",
            )?;
            let expected_rows = i64::from(row_count);
            assert_eq!(
                inserted,
                Some((
                    expected_rows,
                    expected_rows,
                    expected_rows * data_length as i64
                ))
            );
            connection.conn.query_drop("TRUNCATE returned")?;
        }
        connection.received.assert_notices(&[]);
        connection.assert_usable()
    })
}

#[test]
fn batch_with_notices_from_every_statement() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES)?;
        let data = vec![1_u8; 20_000];
        let statements: Vec<(i32, i32, &[u8])> = (1..=1_000)
            .map(|statement_number| (statement_number, NOTICES_PER_STATEMENT, data.as_slice()))
            .collect();

        connection
            .conn
            .exec_batch_drop("SELECT pg_temp.raise_notices($1, $2, $3)", &statements)?;

        connection
            .received
            .assert_numbered_notices(1_000, NOTICES_PER_STATEMENT);
        connection.assert_usable()
    })
}

#[test]
fn copy_in_with_notices_from_every_row() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        connection.conn.query_drop(CREATE_NOISY_TABLE)?;
        let data = vec![1_u8; 2_000];

        let copied = connection
            .conn
            .copy_in("COPY noisy FROM STDIN (FORMAT binary)", |copy| {
                (1..=10_000).try_for_each(|id| copy.push((id, data.as_slice())))
            })?;
        assert_eq!(copied, 10_000);

        connection
            .received
            .assert_numbered_notices(10_000, NOTICES_PER_ROW);
        let inserted: Option<(i64, i64)> = connection
            .conn
            .query_first("SELECT count(DISTINCT id), sum(octet_length(data)) FROM noisy")?;
        assert_eq!(inserted, Some((10_000, 20_000_000)));
        connection.assert_usable()
    })
}

// ─── During A Pipeline ────────────────────────────────────────────────────────

#[test]
fn pipeline_with_notices_between_statements() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES)?;
        let raise_notices = connection
            .conn
            .prepare("SELECT pg_temp.raise_notices($1, $2, $3)")?;
        let data = vec![1_u8; 20_000];

        connection.conn.pipeline(|p| {
            for statement_numbers in [1..=200, 201..=400, 401..=500] {
                for statement_number in statement_numbers {
                    p.exec(
                        "SELECT $1::int, $2::bytea",
                        (statement_number, data.as_slice()),
                    )?;
                    p.exec(
                        &raise_notices,
                        (statement_number, NOTICES_PER_STATEMENT, data.as_slice()),
                    )?;
                }
                p.sync();
            }
            for statement_number in 1..=500 {
                let ordinary: Vec<(i32, Vec<u8>)> = p.read_collect()?;
                assert!(ordinary == [(statement_number, data.clone())]);
                let noisy: Vec<(i32,)> = p.read_collect()?;
                assert_eq!(noisy, [(20_000,)]);
            }
            assert_eq!(p.pending_count(), 0);
            Ok::<_, Error>(())
        })?;

        connection
            .received
            .assert_numbered_notices(500, NOTICES_PER_STATEMENT);
        connection.assert_usable()
    })
}

#[test]
fn pipeline_with_notice_before_an_error() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES)?;
        connection
            .conn
            .query_drop(CREATE_RAISE_NOTICE_AND_EXCEPTION)?;

        connection.conn.pipeline(|p| {
            p.exec("SELECT pg_temp.raise_notices(1, 1, '')", ())?;
            p.exec("SELECT pg_temp.raise_notice_and_exception()", ())?;
            p.exec("SELECT pg_temp.raise_notices(2, 1, '')", ())?;
            p.sync();
            p.exec("SELECT pg_temp.raise_notices(3, 1, '')", ())?;
            p.sync();

            assert_eq!(p.read_collect::<(i32,)>()?, [(0,)]);
            let failed = p.read_drop();
            assert!(
                matches!(&failed, Err(error) if error.sqlstate_code() == Some("ZZ001")),
                "{failed:?}"
            );
            let skipped = p.read_drop();
            assert!(
                matches!(skipped, Err(Error::PipelineAborted)),
                "{skipped:?}"
            );
            assert_eq!(p.read_collect::<(i32,)>()?, [(0,)]);
            Ok::<_, Error>(())
        })?;

        connection.received.assert_notices(&[
            "statement 1 notice 1".to_string(),
            "before the exception".to_string(),
            "statement 3 notice 1".to_string(),
        ]);
        connection.assert_usable()
    })
}

#[test]
fn pipeline_while_notifications_arrive() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut listener = ObservedConnection::listen("sync_pipeline")?;
        listener.conn.query_drop(CREATE_RAISE_NOTICES)?;
        let received = listener.received.clone();
        let sending = Notifier::connect("sync_pipeline", 100)?.send_until_stopped();
        let data = vec![1_u8; 100_000];

        let statement_count = listener.conn.pipeline(|p| {
            let mut statement_count = 0;
            while received.notification_count() < 1_000 {
                for statement_number in statement_count + 1..=statement_count + 10 {
                    p.exec(
                        "SELECT $1::int, $2::bytea",
                        (statement_number, data.as_slice()),
                    )?;
                    p.exec(
                        "SELECT pg_temp.raise_notices($1, 1, $2)",
                        (statement_number, data.as_slice()),
                    )?;
                    p.sync();
                }
                for statement_number in statement_count + 1..=statement_count + 10 {
                    let ordinary: Vec<(i32, Vec<u8>)> = p.read_collect()?;
                    assert!(ordinary == [(statement_number, data.clone())]);
                    let noisy: Vec<(i32,)> = p.read_collect()?;
                    assert_eq!(noisy, [(100_000,)]);
                }
                statement_count += 10;
            }
            Ok::<_, Error>(statement_count)
        })?;

        let notifier = sending.stop()?;
        notifier.assert_all_received_by(&mut listener)?;
        listener
            .received
            .assert_numbered_notices(statement_count, 1);
        Ok(())
    })
}

// ─── Inside A Transaction ─────────────────────────────────────────────────────

#[test]
fn notice_inside_transaction_arrives_before_the_query_finishes() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?)?;
        let mut lock_holder = Conn::new(ObservedConnection::opts()?)?;
        let lock_key = lock_holder.backend_key().unwrap().process_id();
        lock_holder.query_drop(&format!("SELECT pg_advisory_lock({lock_key})"))?;
        let received = connection.received.clone();

        connection.conn.transaction(|conn, _tx| {
            let unlocking = thread::spawn({
                let received = received.clone();
                move || {
                    while received.notices().is_empty() {
                        lock_holder.query_drop("SELECT 1")?;
                    }
                    lock_holder.query_drop(&format!("SELECT pg_advisory_unlock({lock_key})"))
                }
            });
            conn.query_drop(&format!(
                "DO $$ BEGIN \
                 RAISE NOTICE 'waiting for the lock'; \
                 PERFORM pg_advisory_xact_lock({lock_key}); \
                 END $$"
            ))?;
            match unlocking.join() {
                Ok(result) => result?,
                Err(panic) => resume_unwind(panic),
            };
            assert!(conn.in_transaction());
            received.assert_notices(&["waiting for the lock".to_string()]);
            Ok::<_, Error>(())
        })?;

        connection.assert_usable()?;
        connection
            .received
            .assert_notices(&["waiting for the lock".to_string()]);
        Ok(())
    })
}

#[test]
fn notifications_wait_for_the_end_of_the_transaction() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut listener = ObservedConnection::listen("sync_transaction")?;
        let mut notifier = Notifier::connect("sync_transaction", 100)?;
        let received = listener.received.clone();

        for commits in [true, false] {
            let received_before = received.notification_count();
            let result = listener.conn.transaction(|conn, _tx| {
                notifier.send(1_000)?;
                for number in 0..10_i32 {
                    let row: Option<(i32,)> = conn.exec_first("SELECT $1::int", (number,))?;
                    assert_eq!(row, Some((number,)));
                    conn.query_drop("SELECT 1")?;
                }
                assert_eq!(received.notification_count(), received_before);
                match commits {
                    true => Ok(()),
                    false => Err(Error::InvalidUsage("stopped".into())),
                }
            });
            match commits {
                true => result?,
                false => assert!(
                    matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
                    "{result:?}"
                ),
            }
            notifier.assert_all_received_by(&mut listener)?;
        }
        Ok(())
    })
}

// ─── At Arbitrary Times ───────────────────────────────────────────────────────

#[test]
fn notifications_during_mixed_operations() -> Result<(), Error> {
    TIME_LIMIT.run(|| {
        let mut listener = ObservedConnection::listen("sync_mixed_operations")?;
        listener
            .conn
            .query_drop("CREATE TEMP TABLE mixed (id INT, data BYTEA)")?;
        let statement = listener
            .conn
            .prepare("SELECT $1::int, octet_length($2::bytea)")?;

        let sending = Notifier::connect("sync_mixed_operations", 100)?.send_until_stopped();
        for round in 1..=MIXED_OPERATION_ROUNDS {
            listener.run_mixed_operations(&statement, round)?;
        }

        let notifier = sending.stop()?;
        notifier.assert_all_received_by(&mut listener)?;
        listener.received.assert_notices(&[]);
        Ok(())
    })
}
