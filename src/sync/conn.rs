//! Synchronous PostgreSQL connection.

#[cfg(test)]
#[path = "conn_tests.rs"]
mod tests;

use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use crate::buffer_pool::PooledBufferSet;
use crate::consts::SERVER_CONNECTION_PHASE_MESSAGE_LENGTH;
use crate::conversion::{ToParams, TypeRegistry};
use crate::error::{Error, Result};
use crate::handler::{
    AsyncMessageHandler, DropHandler, ExtendedHandler, FirstRowHandler, SimpleHandler,
};
use crate::object_id::{next_object_id, next_object_ids};
use crate::opts::Opts;
use crate::protocol::backend::{BackendKeyData, RawMessage};
use crate::protocol::frontend::write_terminate;
use crate::protocol::types::TransactionStatus;
use crate::reported_parameters::ReportedParameters;
use crate::state::action::{Action, AsyncMessage};
use crate::state::connection::ConnectionStateMachine;
use crate::state::extended::{
    BindStateMachine, ExtendedQueryStateMachine, PreparedStatement, SyncStateMachine,
};
use crate::state::simple_query::SimpleQueryStateMachine;
use crate::state::{StateMachine, merge_handler_error};
use crate::statement::{IntoStatement, Statement};
use crate::type_registry::{CatalogRow, TypeNames};

use super::stream::Stream;
use super::unnamed_portal::UnnamedPortal;

/// Synchronous PostgreSQL connection.
pub struct Conn {
    pub(crate) stream: Stream,
    pub(crate) buffer_set: PooledBufferSet,
    backend_key: Option<BackendKeyData>,
    server_params: ReportedParameters,
    pub(crate) transaction_status: TransactionStatus,
    pub(crate) is_broken: bool,
    pub(crate) client_connection_id: u64,
    async_message_handler: Option<Box<dyn AsyncMessageHandler>>,
    pub(crate) type_registry: Arc<TypeRegistry>,
}

impl Conn {
    /// Connect to a PostgreSQL server.
    pub fn new<O: TryInto<Opts>>(opts: O) -> Result<Self>
    where
        Error: From<O::Error>,
    {
        let opts = opts.try_into()?;

        let stream = if let Some(socket_path) = &opts.socket {
            #[cfg(unix)]
            {
                Stream::unix(UnixStream::connect(socket_path)?)
            }
            #[cfg(not(unix))]
            {
                let _ = socket_path;
                return Err(Error::InvalidOpts(
                    "Unix sockets are not supported on this platform".into(),
                ));
            }
        } else {
            if opts.host.is_empty() {
                return Err(Error::InvalidOpts("host is empty".into()));
            }
            let addr = format!("{}:{}", opts.host, opts.port);
            let tcp = TcpStream::connect(&addr)?;
            tcp.set_nodelay(true)?;
            opts.set_tcp_keepalive(&tcp)?;
            Stream::tcp(tcp)
        };

        Self::new_with_stream(stream, opts)
    }

    /// Connect using an existing stream.
    pub fn new_with_stream(mut stream: Stream, options: Opts) -> Result<Self> {
        let mut buffer_set = options.buffer_pool.get_buffer_set();
        let mut state_machine = ConnectionStateMachine::new(&options, cfg!(feature = "sync-tls"));

        // Drive the connection state machine
        let transaction_status = loop {
            match state_machine.step(&mut buffer_set)? {
                Action::WriteAndReadByte => {
                    stream.write_all(&buffer_set.write_buffer)?;
                    stream.flush()?;
                    let byte = stream.read_u8()?;
                    state_machine.set_ssl_response(byte);
                }
                Action::ReadMessage => {
                    stream.read_message(
                        &mut buffer_set,
                        Some(SERVER_CONNECTION_PHASE_MESSAGE_LENGTH),
                    )?;
                }
                Action::Write => {
                    stream.write_all(&buffer_set.write_buffer)?;
                    stream.flush()?;
                }
                Action::WriteAndReadMessage => {
                    stream.write_all(&buffer_set.write_buffer)?;
                    stream.flush()?;
                    stream.read_message(
                        &mut buffer_set,
                        Some(SERVER_CONNECTION_PHASE_MESSAGE_LENGTH),
                    )?;
                }
                Action::TlsHandshake => {
                    #[cfg(feature = "sync-tls")]
                    {
                        let config = crate::tls::client_config(&options)?;
                        stream = stream.upgrade_to_tls(&options.host, config)?;
                        if let Some(tls_server_end_point) = stream.tls_server_end_point() {
                            state_machine.set_tls_server_end_point(tls_server_end_point);
                        }
                    }
                    #[cfg(not(feature = "sync-tls"))]
                    {
                        return Err(Error::ProtocolBug(
                            "TLS requested but sync-tls feature not enabled".into(),
                        ));
                    }
                }
                Action::ScramStep => {
                    let scram_step = state_machine.take_scram_step()?;
                    state_machine.finish_scram_step(scram_step.run()?);
                }
                #[cfg(feature = "auth-gss")]
                Action::GssStep => {
                    let gss_step = state_machine.take_gss_step()?;
                    state_machine.finish_gss_step(gss_step.run()?);
                }
                Action::HandleAsyncMessageAndReadMessage(_) => {
                    // Ignore async messages during startup, read next message
                    stream.read_message(
                        &mut buffer_set,
                        Some(SERVER_CONNECTION_PHASE_MESSAGE_LENGTH),
                    )?;
                }
                Action::NonFatalError(_) => {
                    return Err(Error::ProtocolBug(
                        "unexpected server error during connection startup".into(),
                    ));
                }
                Action::ReadyForQuery(transaction_status) => break transaction_status,
                Action::Finished => {
                    return Err(Error::ProtocolBug(
                        "Unexpected Finished in connection state machine".into(),
                    ));
                }
            }
        };

        let conn = Self {
            stream,
            buffer_set,
            backend_key: state_machine.backend_key().cloned(),
            server_params: state_machine.take_server_params(),
            transaction_status,
            is_broken: false,
            client_connection_id: next_object_id(),
            async_message_handler: None,
            type_registry: Arc::clone(&options.type_registry),
        };

        // Upgrade to Unix socket if connected via TCP to loopback
        #[cfg(unix)]
        let conn = if options.upgrade_to_unix_socket && conn.stream.is_tcp_loopback() {
            conn.try_upgrade_to_unix_socket(&options)?
        } else {
            conn
        };

        Ok(conn)
    }

    /// Try to upgrade to Unix socket connection.
    /// Returns upgraded conn on success, original conn on failure.
    #[cfg(unix)]
    fn try_upgrade_to_unix_socket(mut self, opts: &Opts) -> Result<Self> {
        // Query unix_socket_directories from server
        let mut handler = FirstRowHandler::<(String,)>::new();
        if let Err(error) = self.query("SHOW unix_socket_directories", &mut handler) {
            if self.is_broken {
                return Err(error);
            }
            return Ok(self);
        }

        let socket_dir = match handler.into_row() {
            Some((dirs,)) => {
                // May contain multiple directories, use the first one
                match dirs.split(',').next() {
                    Some(d) if !d.trim().is_empty() => d.trim().to_string(),
                    _ => return Ok(self),
                }
            }
            None => return Ok(self),
        };

        // Build socket path: {directory}/.s.PGSQL.{port}
        let socket_path = format!("{}/.s.PGSQL.{}", socket_dir, opts.port);

        // Connect via Unix socket
        let unix_stream = match UnixStream::connect(&socket_path) {
            Ok(s) => s,
            Err(_) => return Ok(self),
        };

        // Create new connection over Unix socket
        let mut opts_unix = opts.clone();
        opts_unix.upgrade_to_unix_socket = false;

        match Self::new_with_stream(Stream::unix(unix_stream), opts_unix) {
            Ok(new_conn) => Ok(new_conn),
            Err(_) => Ok(self),
        }
    }

    /// Get the backend key data for query cancellation.
    pub fn backend_key(&self) -> Option<&BackendKeyData> {
        self.backend_key.as_ref()
    }

    /// Get the connection ID (backend process ID).
    ///
    /// Returns 0 if the backend key data is not available.
    pub fn connection_id(&self) -> u32 {
        self.backend_key.as_ref().map_or(0, |k| k.process_id())
    }

    /// Get server parameters.
    pub fn server_params(&self) -> &ReportedParameters {
        &self.server_params
    }

    /// Get the current transaction status.
    pub fn transaction_status(&self) -> TransactionStatus {
        self.transaction_status
    }

    /// Check if currently in a transaction.
    pub fn in_transaction(&self) -> bool {
        self.transaction_status.in_transaction()
    }

    /// Check if the connection is broken.
    pub fn is_broken(&self) -> bool {
        self.is_broken
    }

    fn mark_broken_on_drop<'a>(
        &'a mut self,
    ) -> Result<std::mem::DropGuard<&'a mut Self, impl FnOnce(&'a mut Self)>> {
        match self.is_broken {
            true => Err(Error::ConnectionBroken),
            false => Ok(std::mem::DropGuard::new(self, |conn: &'a mut Self| {
                conn.is_broken = true
            })),
        }
    }

    /// Generate the next unique portal name.
    pub(crate) fn next_portal_name(&mut self) -> String {
        format!("_zero_p_{}", next_object_id())
    }

    pub(crate) fn discard_all(&mut self) -> Result<()> {
        self.query_drop("DISCARD ALL")?;
        self.client_connection_id = next_object_id();
        Ok(())
    }

    /// Create a named portal by binding a statement.
    ///
    /// Used internally by Transaction::exec_portal.
    pub(crate) fn create_named_portal<S: IntoStatement, P: ToParams>(
        &mut self,
        portal_name: &str,
        statement: S,
        params: &P,
    ) -> Result<()> {
        // Create bind state machine for named portal
        let mut state_machine = BindStateMachine::bind(
            &mut self.buffer_set,
            portal_name,
            statement
                .into_statement()
                .check_client_connection_id(self.client_connection_id)?,
            params,
            &self.type_registry,
        )?;

        // Drive the state machine to completion (ParseComplete + BindComplete)
        self.drive(&mut state_machine)?;

        Ok(())
    }

    pub fn set_type_registry(&mut self, type_registry: Arc<TypeRegistry>) {
        self.type_registry = type_registry;
    }

    pub fn type_registry(&self) -> &TypeRegistry {
        &self.type_registry
    }

    pub fn load_all_types(&mut self) -> Result<TypeRegistry> {
        let catalog_rows: Vec<CatalogRow> = self.exec_collect(TypeRegistry::LOAD_ALL_SQL, ())?;
        TypeRegistry::from_catalog(catalog_rows)
    }

    pub fn load_types(&mut self, names: &[&str]) -> Result<TypeRegistry> {
        let catalog_rows: Vec<CatalogRow> =
            self.exec_collect(TypeRegistry::LOAD_NAMED_SQL, (TypeNames(names),))?;
        TypeRegistry::from_catalog(catalog_rows)
    }

    /// Set the async message handler.
    ///
    /// The handler is called when the server sends asynchronous messages:
    /// - `Notification` - from LISTEN/NOTIFY
    /// - `Notice` - warnings and informational messages
    /// - `ParameterChanged` - server parameter updates
    pub fn set_async_message_handler<H: AsyncMessageHandler + 'static>(&mut self, handler: H) {
        self.async_message_handler = Some(Box::new(handler));
    }

    /// Remove the async message handler.
    pub fn clear_async_message_handler(&mut self) {
        self.async_message_handler = None;
    }

    fn handle_async_message(&mut self, async_message: AsyncMessage) {
        if let Some(handler) = &mut self.async_message_handler {
            handler.handle(&async_message);
        }
        if let AsyncMessage::ParameterChanged { name, value } = async_message {
            self.server_params.set(name, value);
        }
    }

    pub(crate) fn handle_raw_async_message(&mut self) -> Result<()> {
        let msg = RawMessage::new(self.buffer_set.type_byte, &self.buffer_set.read_buffer);
        let async_message = AsyncMessage::parse(&msg)?;
        self.handle_async_message(async_message);
        Ok(())
    }

    /// Run a pipeline of batched queries.
    ///
    /// This provides automatic cleanup of the pipeline on exit, ensuring
    /// the connection is left in a valid state even if the closure fails.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let stmt = conn.prepare("INSERT INTO users (name) VALUES ($1) RETURNING id")?;
    ///
    /// let (id1, id2) = conn.pipeline(|p| {
    ///     p.exec(&stmt, ("alice",))?;
    ///     p.exec(&stmt, ("bob",))?;
    ///     p.sync()?;
    ///
    ///     let id1: Option<(i32,)> = p.read_first()?;
    ///     let id2: Option<(i32,)> = p.read_first()?;
    ///     Ok::<_, Error>((id1, id2))
    /// })?;
    /// ```
    pub fn pipeline<'stmt, T, F, E>(&mut self, f: F) -> std::result::Result<T, E>
    where
        F: FnOnce(&mut super::pipeline::Pipeline<'_, 'stmt>) -> std::result::Result<T, E>,
        E: From<Error>,
    {
        let mut pipeline = std::mem::DropGuard::new(
            super::pipeline::Pipeline::new_inner(self),
            |mut pipeline| {
                pipeline.mark_broken();
            },
        );
        let result = f(&mut pipeline);
        pipeline.cleanup();
        drop(std::mem::DropGuard::dismiss(pipeline));
        result
    }

    /// Ping the server with an empty query to check connection aliveness.
    pub fn ping(&mut self) -> Result<()> {
        self.query_drop("")?;
        Ok(())
    }

    /// Drive a state machine to completion.
    #[cfg(feature = "lowlevel")]
    pub fn drive<S: StateMachine>(&mut self, state_machine: &mut S) -> Result<()> {
        self.drive_state_machine(state_machine)
    }

    #[cfg(not(feature = "lowlevel"))]
    pub(crate) fn drive<S: StateMachine>(&mut self, state_machine: &mut S) -> Result<()> {
        self.drive_state_machine(state_machine)
    }

    pub(crate) fn drive_while_writing<S: StateMachine>(
        &mut self,
        state_machine: &mut S,
        write_pos: &mut usize,
    ) -> Result<()> {
        self.drive_state_machine_while_writing(state_machine, Some(write_pos))
    }

    #[cfg(feature = "lowlevel")]
    pub fn buffer_set_and_type_registry(&mut self) -> (&mut crate::BufferSet, &TypeRegistry) {
        (&mut self.buffer_set, &self.type_registry)
    }

    fn drive_state_machine<S: StateMachine>(&mut self, state_machine: &mut S) -> Result<()> {
        self.drive_state_machine_while_writing(state_machine, None)
    }

    fn drive_state_machine_while_writing<S: StateMachine>(
        &mut self,
        state_machine: &mut S,
        mut write_pos: Option<&mut usize>,
    ) -> Result<()> {
        let mut guard = self.mark_broken_on_drop()?;
        let conn: &mut Self = &mut guard;
        let mut pending_error: Option<Error> = None;
        loop {
            let action = state_machine.step(&mut conn.buffer_set, &conn.type_registry)?;

            match action {
                Action::WriteAndReadByte => {
                    return Err(Error::ProtocolBug(
                        "Unexpected WriteAndReadByte in query state machine".into(),
                    ));
                }
                Action::ReadMessage => {
                    read_next_message(
                        &mut conn.stream,
                        &mut conn.buffer_set,
                        write_pos.as_deref_mut(),
                    )?;
                }
                Action::Write => {
                    conn.stream.write_all(&conn.buffer_set.write_buffer)?;
                    conn.stream.flush()?;
                }
                Action::WriteAndReadMessage => {
                    conn.stream.write_all(&conn.buffer_set.write_buffer)?;
                    conn.stream.flush()?;
                    read_next_message(
                        &mut conn.stream,
                        &mut conn.buffer_set,
                        write_pos.as_deref_mut(),
                    )?;
                }
                Action::TlsHandshake => {
                    return Err(Error::ProtocolBug(
                        "Unexpected TlsHandshake in query state machine".into(),
                    ));
                }
                Action::ScramStep => {
                    return Err(Error::ProtocolBug(
                        "Unexpected ScramStep in query state machine".into(),
                    ));
                }
                #[cfg(feature = "auth-gss")]
                Action::GssStep => {
                    return Err(Error::ProtocolBug(
                        "Unexpected GssStep in query state machine".into(),
                    ));
                }
                Action::HandleAsyncMessageAndReadMessage(async_msg) => {
                    conn.handle_async_message(async_msg);
                    read_next_message(
                        &mut conn.stream,
                        &mut conn.buffer_set,
                        write_pos.as_deref_mut(),
                    )?;
                }
                Action::NonFatalError(error) => {
                    pending_error.get_or_insert(error);
                    read_next_message(
                        &mut conn.stream,
                        &mut conn.buffer_set,
                        write_pos.as_deref_mut(),
                    )?;
                }
                Action::ReadyForQuery(transaction_status) => {
                    conn.transaction_status = transaction_status;
                    std::mem::DropGuard::dismiss(guard);
                    break;
                }
                Action::Finished => {
                    std::mem::DropGuard::dismiss(guard);
                    break;
                }
            }
        }
        match pending_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Execute a simple query with a handler.
    pub fn query<H: SimpleHandler>(
        &mut self,
        sql: &str,
        handler: &mut H,
    ) -> std::result::Result<(), H::Error> {
        let mut state_machine = SimpleQueryStateMachine::new(handler, &mut self.buffer_set, sql)?;
        let result = self.drive(&mut state_machine);
        merge_handler_error(result, state_machine.take_handler_error())
    }

    /// Execute a simple query and discard results.
    pub fn query_drop(&mut self, sql: &str) -> Result<Option<u64>> {
        let mut handler = DropHandler::new();
        self.query(sql, &mut handler)?;
        Ok(handler.rows_affected())
    }

    /// Execute a simple query and collect typed rows.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let rows: Vec<(i32, String)> = conn.query_typed("SELECT id, name FROM users")?;
    /// for (id, name) in rows {
    ///     println!("{}: {}", id, name);
    /// }
    /// ```
    pub fn query_collect<T: for<'a> crate::conversion::FromRow<'a>>(
        &mut self,
        sql: &str,
    ) -> Result<Vec<T>> {
        let mut handler = crate::handler::CollectHandler::<T>::new();
        self.query(sql, &mut handler)?;
        Ok(handler.into_rows())
    }

    /// Execute a simple query and return the first typed row.
    pub fn query_first<T: for<'a> crate::conversion::FromRow<'a>>(
        &mut self,
        sql: &str,
    ) -> Result<Option<T>> {
        let mut handler = crate::handler::FirstRowHandler::<T>::new();
        self.query(sql, &mut handler)?;
        Ok(handler.into_row())
    }

    /// Execute a simple query and call a closure for each row.
    ///
    /// # Example
    ///
    /// ```ignore
    /// conn.query_foreach("SELECT id, name FROM users", |row: (i32, String)| {
    ///     println!("{}: {}", row.0, row.1);
    ///     Ok::<_, Error>(())
    /// })?;
    /// ```
    ///
    /// The closure can return an error to stop iteration early.
    pub fn query_foreach<T, F, E>(&mut self, sql: &str, f: F) -> std::result::Result<(), E>
    where
        T: for<'a> crate::conversion::FromRow<'a>,
        E: From<Error>,
        F: FnMut(T) -> std::result::Result<(), E>,
    {
        let mut handler = crate::handler::ForEachHandler::<T, F>::new(f);
        self.query(sql, &mut handler)
    }

    /// Close the connection gracefully.
    pub fn close(mut self) -> Result<()> {
        self.buffer_set.write_buffer.clear();
        write_terminate(&mut self.buffer_set.write_buffer);
        self.stream.write_all(&self.buffer_set.write_buffer)?;
        self.stream.flush()?;
        Ok(())
    }

    // === Extended Query Protocol ===

    /// Prepare a statement using the extended query protocol.
    pub fn prepare(&mut self, query: &str) -> Result<PreparedStatement> {
        self.prepare_typed(query, &[])
    }

    /// Prepare multiple statements in a single round-trip.
    ///
    /// This is more efficient than calling `prepare()` multiple times when you
    /// need to prepare several statements, as it batches the network communication.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let stmts = conn.prepare_batch(&[
    ///     "SELECT id, name FROM users WHERE id = $1",
    ///     "INSERT INTO users (name) VALUES ($1) RETURNING id",
    ///     "UPDATE users SET name = $1 WHERE id = $2",
    /// ])?;
    ///
    /// // Use stmts[0], stmts[1], stmts[2]...
    /// ```
    pub fn prepare_batch(&mut self, queries: &[&str]) -> Result<Vec<PreparedStatement>> {
        if queries.is_empty() {
            return Ok(Vec::new());
        }

        let start_idx = next_object_ids(queries.len() as u64);

        self.prepare_batch_inner(queries, start_idx)
    }

    fn prepare_batch_inner(
        &mut self,
        queries: &[&str],
        start_idx: u64,
    ) -> Result<Vec<PreparedStatement>> {
        use crate::state::batch_prepare::BatchPrepareStateMachine;

        let mut state_machine = BatchPrepareStateMachine::new(
            &mut self.buffer_set,
            queries,
            start_idx,
            self.client_connection_id,
        )?;

        self.drive(&mut state_machine)?;

        Ok(state_machine.take_statements())
    }

    /// Prepare a statement with explicit parameter types.
    pub fn prepare_typed(&mut self, query: &str, param_oids: &[u32]) -> Result<PreparedStatement> {
        let idx = next_object_id();
        let result = self.prepare_inner(idx, query, param_oids);
        if let Err(e) = &result
            && e.is_connection_broken()
        {
            self.is_broken = true;
        }
        result
    }

    fn prepare_inner(
        &mut self,
        idx: u64,
        query: &str,
        param_oids: &[u32],
    ) -> Result<PreparedStatement> {
        let mut handler = DropHandler::new();
        let mut state_machine = ExtendedQueryStateMachine::prepare(
            &mut handler,
            &mut self.buffer_set,
            idx,
            self.client_connection_id,
            query,
            param_oids,
        )?;
        self.drive(&mut state_machine)?;
        state_machine
            .take_prepared_statement()
            .ok_or_else(|| Error::ProtocolBug("No prepared statement".into()))
    }

    /// Execute a statement with a handler.
    ///
    /// The statement can be either:
    /// - A `&PreparedStatement` returned from `prepare()`
    /// - A raw SQL `&str` for one-shot execution
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Using prepared statement
    /// let stmt = conn.prepare("SELECT $1::int")?;
    /// conn.exec(&stmt, (42,), &mut handler)?;
    ///
    /// // Using raw SQL
    /// conn.exec("SELECT $1::int", (42,), &mut handler)?;
    /// ```
    pub fn exec<S: IntoStatement, P: ToParams, H: ExtendedHandler>(
        &mut self,
        statement: S,
        params: P,
        handler: &mut H,
    ) -> std::result::Result<(), H::Error> {
        let mut state_machine = ExtendedQueryStateMachine::execute(
            handler,
            &mut self.buffer_set,
            statement
                .into_statement()
                .check_client_connection_id(self.client_connection_id)?,
            &params,
            &self.type_registry,
        )?;
        let result = self.drive(&mut state_machine);
        merge_handler_error(result, state_machine.take_handler_error())
    }

    /// Execute a statement and discard results.
    ///
    /// The statement can be either a `&PreparedStatement` or a raw SQL `&str`.
    pub fn exec_drop<S: IntoStatement, P: ToParams>(
        &mut self,
        statement: S,
        params: P,
    ) -> Result<Option<u64>> {
        let mut handler = DropHandler::new();
        self.exec(statement, params, &mut handler)?;
        Ok(handler.rows_affected())
    }

    /// Execute a statement and collect typed rows.
    ///
    /// The statement can be either a `&PreparedStatement` or a raw SQL `&str`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let stmt = conn.prepare("SELECT id, name FROM users WHERE id = $1")?;
    /// let rows: Vec<(i32, String)> = conn.exec_collect(&stmt, (42,))?;
    ///
    /// // Or with raw SQL:
    /// let rows: Vec<(i32, String)> = conn.exec_collect("SELECT id, name FROM users", ())?;
    /// ```
    pub fn exec_collect<
        T: for<'a> crate::conversion::FromRow<'a>,
        S: IntoStatement,
        P: ToParams,
    >(
        &mut self,
        statement: S,
        params: P,
    ) -> Result<Vec<T>> {
        let mut handler = crate::handler::CollectHandler::<T>::new();
        self.exec(statement, params, &mut handler)?;
        Ok(handler.into_rows())
    }

    /// Execute a statement and return the first typed row.
    ///
    /// The statement can be either a `&PreparedStatement` or a raw SQL `&str`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let stmt = conn.prepare("SELECT id, name FROM users WHERE id = $1")?;
    /// let row: Option<(i32, String)> = conn.exec_first(&stmt, (42,))?;
    ///
    /// // Or with raw SQL:
    /// let row: Option<(i32, String)> = conn.exec_first("SELECT id, name FROM users LIMIT 1", ())?;
    /// ```
    pub fn exec_first<T: for<'a> crate::conversion::FromRow<'a>, S: IntoStatement, P: ToParams>(
        &mut self,
        statement: S,
        params: P,
    ) -> Result<Option<T>> {
        let mut handler = crate::handler::FirstRowHandler::<T>::new();
        self.exec(statement, params, &mut handler)?;
        Ok(handler.into_row())
    }

    /// Execute a statement and call a closure for each row.
    ///
    /// The statement can be either a `&PreparedStatement` or a raw SQL `&str`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let stmt = conn.prepare("SELECT id, name FROM users")?;
    /// conn.exec_foreach(&stmt, (), |row: (i32, String)| {
    ///     println!("{}: {}", row.0, row.1);
    ///     Ok::<_, Error>(())
    /// })?;
    /// ```
    ///
    /// The closure can return an error to stop iteration early.
    pub fn exec_foreach<T, S, P, F, E>(
        &mut self,
        statement: S,
        params: P,
        f: F,
    ) -> std::result::Result<(), E>
    where
        T: for<'a> crate::conversion::FromRow<'a>,
        S: IntoStatement,
        P: ToParams,
        E: From<Error>,
        F: FnMut(T) -> std::result::Result<(), E>,
    {
        let mut handler = crate::handler::ForEachHandler::<T, F>::new(f);
        self.exec(statement, params, &mut handler)
    }

    /// Execute a statement and call a closure for each row using zero-copy decoding.
    ///
    /// Unlike `exec_foreach`, this method uses `RefFromRow` to decode rows as zero-copy
    /// references directly into the buffer. The closure receives a reference to the
    /// decoded struct.
    ///
    /// The statement can be either a `&PreparedStatement` or a raw SQL `&str`.
    ///
    /// # Requirements
    ///
    /// - The row type must derive `RefFromRow`
    /// - The struct must have `#[repr(C, packed)]`
    /// - All fields must use `LengthPrefixed<T>` with big-endian types (e.g., `LengthPrefixed<I64BE>`)
    /// - All columns must be `NOT NULL`
    ///
    /// # Example
    ///
    /// ```ignore
    /// use zero_postgres::conversion::ref_row::{RefFromRow, LengthPrefixed, I64BE, I32BE};
    /// use zerocopy::{FromBytes, Immutable, KnownLayout};
    ///
    /// #[derive(FromBytes, KnownLayout, Immutable, RefFromRow)]
    /// #[repr(C, packed)]
    /// struct UserStats {
    ///     user_id: LengthPrefixed<I64BE>,
    ///     login_count: LengthPrefixed<I32BE>,
    /// }
    ///
    /// conn.exec_foreach_ref::<UserStats, _, _, _, Error>(&stmt, (), |row| {
    ///     println!("user_id: {}", row.user_id.get().get());
    ///     Ok(())
    /// })?;
    /// ```
    pub fn exec_foreach_ref<T, S, P, F, E>(
        &mut self,
        statement: S,
        params: P,
        f: F,
    ) -> std::result::Result<(), E>
    where
        T: for<'a> crate::conversion::ref_row::RefFromRow<'a>,
        S: IntoStatement,
        P: ToParams,
        E: From<Error>,
        F: for<'a> FnMut(&'a T) -> std::result::Result<(), E>,
    {
        let mut handler = crate::handler::ForEachRefHandler::<T, F>::new(f);
        self.exec(statement, params, &mut handler)
    }

    /// Execute a statement with multiple parameter sets in a batch.
    ///
    /// This is more efficient than calling `exec_drop` multiple times as it
    /// batches the network communication. The statement is parsed once (if raw SQL)
    /// and then bound/executed for each parameter set.
    ///
    /// Parameters are processed in chunks (default 1000) to avoid overwhelming
    /// the server with too many pending operations.
    ///
    /// The statement can be either:
    /// - A `&PreparedStatement` returned from `prepare()`
    /// - A raw SQL `&str` for one-shot execution
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Using prepared statement
    /// let stmt = conn.prepare("INSERT INTO users (name, age) VALUES ($1, $2)")?;
    /// conn.exec_batch(&stmt, &[
    ///     ("alice", 30),
    ///     ("bob", 25),
    ///     ("charlie", 35),
    /// ])?;
    ///
    /// // Using raw SQL
    /// conn.exec_batch("INSERT INTO users (name, age) VALUES ($1, $2)", &[
    ///     ("alice", 30),
    ///     ("bob", 25),
    /// ])?;
    /// ```
    pub fn exec_batch<S: IntoStatement, P: ToParams>(
        &mut self,
        statement: S,
        params_list: &[P],
    ) -> Result<()> {
        self.exec_batch_chunked(statement, params_list, 1000)
    }

    /// Execute a statement with multiple parameter sets in a batch with custom chunk size.
    ///
    /// Same as `exec_batch` but allows specifying the chunk size for batching.
    pub fn exec_batch_chunked<S: IntoStatement, P: ToParams>(
        &mut self,
        statement: S,
        params_list: &[P],
        chunk_size: usize,
    ) -> Result<()> {
        self.exec_batch_inner(statement, params_list, chunk_size)
    }

    fn exec_batch_inner<S: IntoStatement, P: ToParams>(
        &mut self,
        statement: S,
        params_list: &[P],
        chunk_size: usize,
    ) -> Result<()> {
        use crate::protocol::frontend::{write_bind, write_execute, write_parse, write_sync};
        use crate::state::extended::BatchStateMachine;

        if params_list.is_empty() {
            return Ok(());
        }

        let chunk_size = chunk_size.max(1);
        let statement = statement
            .into_statement()
            .check_client_connection_id(self.client_connection_id)?;

        let (param_oids, stmt_name) = match statement {
            Statement::Sql(_) => (
                params_list[0].natural_oids(&self.type_registry)?,
                String::new(),
            ),
            Statement::Prepared(stmt) => (stmt.param_oids.clone(), stmt.wire_name()),
        };

        for chunk in params_list.chunks(chunk_size) {
            let types = &self.type_registry;
            self.buffer_set.write_buffer.clear();

            // For raw SQL, send Parse each chunk (reuses unnamed statement)
            if let Statement::Sql(sql) = &statement {
                write_parse(&mut self.buffer_set.write_buffer, "", sql, &param_oids)?;
            }

            // Write Bind + Execute for each param set
            for params in chunk {
                let effective_stmt_name = if matches!(statement, Statement::Sql(_)) {
                    ""
                } else {
                    &stmt_name
                };
                write_bind(
                    &mut self.buffer_set.write_buffer,
                    "",
                    effective_stmt_name,
                    params,
                    &param_oids,
                    types,
                )?;
                write_execute(&mut self.buffer_set.write_buffer, "", 0)?;
            }

            // Send Sync
            write_sync(&mut self.buffer_set.write_buffer);

            // Drive state machine
            let mut state_machine = BatchStateMachine::new(matches!(statement, Statement::Sql(_)));
            self.drive(&mut state_machine)?;
        }

        Ok(())
    }

    /// Close a prepared statement.
    pub fn close_statement(&mut self, stmt: &PreparedStatement) -> Result<()> {
        stmt.check_client_connection_id(self.client_connection_id)?;
        self.close_statement_inner(&stmt.wire_name())
    }

    fn close_statement_inner(&mut self, name: &str) -> Result<()> {
        let mut handler = DropHandler::new();
        let mut state_machine =
            ExtendedQueryStateMachine::close_statement(&mut handler, &mut self.buffer_set, name)?;
        self.drive(&mut state_machine)
    }

    /// Transactions ensure a group of operations either all succeed (commit) or all fail (rollback).
    ///
    /// # Implicit Commit/Rollback
    ///
    /// ```
    /// use zero_postgres::Error;
    /// use zero_postgres::sync::Conn;
    ///
    /// # fn example(conn: &mut Conn) -> zero_postgres::Result<()> {
    /// conn.transaction(|conn, _tx| {
    ///     conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",))?;
    ///     conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Bob",))?;
    ///     Ok::<_, Error>(())
    /// })?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// If the closure returns `Ok`, the transaction is automatically committed.\
    /// If the closure returns `Err`, the transaction is automatically rolled back.
    ///
    /// # Explicit Commit/Rollback
    ///
    /// Use `tx.commit()` or `tx.rollback()` for explicit control:
    ///
    /// ```
    /// # fn example(conn: &mut zero_postgres::sync::Conn, some_condition: bool) -> zero_postgres::Result<()> {
    /// conn.transaction(|conn, tx| {
    ///     conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",))?;
    ///
    ///     if some_condition {
    ///         tx.commit(conn)
    ///     } else {
    ///         tx.rollback(conn)
    ///     }
    /// })?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Nested Transactions
    ///
    /// Nested transactions are not supported. Calling `transaction` while already in a transaction returns `Error::InvalidUsage`.
    ///
    /// # Async Transactions
    ///
    /// For async connections, use async closures:
    ///
    /// ```ignore
    /// use zero_postgres::tokio::Conn;
    ///
    /// conn.transaction(async |conn, _tx| {
    ///     conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",)).await?;
    ///     Ok::<_, Error>(())
    /// }).await?;
    /// ```
    ///
    /// # Return Value
    ///
    /// | Case | `transaction` returns |
    /// |---|---|
    /// | The closure returns `Ok(r)` and the implicit `COMMIT` succeeds | `Ok(r)` |
    /// | The closure returns `Ok(r)` and the implicit `COMMIT` fails | The `Err` from the implicit `COMMIT` |
    /// | The closure returns `Err(e)` | `Err(e)` |
    /// | The closure ignores the error of a failed query and returns `Ok(r)` | `Ok(r)`, but the server rolls the transaction back |
    pub fn transaction<F, R, E>(&mut self, f: F) -> std::result::Result<R, E>
    where
        F: FnOnce(&mut Conn, super::transaction::Transaction) -> std::result::Result<R, E>,
        E: From<Error>,
    {
        if self.in_transaction() {
            return Err(Error::InvalidUsage("nested transactions are not supported".into()).into());
        }

        self.query_drop("BEGIN")?;

        let tx = super::transaction::Transaction::new(self.connection_id());
        let mut guard = self.mark_broken_on_drop()?;
        let conn: &mut Self = &mut guard;
        let result = f(conn, tx);
        std::mem::DropGuard::dismiss(guard);

        // If still in a transaction (not committed or rolled back explicitly)
        if self.in_transaction() {
            match &result {
                Ok(_) => {
                    // Clean exit with Ok - commit the transaction
                    self.query_drop("COMMIT")?;
                }
                Err(_) => {
                    // Exit with error - rollback the transaction
                    // Ignore rollback errors to preserve original error
                    let _ = self.query_drop("ROLLBACK");
                }
            }
        }

        result
    }

    // === Low-level Extended Query Protocol ===

    /// Execute a statement with iterative row fetching using a portal.
    ///
    /// Creates an unnamed portal and passes it to the closure. The closure can
    /// call `portal.exec(n, handler)` multiple times to retrieve rows in batches.
    /// Sync is called after the closure returns to end the implicit transaction.
    ///
    /// The statement can be either:
    /// - A `&PreparedStatement` returned from `prepare()`
    /// - A raw SQL `&str` for one-shot execution
    ///
    /// # Example
    /// ```ignore
    /// // Using prepared statement
    /// let stmt = conn.prepare("SELECT * FROM users")?;
    /// conn.exec_portal(&stmt, (), |portal| {
    ///     while portal.exec(100, &mut handler)? {
    ///         // process handler.into_rows()...
    ///     }
    ///     Ok::<_, Error>(())
    /// })?;
    ///
    /// // Using raw SQL
    /// conn.exec_portal("SELECT * FROM users", (), |portal| {
    ///     while portal.exec(100, &mut handler)? {
    ///         // process handler.into_rows()...
    ///     }
    ///     Ok::<_, Error>(())
    /// })?;
    /// ```
    pub fn exec_portal<S: IntoStatement, P, F, T, E>(
        &mut self,
        statement: S,
        params: P,
        f: F,
    ) -> std::result::Result<T, E>
    where
        P: ToParams,
        F: FnOnce(&mut UnnamedPortal<'_>) -> std::result::Result<T, E>,
        E: From<Error>,
    {
        self.exec_portal_inner(statement, &params, f)
    }

    fn exec_portal_inner<S: IntoStatement, P, F, T, E>(
        &mut self,
        statement: S,
        params: &P,
        f: F,
    ) -> std::result::Result<T, E>
    where
        P: ToParams,
        F: FnOnce(&mut UnnamedPortal<'_>) -> std::result::Result<T, E>,
        E: From<Error>,
    {
        // Create bind state machine for unnamed portal
        let mut state_machine = BindStateMachine::bind(
            &mut self.buffer_set,
            "",
            statement
                .into_statement()
                .check_client_connection_id(self.client_connection_id)?,
            params,
            &self.type_registry,
        )?;

        // Drive the state machine to completion (ParseComplete + BindComplete)
        self.drive(&mut state_machine)?;
        let mut guard = self.mark_broken_on_drop()?;
        let conn: &mut Self = &mut guard;

        // Execute closure with portal handle
        let mut portal = UnnamedPortal { conn };
        let result = f(&mut portal);

        // Always sync to end implicit transaction (even on error)
        let sync_result = portal.conn.drive(&mut SyncStateMachine::new());
        std::mem::DropGuard::dismiss(guard);

        // Return closure result, or sync error if closure succeeded but sync failed
        match (result, sync_result) {
            (Ok(v), Ok(())) => Ok(v),
            (Err(e), _) => Err(e),
            (Ok(_), Err(e)) => Err(e.into()),
        }
    }

    /// Low-level close portal: send Close(Portal) and receive CloseComplete.
    pub fn lowlevel_close_portal(&mut self, portal: &str) -> Result<()> {
        self.lowlevel_close_portal_inner(portal)
    }

    fn lowlevel_close_portal_inner(&mut self, portal: &str) -> Result<()> {
        use crate::protocol::backend::{CloseComplete, ErrorResponse, RawMessage, msg_type};
        use crate::protocol::frontend::{write_close_portal, write_flush};

        self.buffer_set.write_buffer.clear();
        write_close_portal(&mut self.buffer_set.write_buffer, portal)?;
        write_flush(&mut self.buffer_set.write_buffer);

        let mut guard = self.mark_broken_on_drop()?;
        let conn: &mut Self = &mut guard;
        conn.stream.write_all(&conn.buffer_set.write_buffer)?;
        conn.stream.flush()?;

        loop {
            conn.stream.read_message(&mut conn.buffer_set, None)?;
            let type_byte = conn.buffer_set.type_byte;

            if RawMessage::is_async_type(type_byte) {
                conn.handle_raw_async_message()?;
                continue;
            }

            match type_byte {
                msg_type::CLOSE_COMPLETE => {
                    CloseComplete::parse(&conn.buffer_set.read_buffer)?;
                    std::mem::DropGuard::dismiss(guard);
                    return Ok(());
                }
                msg_type::ERROR_RESPONSE => {
                    let error = ErrorResponse::parse(&conn.buffer_set.read_buffer)?.into_error();
                    return match error.is_connection_broken() {
                        true => Err(error),
                        false => match conn.drive(&mut SyncStateMachine::new()) {
                            Err(sync_error) if sync_error.is_connection_broken() => Err(sync_error),
                            _ => {
                                std::mem::DropGuard::dismiss(guard);
                                Err(error)
                            }
                        },
                    };
                }
                _ => {
                    return Err(Error::ProtocolBug(format!(
                        "Expected CloseComplete or ErrorResponse, got '{}'",
                        type_byte as char
                    )));
                }
            }
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        // Try to send Terminate message, ignore errors
        self.buffer_set.write_buffer.clear();
        write_terminate(&mut self.buffer_set.write_buffer);
        let _ = self.stream.write_all(&self.buffer_set.write_buffer);
        let _ = self.stream.flush();
    }
}

fn read_next_message(
    stream: &mut Stream,
    buffer_set: &mut crate::buffer_set::BufferSet,
    write_pos: Option<&mut usize>,
) -> Result<()> {
    match write_pos {
        Some(write_pos) => stream.read_message_while_writing(buffer_set, write_pos),
        None => stream.read_message(buffer_set, None),
    }
}
