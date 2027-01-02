#![cfg(all(feature = "sync", feature = "tokio", feature = "compio"))]
#![allow(clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use std::env;

use zero_postgres::Error;
use zero_postgres::protocol::TransactionStatus;

const MAX_STEPS: u32 = 3;
const MAX_STEPS_BEFORE_TERMINATE: u32 = 2;
const DECODE_ERROR_ID: i32 = 100;
const SERVER_ERROR: &str = "SELECT 1/0";
const TERMINATE_SQLSTATE: &str = "57P01";
const TERMINATE: &str = "SELECT pg_terminate_backend(pg_backend_pid())";

#[derive(Debug, thiserror::Error)]
enum UserError {
    #[error("stopped")]
    Stopped,
    #[error(transparent)]
    Library(#[from] Error),
}

// ─── Cases ────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context {
    OutsideTransaction,
    TransactionReturnsPipelineResult,
    TransactionIgnoresPipelineError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Insert(i32),
    ServerError,
    DeferredConstraintViolation,
    Sync,
    Read,
    Terminate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClosureEnd {
    OkIgnoringReadErrors,
    OkOrFirstReadError,
    UserError,
    EncodeError,
    DecodeError,
}

#[derive(Debug)]
struct Case {
    context: Context,
    steps: Vec<Step>,
    closure_end: ClosureEnd,
}

fn sequences(kinds: u32, max_length: u32) -> impl Iterator<Item = Vec<Step>> {
    (0..=max_length).flat_map(move |length| {
        (0..kinds.pow(length)).map(move |number| {
            (0..length)
                .map(|index| match number / kinds.pow(index) % kinds {
                    0 => Step::Insert(index.cast_signed()),
                    1 => Step::ServerError,
                    2 => Step::Sync,
                    3 => Step::Read,
                    _ => Step::DeferredConstraintViolation,
                })
                .collect()
        })
    })
}

impl Case {
    fn all(context: Context) -> impl Iterator<Item = Self> {
        let terminated = sequences(3, MAX_STEPS_BEFORE_TERMINATE).flat_map(|steps| {
            [vec![Step::Terminate], vec![Step::Terminate, Step::Read]]
                .map(|end| [steps.clone(), end].concat())
        });
        sequences(5, MAX_STEPS)
            .chain(terminated)
            .flat_map(move |steps| {
                [
                    ClosureEnd::OkIgnoringReadErrors,
                    ClosureEnd::OkOrFirstReadError,
                    ClosureEnd::UserError,
                    ClosureEnd::EncodeError,
                    ClosureEnd::DecodeError,
                ]
                .map(|closure_end| Self {
                    context,
                    steps: steps.clone(),
                    closure_end,
                })
            })
    }
}

// ─── Observed Behavior ────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
enum Returned {
    Ok,
    ServerError(String),
    InvalidUsage(String),
    Terminated,
    ConnectionBroken,
    Other(String),
}

impl Returned {
    fn new(result: &Result<(), UserError>) -> Self {
        match result {
            Ok(()) => Self::Ok,
            Err(UserError::Library(Error::Server(error)))
                if error.sqlstate_code() == TERMINATE_SQLSTATE =>
            {
                Self::Terminated
            }
            Err(UserError::Library(Error::ConnectionBroken)) => Self::ConnectionBroken,
            Err(UserError::Library(error @ Error::Server(_))) => {
                Self::ServerError(error.to_string())
            }
            Err(UserError::Library(error @ Error::InvalidUsage(_))) => {
                Self::InvalidUsage(error.to_string())
            }
            Err(error) => Self::Other(format!("{error:?}")),
        }
    }
}

#[derive(Debug)]
struct Observed {
    steps: Vec<Step>,
    server_errors_read: usize,
    termination_read: bool,
    closure: Returned,
    pipeline: Returned,
    status_after_pipeline: TransactionStatus,
}

impl Observed {
    fn new() -> Self {
        Self {
            steps: Vec::new(),
            server_errors_read: 0,
            termination_read: false,
            closure: Returned::Ok,
            pipeline: Returned::Ok,
            status_after_pipeline: TransactionStatus::Idle,
        }
    }

    fn read(&mut self, result: &Result<(), Error>) {
        if let Err(Error::Server(error)) = result {
            self.server_errors_read += 1;
            self.termination_read |= error.sqlstate_code() == TERMINATE_SQLSTATE;
        }
    }
}

// ─── Expected Behavior ────────────────────────────────────────────────────────

#[derive(Debug)]
struct ServerState {
    stored_ids: Vec<i32>,
    failed_syncs: usize,
    transaction_failed: bool,
    commit_fails: bool,
    terminated: bool,
}

impl ServerState {
    fn after(steps: &[Step], in_transaction: bool, closure_succeeded: bool) -> Self {
        let mut state = Self {
            stored_ids: Vec::new(),
            failed_syncs: 0,
            transaction_failed: false,
            commit_fails: false,
            terminated: false,
        };
        let sync_count = steps.iter().filter(|step| **step == Step::Sync).count();
        for (index, steps) in steps.split(|step| *step == Step::Sync).enumerate() {
            let statements = || steps.iter().filter(|step| **step != Step::Read);
            if statements().next().is_none() {
                continue;
            }
            let statement_fails = state.transaction_failed
                || match statements().find(|s| matches!(s, Step::ServerError | Step::Terminate)) {
                    Some(Step::Terminate) => {
                        state.terminated = true;
                        break;
                    }
                    first_failure => first_failure.is_some(),
                };
            let commit_fails = statements().any(|s| *s == Step::DeferredConstraintViolation);
            if index == sync_count && !closure_succeeded {
                state.transaction_failed = in_transaction;
            } else if statement_fails || (commit_fails && !in_transaction) {
                state.failed_syncs += 1;
                state.transaction_failed = in_transaction;
            } else {
                state.commit_fails |= commit_fails;
                state
                    .stored_ids
                    .extend(statements().filter_map(|s| match s {
                        Step::Insert(id) => Some(*id),
                        _ => None,
                    }));
            }
        }
        if in_transaction && (state.terminated || state.transaction_failed || state.commit_fails) {
            state.stored_ids.clear();
        }
        state
    }
}

fn check_terminated_case(case: &Case, observed: &Observed, returned: &Returned, message: &str) {
    let pipeline = match (observed.termination_read, observed.closure == Returned::Ok) {
        (false, _) => &Returned::Terminated,
        (true, true) => &Returned::ConnectionBroken,
        (true, false) => &observed.closure,
    };
    assert_eq!(observed.pipeline, *pipeline, "{message}");
    let expected = match case.context {
        Context::TransactionIgnoresPipelineError => &Returned::ConnectionBroken,
        _ => pipeline,
    };
    assert_eq!(returned, expected, "{message}");
}

fn check_case(case: &Case, observed: &Observed, returned: &Returned, is_broken: bool, ids: &[i32]) {
    let in_transaction = case.context != Context::OutsideTransaction;
    let closure_succeeded = observed.closure == Returned::Ok;
    let mut server = ServerState::after(&observed.steps, in_transaction, closure_succeeded);
    let message = format!("{case:#?}\n{observed:#?}\n{server:#?}\nreturned {returned:?}");

    assert_eq!(is_broken, server.terminated, "{message}");
    if server.terminated {
        check_terminated_case(case, observed, returned, &message);
        assert_eq!(ids, server.stored_ids, "{message}");
        return;
    }

    let status = match (in_transaction, server.transaction_failed) {
        (false, _) => TransactionStatus::Idle,
        (true, false) => TransactionStatus::InTransaction,
        (true, true) => TransactionStatus::Failed,
    };
    assert_eq!(observed.status_after_pipeline, status, "{message}");

    match closure_succeeded {
        false => assert_eq!(observed.pipeline, observed.closure, "{message}"),
        true if observed.server_errors_read < server.failed_syncs => assert!(
            matches!(observed.pipeline, Returned::ServerError(_)),
            "{message}"
        ),
        true => assert_eq!(observed.pipeline, Returned::Ok, "{message}"),
    }

    if case.context == Context::OutsideTransaction
        || (case.context == Context::TransactionReturnsPipelineResult
            && observed.pipeline != Returned::Ok)
    {
        assert_eq!(*returned, observed.pipeline, "{message}");
        if in_transaction {
            server.stored_ids.clear();
        }
    } else if server.transaction_failed {
        assert!(matches!(returned, Returned::InvalidUsage(_)), "{message}");
    } else if server.commit_fails {
        assert!(matches!(returned, Returned::ServerError(_)), "{message}");
    } else {
        assert_eq!(*returned, Returned::Ok, "{message}");
    }
    assert_eq!(ids, server.stored_ids, "{message}");
}

// ─── Table ────────────────────────────────────────────────────────────────────

fn database_url() -> String {
    env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".to_string())
}

struct Table {
    name: String,
    conn: zero_postgres::sync::Conn,
}

impl Table {
    fn new(runtime: &str, context: Context) -> Result<Self, Error> {
        let name = format!("pipeline_errors_{runtime}_{context:?}").to_lowercase();
        let mut conn = zero_postgres::sync::Conn::new(database_url().as_str())?;
        conn.query_drop(&format!("DROP TABLE IF EXISTS {name}"))?;
        conn.query_drop(&format!(
            "CREATE TABLE {name} (id int4 UNIQUE DEFERRABLE INITIALLY DEFERRED)"
        ))?;
        Ok(Self { name, conn })
    }

    fn insert(&self) -> String {
        format!("INSERT INTO {} VALUES ($1) RETURNING id", self.name)
    }

    fn insert_duplicates(&self) -> String {
        format!("INSERT INTO {} VALUES (-1), (-1)", self.name)
    }

    fn take_ids(&mut self) -> Result<Vec<i32>, Error> {
        let sql = format!("DELETE FROM {} RETURNING id", self.name);
        let rows: Vec<(i32,)> = self.conn.query_collect(&sql)?;
        let mut ids: Vec<i32> = rows.into_iter().map(|(id,)| id).collect();
        ids.sort_unstable();
        Ok(ids)
    }

    fn drop(mut self) -> Result<(), Error> {
        self.conn.query_drop(&format!("DROP TABLE {}", self.name))?;
        Ok(())
    }
}

// ─── Runtimes ─────────────────────────────────────────────────────────────────

macro_rules! runtime_tests {
    ($module:ident, $runtime:ident, $test:meta, [$($async:tt)?], [$($await:tt)*]) => {
        mod $module {
            use zero_postgres::$runtime::Conn;
            use zero_postgres::PreparedStatement;

            use super::*;

            $($async)? fn run_pipeline(
                conn: &mut Conn,
                insert: &PreparedStatement,
                insert_duplicates: &str,
                case: &Case,
                observed: &mut Observed,
            ) -> Result<(), UserError> {
                let result = conn.pipeline($($async)? |p| {
                    let result = 'closure: {
                        for step in &case.steps {
                            observed.steps.push(*step);
                            match step {
                                Step::Insert(id) => p.exec(insert, (*id,))?,
                                Step::ServerError => p.exec(SERVER_ERROR, ())?,
                                Step::DeferredConstraintViolation => p.exec(insert_duplicates, ())?,
                                Step::Terminate => p.exec(TERMINATE, ())?,
                                Step::Sync => p.sync(),
                                Step::Read => {
                                    let result = p.read_drop() $($await)*;
                                    observed.read(&result);
                                    if case.closure_end == ClosureEnd::OkOrFirstReadError
                                        && result.is_err()
                                    {
                                        break 'closure result.map_err(UserError::from);
                                    }
                                }
                            }
                        }
                        match case.closure_end {
                            ClosureEnd::OkIgnoringReadErrors | ClosureEnd::OkOrFirstReadError => Ok(()),
                            ClosureEnd::UserError => Err(UserError::Stopped),
                            ClosureEnd::EncodeError => p.exec(insert, (i64::MAX,)).map_err(UserError::from),
                            ClosureEnd::DecodeError => {
                                observed.steps.push(Step::Insert(DECODE_ERROR_ID));
                                p.exec(insert, (DECODE_ERROR_ID,))?;
                                loop {
                                    let result = match p.pending_count() {
                                        1 => p.read_collect::<(bool,)>() $($await)* .map(drop),
                                        _ => p.read_drop() $($await)*,
                                    };
                                    observed.read(&result);
                                    if p.pending_count() == 0 || matches!(result, Err(Error::ConnectionBroken)) {
                                        break result.map_err(UserError::from);
                                    }
                                }
                            }
                        }
                    };
                    observed.closure = Returned::new(&result);
                    result
                }) $($await)*;
                observed.pipeline = Returned::new(&result);
                observed.status_after_pipeline = conn.transaction_status();
                result
            }

            $($async)? fn run(context: Context) -> Result<(), Error> {
                let mut table = Table::new(stringify!($runtime), context)?;
                let insert_duplicates = table.insert_duplicates();
                let mut conn = Conn::new(database_url().as_str()) $($await)*?;
                let mut insert = conn.prepare(&table.insert()) $($await)*?;
                for case in Case::all(context) {
                    let mut observed = Observed::new();
                    let result = match context {
                        Context::OutsideTransaction => {
                            run_pipeline(&mut conn, &insert, &insert_duplicates, &case, &mut observed) $($await)*
                        }
                        Context::TransactionReturnsPipelineResult => {
                            conn.transaction($($async)? |conn, _tx| {
                                run_pipeline(conn, &insert, &insert_duplicates, &case, &mut observed) $($await)*
                            }) $($await)*
                        }
                        Context::TransactionIgnoresPipelineError => {
                            conn.transaction($($async)? |conn, _tx| {
                                drop(run_pipeline(conn, &insert, &insert_duplicates, &case, &mut observed) $($await)*);
                                Ok(())
                            }) $($await)*
                        }
                    };
                    check_case(&case, &observed, &Returned::new(&result), conn.is_broken(), &table.take_ids()?);
                    if conn.is_broken() {
                        conn = Conn::new(database_url().as_str()) $($await)*?;
                        insert = conn.prepare(&table.insert()) $($await)*?;
                    }
                }
                table.drop()
            }

            #[$test]
            $($async)? fn outside_transaction() -> Result<(), Error> {
                run(Context::OutsideTransaction) $($await)*
            }

            #[$test]
            $($async)? fn transaction_returns_pipeline_result() -> Result<(), Error> {
                run(Context::TransactionReturnsPipelineResult) $($await)*
            }

            #[$test]
            $($async)? fn transaction_ignores_pipeline_error() -> Result<(), Error> {
                run(Context::TransactionIgnoresPipelineError) $($await)*
            }
        }
    };
}

runtime_tests!(sync_pipeline, sync, test, [], []);
runtime_tests!(tokio_pipeline, tokio, tokio::test, [async], [.await]);
runtime_tests!(compio_pipeline, compio, compio::test, [async], [.await]);
