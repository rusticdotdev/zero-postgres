#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;
use std::panic::resume_unwind;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tokio::task::JoinHandle;
use zero_postgres::handler::CollectHandler;
use zero_postgres::protocol::types::{Oid, oid};
use zero_postgres::tokio::Conn;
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
        scenario: impl AsyncFnOnce() -> Result<(), Error> + Send + 'static,
    ) -> Result<(), Error> {
        let (sender, receiver) = mpsc::channel();
        let running = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let _ = sender.send(match runtime {
                Ok(runtime) => runtime.block_on(scenario()),
                Err(error) => Err(error.into()),
            });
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
        let mut opts = Opts::try_from(db_url.as_str())?;
        opts.client_timeout.async_query = None;
        Ok(opts)
    }

    async fn connect(opts: Opts) -> Result<Self, Error> {
        let mut conn = Conn::new(opts).await?;
        let received = ReceivedMessages::default();
        received.observe(&mut conn);
        Ok(Self { conn, received })
    }

    async fn listen(channel: &str) -> Result<Self, Error> {
        let mut listener = Self::connect(Self::opts()?).await?;
        listener
            .conn
            .query_drop(&format!("LISTEN {channel}"))
            .await?;
        Ok(listener)
    }

    async fn assert_usable(&mut self) -> Result<(), Error> {
        assert!(!self.conn.is_broken());
        assert!(!self.conn.in_transaction());
        let queried: Vec<(i32,)> = self.conn.query_collect("SELECT 7919").await?;
        assert_eq!(queried, [(7919,)]);
        let executed: Vec<(i32,)> = self.conn.exec_collect("SELECT $1::int", (7_i32,)).await?;
        assert_eq!(executed, [(7,)]);
        Ok(())
    }

    async fn run_mixed_operations(
        &mut self,
        statement: &PreparedStatement,
        round: i32,
    ) -> Result<(), Error> {
        let queried: Vec<(i32,)> = self
            .conn
            .query_collect(&format!("SELECT {round} + n FROM generate_series(1, 3) n"))
            .await?;
        assert_eq!(queried, [(round + 1,), (round + 2,), (round + 3,)]);

        let large = vec![1_u8; 300_000];
        let executed: Option<(i32, i32)> = self
            .conn
            .exec_first(statement, (round, large.as_slice()))
            .await?;
        assert_eq!(executed, Some((round, 300_000)));

        let data = vec![2_u8; 1_000];
        let rows: Vec<(i32, &[u8])> = (1..=MIXED_OPERATION_ROWS)
            .map(|id| (id, data.as_slice()))
            .collect();
        self.conn
            .exec_batch_drop("INSERT INTO mixed VALUES ($1, $2)", &rows)
            .await?;

        let (ids, first, second): (Vec<(i32,)>, _, _) = self
            .conn
            .pipeline(async |p| {
                p.exec("SELECT id FROM mixed ORDER BY id", ())?;
                p.exec(statement, (round, large.as_slice()))?;
                p.sync();
                p.exec(statement, (-round, data.as_slice()))?;
                p.sync();
                Ok::<_, Error>((
                    p.read_collect().await?,
                    p.read_first::<(i32, i32)>().await?,
                    p.read_first::<(i32, i32)>().await?,
                ))
            })
            .await?;
        assert!(
            ids.iter()
                .copied()
                .eq((1..=MIXED_OPERATION_ROWS).map(|id| (id,))),
            "{ids:?}"
        );
        assert_eq!(first, Some((round, 300_000)));
        assert_eq!(second, Some((-round, 1_000)));

        let deleted = self
            .conn
            .transaction(async |conn, _tx| {
                let deleted = conn
                    .exec_drop("DELETE FROM mixed WHERE id > $1", (0_i32,))
                    .await?;
                Ok::<_, Error>(deleted)
            })
            .await?;
        assert_eq!(deleted, Some(MIXED_OPERATION_ROWS as u64));

        let copied_in = self
            .conn
            .copy_in("COPY mixed FROM STDIN (FORMAT binary)", async |copy| {
                for row in &rows {
                    copy.push(*row).await?;
                }
                Ok::<_, Error>(())
            })
            .await?;
        assert_eq!(copied_in, MIXED_OPERATION_ROWS as u64);

        let mut ids = Vec::new();
        let copied_out = self
            .conn
            .copy_out(
                "COPY (SELECT id, data FROM mixed ORDER BY id) TO STDOUT (FORMAT binary)",
                async |copy| {
                    copy.set_oids(&MIXED_TABLE_OIDS)?;
                    while let Some((id, _)) = copy.read_row::<(i32, &[u8])>().await? {
                        ids.push(id);
                    }
                    Ok::<_, Error>(())
                },
            )
            .await?;
        assert_eq!(copied_out, MIXED_OPERATION_ROWS as u64);
        assert!(ids.iter().copied().eq(1..=MIXED_OPERATION_ROWS), "{ids:?}");
        let deleted = self.conn.query_drop("DELETE FROM mixed").await?;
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
    async fn connect(channel: &str, padding_length: usize) -> Result<Self, Error> {
        Ok(Self {
            conn: Conn::new(ObservedConnection::opts()?).await?,
            channel: channel.to_string(),
            padding: "x".repeat(padding_length),
            sent: 0,
        })
    }

    async fn send(&mut self, count: usize) -> Result<(), Error> {
        self.conn
            .query_drop(&format!(
                "SELECT pg_notify('{}', n || ' ' || repeat('x', {})) \
                 FROM generate_series({}, {}) n",
                self.channel,
                self.padding.len(),
                self.sent + 1,
                self.sent + count,
            ))
            .await?;
        self.sent += count;
        Ok(())
    }

    async fn wait_until_server_blocks_on_write_to(
        &mut self,
        listener: &ObservedConnection,
    ) -> Result<(), Error> {
        let query = format!(
            "SELECT 1 FROM pg_stat_activity WHERE pid = {} AND wait_event = 'ClientWrite'",
            listener.conn.backend_key().unwrap().process_id()
        );
        while self.conn.query_first::<(i32,)>(&query).await?.is_none() {}
        Ok(())
    }

    async fn assert_all_received_by(&self, listener: &mut ObservedConnection) -> Result<(), Error> {
        for _ in 0..DELIVERY_QUERY_LIMIT {
            match listener.received.notification_count() < self.sent {
                true => listener.conn.query_drop("SELECT 1").await?,
                false => break,
            };
        }
        listener.assert_usable().await?;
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
        let sending = tokio::spawn(async move {
            while stopped.try_recv() == Err(TryRecvError::Empty) {
                self.send(NOTIFICATIONS_PER_TRANSACTION).await?;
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
    async fn stop(self) -> Result<Notifier, Error> {
        drop(self.stop);
        match self.sending.await {
            Ok(result) => result,
            Err(error) => resume_unwind(error.into_panic()),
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
    async fn create(name: &'static str) -> Result<Self, Error> {
        let mut administrator = Conn::new(ObservedConnection::opts()?).await?;
        administrator
            .query_drop(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
            .await?;
        administrator
            .query_drop(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .await?;
        administrator
            .query_drop(&format!(
                "ALTER DATABASE {name} SET default_text_search_config = 'nosuch_config'"
            ))
            .await?;
        let supports_login_trigger: Option<(bool,)> = administrator
            .query_first("SELECT current_setting('server_version_num')::int >= 170000")
            .await?;
        let mut database = Self {
            name,
            administrator,
            login_notice_count: None,
        };
        if let Some((true,)) = supports_login_trigger {
            Conn::new(database.opts()?)
                .await?
                .query_drop(CREATE_LOGIN_TRIGGER)
                .await?;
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

    async fn remove(mut self) -> Result<(), Error> {
        self.administrator
            .query_drop(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .await?;
        Ok(())
    }
}

#[test]
fn notices_during_startup_are_discarded() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let database = StartupNoticeDatabase::create("tokio_async_messages_startup").await?;

        let mut connection = ObservedConnection::connect(database.opts()?).await?;
        let settings: Option<(bool, Option<i32>)> = connection
            .conn
            .query_first(
                "SELECT current_setting('default_text_search_config') = 'nosuch_config', \
                 current_setting('async_messages.login_notice_count', true)::int",
            )
            .await?;
        assert_eq!(settings, Some((false, database.login_notice_count)));
        connection.assert_usable().await?;
        connection.received.assert_notices(&[]);

        connection.conn.query_drop(CREATE_RAISE_NOTICES).await?;
        connection
            .conn
            .query_drop("SELECT pg_temp.raise_notices(1, 1, '')")
            .await?;
        connection.received.assert_numbered_notices(1, 1);
        connection.conn.close().await?;
        database.remove().await
    })
}

// ─── Inside One Response ──────────────────────────────────────────────────────

#[test]
fn notices_between_rows() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES).await?;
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
            })
            .await?;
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
            })
            .await?;
        assert_eq!(rows, expected_rows);
        received.assert_numbered_notices(1_000, 1);

        let statement = connection.conn.prepare(notice_before_each_row).await?;
        let received = ReceivedMessages::default();
        received.observe(&mut connection.conn);
        let rows = connection
            .conn
            .exec_portal(&statement, (), async |portal| {
                let mut rows = CollectHandler::<(i32, i32)>::new();
                while portal.exec(300, &mut rows).await? > 0 {
                    assert_eq!(received.notices().len(), rows.len());
                }
                Ok::<_, Error>(rows.into_rows())
            })
            .await?;
        assert_eq!(rows, expected_rows);
        received.assert_numbered_notices(1_000, 1);
        connection.assert_usable().await
    })
}

#[test]
fn parameter_changes_before_ready_for_query() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        let conn = &mut connection.conn;
        conn.query_drop(CREATE_RAISE_NOTICES).await?;

        conn.query_drop("SET application_name = 'from query'")
            .await?;
        assert_eq!(
            conn.server_params().application_name.as_deref(),
            Some("from query")
        );

        let set_application_name = "SELECT set_config('application_name', $1, false)";
        let row: Option<(String,)> = conn
            .exec_first(set_application_name, ("from exec",))
            .await?;
        assert_eq!(row, Some(("from exec".to_string(),)));
        assert_eq!(
            conn.server_params().application_name.as_deref(),
            Some("from exec")
        );

        conn.exec_batch_drop(set_application_name, &[("skipped",), ("from batch",)])
            .await?;
        assert_eq!(
            conn.server_params().application_name.as_deref(),
            Some("from batch")
        );

        let (name, data_length, time_zone) = conn
            .pipeline(async |p| {
                p.exec(set_application_name, ("from pipeline",))?;
                p.sync();
                p.exec("SELECT pg_temp.raise_notices(1, 1, 'data')", ())?;
                p.exec(
                    "SELECT set_config('TimeZone', 'Pacific/Chatham', false)",
                    (),
                )?;
                p.sync();
                Ok::<_, Error>((
                    p.read_first::<(String,)>().await?,
                    p.read_first::<(i32,)>().await?,
                    p.read_first::<(String,)>().await?,
                ))
            })
            .await?;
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
        connection.assert_usable().await
    })
}

// ─── Before A Query ───────────────────────────────────────────────────────────

#[test]
fn notifications_queued_before_a_large_parameter() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut listener = ObservedConnection::listen("tokio_queued_before_query").await?;
        let mut notifier = Notifier::connect("tokio_queued_before_query", 7_900).await?;
        for _ in 0..20 {
            notifier.send(200).await?;
        }
        notifier
            .wait_until_server_blocks_on_write_to(&listener)
            .await?;

        let parameter = vec![1_u8; 20_000_000];
        let row: Option<(i32,)> = listener
            .conn
            .exec_first("SELECT octet_length($1::bytea)", (parameter.as_slice(),))
            .await?;
        assert_eq!(row, Some((20_000_000,)));
        notifier.assert_all_received_by(&mut listener).await?;

        notifier.send(1).await?;
        notifier.assert_all_received_by(&mut listener).await
    })
}

// ─── During A Batch ───────────────────────────────────────────────────────────

#[test]
fn batch_with_responses_larger_than_socket_buffers() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        connection
            .conn
            .query_drop("CREATE TEMP TABLE returned (id INT, data BYTEA)")
            .await?;
        let statement = connection
            .conn
            .prepare("INSERT INTO returned VALUES ($1, $2) RETURNING id, data")
            .await?;

        for (data_length, row_count) in [(1_000, 10_000), (20_000, 1_000)] {
            let data = vec![1_u8; data_length];
            let rows: Vec<(i32, &[u8])> = (1..=row_count).map(|id| (id, data.as_slice())).collect();
            connection.conn.exec_batch_drop(&statement, &rows).await?;
            let inserted: Option<(i64, i64, i64)> = connection
                .conn
                .query_first(
                    "SELECT count(*), count(DISTINCT id), sum(octet_length(data)) FROM returned",
                )
                .await?;
            let expected_rows = i64::from(row_count);
            assert_eq!(
                inserted,
                Some((
                    expected_rows,
                    expected_rows,
                    expected_rows * data_length as i64
                ))
            );
            connection.conn.query_drop("TRUNCATE returned").await?;
        }
        connection.received.assert_notices(&[]);
        connection.assert_usable().await
    })
}

#[test]
fn batch_with_notices_from_every_statement() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES).await?;
        let data = vec![1_u8; 20_000];
        let statements: Vec<(i32, i32, &[u8])> = (1..=1_000)
            .map(|statement_number| (statement_number, NOTICES_PER_STATEMENT, data.as_slice()))
            .collect();

        connection
            .conn
            .exec_batch_drop("SELECT pg_temp.raise_notices($1, $2, $3)", &statements)
            .await?;

        connection
            .received
            .assert_numbered_notices(1_000, NOTICES_PER_STATEMENT);
        connection.assert_usable().await
    })
}

#[test]
fn copy_in_with_notices_from_every_row() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        connection.conn.query_drop(CREATE_NOISY_TABLE).await?;
        let data = vec![1_u8; 2_000];

        let copied = connection
            .conn
            .copy_in("COPY noisy FROM STDIN (FORMAT binary)", async |copy| {
                for id in 1..=10_000 {
                    copy.push((id, data.as_slice())).await?;
                }
                Ok::<_, Error>(())
            })
            .await?;
        assert_eq!(copied, 10_000);

        connection
            .received
            .assert_numbered_notices(10_000, NOTICES_PER_ROW);
        let inserted: Option<(i64, i64)> = connection
            .conn
            .query_first("SELECT count(DISTINCT id), sum(octet_length(data)) FROM noisy")
            .await?;
        assert_eq!(inserted, Some((10_000, 20_000_000)));
        connection.assert_usable().await
    })
}

// ─── During A Pipeline ────────────────────────────────────────────────────────

#[test]
fn pipeline_with_notices_between_statements() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES).await?;
        let raise_notices = connection
            .conn
            .prepare("SELECT pg_temp.raise_notices($1, $2, $3)")
            .await?;
        let data = vec![1_u8; 20_000];

        connection
            .conn
            .pipeline(async |p| {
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
                    let ordinary: Vec<(i32, Vec<u8>)> = p.read_collect().await?;
                    assert!(ordinary == [(statement_number, data.clone())]);
                    let noisy: Vec<(i32,)> = p.read_collect().await?;
                    assert_eq!(noisy, [(20_000,)]);
                }
                assert_eq!(p.pending_count(), 0);
                Ok::<_, Error>(())
            })
            .await?;

        connection
            .received
            .assert_numbered_notices(500, NOTICES_PER_STATEMENT);
        connection.assert_usable().await
    })
}

#[test]
fn pipeline_with_notice_before_an_error() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        connection.conn.query_drop(CREATE_RAISE_NOTICES).await?;
        connection
            .conn
            .query_drop(CREATE_RAISE_NOTICE_AND_EXCEPTION)
            .await?;

        connection
            .conn
            .pipeline(async |p| {
                p.exec("SELECT pg_temp.raise_notices(1, 1, '')", ())?;
                p.exec("SELECT pg_temp.raise_notice_and_exception()", ())?;
                p.exec("SELECT pg_temp.raise_notices(2, 1, '')", ())?;
                p.sync();
                p.exec("SELECT pg_temp.raise_notices(3, 1, '')", ())?;
                p.sync();

                assert_eq!(p.read_collect::<(i32,)>().await?, [(0,)]);
                let failed = p.read_drop().await;
                assert!(
                    matches!(&failed, Err(error) if error.sqlstate_code() == Some("ZZ001")),
                    "{failed:?}"
                );
                let skipped = p.read_drop().await;
                assert!(
                    matches!(skipped, Err(Error::PipelineAborted)),
                    "{skipped:?}"
                );
                assert_eq!(p.read_collect::<(i32,)>().await?, [(0,)]);
                Ok::<_, Error>(())
            })
            .await?;

        connection.received.assert_notices(&[
            "statement 1 notice 1".to_string(),
            "before the exception".to_string(),
            "statement 3 notice 1".to_string(),
        ]);
        connection.assert_usable().await
    })
}

#[test]
fn pipeline_while_notifications_arrive() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut listener = ObservedConnection::listen("tokio_pipeline").await?;
        listener.conn.query_drop(CREATE_RAISE_NOTICES).await?;
        let received = listener.received.clone();
        let sending = Notifier::connect("tokio_pipeline", 100)
            .await?
            .send_until_stopped();
        let data = vec![1_u8; 100_000];

        let statement_count = listener
            .conn
            .pipeline(async |p| {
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
                        let ordinary: Vec<(i32, Vec<u8>)> = p.read_collect().await?;
                        assert!(ordinary == [(statement_number, data.clone())]);
                        let noisy: Vec<(i32,)> = p.read_collect().await?;
                        assert_eq!(noisy, [(100_000,)]);
                    }
                    statement_count += 10;
                }
                Ok::<_, Error>(statement_count)
            })
            .await?;

        let notifier = sending.stop().await?;
        notifier.assert_all_received_by(&mut listener).await?;
        listener
            .received
            .assert_numbered_notices(statement_count, 1);
        Ok(())
    })
}

// ─── Inside A Transaction ─────────────────────────────────────────────────────

#[test]
fn notice_inside_transaction_arrives_before_the_query_finishes() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut connection = ObservedConnection::connect(ObservedConnection::opts()?).await?;
        let mut lock_holder = Conn::new(ObservedConnection::opts()?).await?;
        let lock_key = lock_holder.backend_key().unwrap().process_id();
        lock_holder
            .query_drop(&format!("SELECT pg_advisory_lock({lock_key})"))
            .await?;
        let received = connection.received.clone();

        connection
            .conn
            .transaction(async |conn, _tx| {
                let unlocking = tokio::spawn({
                    let received = received.clone();
                    async move {
                        while received.notices().is_empty() {
                            lock_holder.query_drop("SELECT 1").await?;
                        }
                        lock_holder
                            .query_drop(&format!("SELECT pg_advisory_unlock({lock_key})"))
                            .await
                    }
                });
                conn.query_drop(&format!(
                    "DO $$ BEGIN \
                 RAISE NOTICE 'waiting for the lock'; \
                 PERFORM pg_advisory_xact_lock({lock_key}); \
                 END $$"
                ))
                .await?;
                match unlocking.await {
                    Ok(result) => result?,
                    Err(error) => resume_unwind(error.into_panic()),
                };
                assert!(conn.in_transaction());
                received.assert_notices(&["waiting for the lock".to_string()]);
                Ok::<_, Error>(())
            })
            .await?;

        connection.assert_usable().await?;
        connection
            .received
            .assert_notices(&["waiting for the lock".to_string()]);
        Ok(())
    })
}

#[test]
fn notifications_wait_for_the_end_of_the_transaction() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut listener = ObservedConnection::listen("tokio_transaction").await?;
        let mut notifier = Notifier::connect("tokio_transaction", 100).await?;
        let received = listener.received.clone();

        for commits in [true, false] {
            let received_before = received.notification_count();
            let result = listener
                .conn
                .transaction(async |conn, _tx| {
                    notifier.send(1_000).await?;
                    for number in 0..10_i32 {
                        let row: Option<(i32,)> =
                            conn.exec_first("SELECT $1::int", (number,)).await?;
                        assert_eq!(row, Some((number,)));
                        conn.query_drop("SELECT 1").await?;
                    }
                    assert_eq!(received.notification_count(), received_before);
                    match commits {
                        true => Ok(()),
                        false => Err(Error::InvalidUsage("stopped".into())),
                    }
                })
                .await;
            match commits {
                true => result?,
                false => assert!(
                    matches!(&result, Err(Error::InvalidUsage(message)) if message == "stopped"),
                    "{result:?}"
                ),
            }
            notifier.assert_all_received_by(&mut listener).await?;
        }
        Ok(())
    })
}

// ─── At Arbitrary Times ───────────────────────────────────────────────────────

#[test]
fn notifications_during_mixed_operations() -> Result<(), Error> {
    TIME_LIMIT.run(async || {
        let mut listener = ObservedConnection::listen("tokio_mixed_operations").await?;
        listener
            .conn
            .query_drop("CREATE TEMP TABLE mixed (id INT, data BYTEA)")
            .await?;
        let statement = listener
            .conn
            .prepare("SELECT $1::int, octet_length($2::bytea)")
            .await?;

        let sending = Notifier::connect("tokio_mixed_operations", 100)
            .await?
            .send_until_stopped();
        for round in 1..=MIXED_OPERATION_ROUNDS {
            listener.run_mixed_operations(&statement, round).await?;
        }

        let notifier = sending.stop().await?;
        notifier.assert_all_received_by(&mut listener).await?;
        listener.received.assert_notices(&[]);
        Ok(())
    })
}
