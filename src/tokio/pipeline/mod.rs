//! Async pipeline mode for batching multiple queries.
//!
//! Pipeline mode allows sending multiple queries to the server without waiting
//! for responses, reducing round-trip latency.
//!
//! # Example
//!
//! ```ignore
//! // Prepare statements outside the pipeline
//! let stmts = conn.prepare_batch(&[
//!     "SELECT id, name FROM users WHERE active = $1",
//!     "INSERT INTO users (name) VALUES ($1) RETURNING id",
//! ]).await?;
//!
//! let (active, inactive, count) = conn.pipeline(async |p| {
//!     // Queue executions
//!     p.exec(&stmts[0], (true,))?;
//!     p.exec(&stmts[0], (false,))?;
//!     p.exec("SELECT COUNT(*) FROM users", ())?;
//!
//!     p.sync().await?;
//!
//!     // Read results in order with different methods
//!     let active: Vec<(i32, String)> = p.read_collect().await?;
//!     let inactive: Option<(i32, String)> = p.read_first().await?;
//!     let count: Vec<(i64,)> = p.read_collect().await?;
//!
//!     Ok((active, inactive, count))
//! }).await?;
//! ```

use std::collections::VecDeque;

use crate::pipeline::Expectation;

use crate::conversion::{FromRow, ToParams};
use crate::error::{Error, Result};
use crate::handler::ExtendedHandler;
use crate::protocol::backend::{
    BindComplete, CommandComplete, DataRow, EmptyQueryResponse, ErrorResponse, NoData,
    ParseComplete, RawMessage, ReadyForQuery, RowDescription, msg_type,
};
use crate::protocol::frontend::{
    write_bind, write_describe_portal, write_execute, write_flush, write_parse, write_sync,
};
use crate::state::extended::PreparedStatement;
use crate::state::{call_handler, merge_handler_error};
use crate::statement::{IntoStatement, StatementRef};

use super::conn::{Conn, timeout};

/// Async pipeline mode for batching multiple queries.
///
/// Created by [`Conn::pipeline`].
pub struct Pipeline<'conn, 'stmt> {
    conn: &'conn mut Conn,
    /// Monotonically increasing counter for queued operations
    queue_seq: usize,
    /// Next sequence number to read
    read_seq: usize,
    /// Whether the pipeline is in aborted state (error occurred)
    aborted: bool,
    /// Buffer for column descriptions during row processing
    column_buffer: Vec<u8>,
    /// Expected responses queue (exec operations and Sync points)
    expectations: VecDeque<Expectation<'stmt>>,
}

impl<'conn, 'stmt> Pipeline<'conn, 'stmt> {
    /// Create a new pipeline.
    ///
    /// Prefer using [`Conn::pipeline`] which handles cleanup automatically.
    /// This constructor is available for advanced use cases.
    #[cfg(feature = "lowlevel")]
    pub fn new(conn: &'conn mut Conn) -> Self {
        Self::new_inner(conn)
    }

    /// Create a new pipeline (internal).
    pub(crate) fn new_inner(conn: &'conn mut Conn) -> Self {
        conn.buffer_set.write_buffer.clear();
        Self {
            conn,
            queue_seq: 0,
            read_seq: 0,
            aborted: false,
            column_buffer: Vec::new(),
            expectations: VecDeque::new(),
        }
    }

    /// Marks the connection broken if a queued request has not had its response read.
    pub(crate) fn mark_broken_if_responses_pending(&mut self) {
        if !self.expectations.is_empty() {
            self.conn.is_broken = true;
        }
    }

    /// Cleanup the pipeline, draining any unread responses.
    ///
    /// This is called automatically by [`Conn::pipeline`].
    /// Also available with the `lowlevel` feature for manual cleanup.
    #[cfg(feature = "lowlevel")]
    pub async fn cleanup(&mut self) {
        self.cleanup_inner().await;
    }

    #[cfg(not(feature = "lowlevel"))]
    pub(crate) async fn cleanup(&mut self) {
        self.cleanup_inner().await;
    }

    async fn cleanup_inner(&mut self) {
        if self.conn.is_broken {
            return;
        }

        // Nothing to clean up if no operations were queued and no expectations pending
        if self.queue_seq == 0 && self.expectations.is_empty() {
            return;
        }

        // Send sync if we have unflushed operations or no sync is queued yet
        if !self.conn.buffer_set.write_buffer.is_empty()
            || !self
                .expectations
                .iter()
                .any(|expectation| matches!(expectation, Expectation::Sync))
        {
            let _ = self.sync().await;
        }

        // Drain remaining expectations
        if self.aborted {
            // In aborted state, server skipped remaining commands - only consume ReadyForQuery(s)
            while let Some(expectation) = self.expectations.pop_front() {
                if matches!(expectation, Expectation::Sync) {
                    let _ = self.consume_ready_for_query().await;
                }
            }
        } else {
            // Normal drain: process all expectations
            while let Some(expectation) = self.expectations.pop_front() {
                let _ = self.drain_expectation(expectation).await;
            }
        }

        // Reset state
        self.queue_seq = 0;
        self.read_seq = 0;
        self.aborted = false;
    }

    /// Drain a single expectation.
    async fn drain_expectation(&mut self, expectation: Expectation<'stmt>) {
        let mut handler = crate::handler::DropHandler::new();
        let mut handler_error = None;
        let _ = match expectation {
            Expectation::ParseBindExecute => {
                self.read_parse_bind_exec_inner(&mut handler, &mut handler_error)
                    .await
            }
            Expectation::BindExecute(stmt) => {
                self.read_bind_exec_inner(&mut handler, &mut handler_error, stmt)
                    .await
            }
            Expectation::Sync => self.consume_ready_for_query().await,
        };
    }

    // ========================================================================
    // Queue Operations
    // ========================================================================

    /// Queue a statement execution.
    ///
    /// The statement can be either:
    /// - A `&PreparedStatement` returned from `conn.prepare()` or `conn.prepare_batch()`
    /// - A raw SQL `&str` for one-shot execution
    ///
    /// This method only buffers the command locally - no network I/O occurs until
    /// `sync()` or `flush()` is called.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let stmt = conn.prepare("SELECT id, name FROM users WHERE id = $1").await?;
    ///
    /// let (r1, r2) = conn.pipeline(async |p| {
    ///     p.exec(&stmt, (1,))?;
    ///     p.exec("SELECT COUNT(*) FROM users", ())?;
    ///     p.sync().await?;
    ///
    ///     let r1: Vec<(i32, String)> = p.read_collect().await?;
    ///     let r2: Option<(i64,)> = p.read_first().await?;
    ///     Ok((r1, r2))
    /// }).await?;
    /// ```
    pub fn exec<P: ToParams>(
        &mut self,
        statement: &'stmt (impl IntoStatement + ?Sized),
        params: P,
    ) -> Result<()> {
        let write_buffer_length = self.conn.buffer_set.write_buffer.len();
        let queued = match statement.statement_ref() {
            StatementRef::Sql(sql) => self.exec_sql_inner(sql, &params),
            StatementRef::Prepared(stmt) => self.exec_prepared_inner(stmt, &params),
        };
        match queued {
            Ok(()) => {
                self.queue_seq += 1;
                Ok(())
            }
            Err(error) => {
                self.conn
                    .buffer_set
                    .write_buffer
                    .truncate(write_buffer_length);
                Err(error)
            }
        }
    }

    fn exec_sql_inner<P: ToParams>(&mut self, sql: &str, params: &P) -> Result<()> {
        let param_oids = params.natural_oids(&self.conn.type_registry)?;
        let buf = &mut self.conn.buffer_set.write_buffer;
        write_parse(buf, "", sql, &param_oids)?;
        write_bind(buf, "", "", params, &param_oids, &self.conn.type_registry)?;
        write_describe_portal(buf, "")?;
        write_execute(buf, "", 0)?;
        self.expectations.push_back(Expectation::ParseBindExecute);
        Ok(())
    }

    fn exec_prepared_inner<P: ToParams>(
        &mut self,
        stmt: &'stmt PreparedStatement,
        params: &P,
    ) -> Result<()> {
        let buf = &mut self.conn.buffer_set.write_buffer;
        write_bind(
            buf,
            "",
            &stmt.wire_name(),
            params,
            &stmt.param_oids,
            &self.conn.type_registry,
        )?;
        // Skip write_describe_portal - use cached RowDescription from PreparedStatement
        write_execute(buf, "", 0)?;
        self.expectations.push_back(Expectation::BindExecute(stmt));
        Ok(())
    }

    /// Send a FLUSH message to trigger server response.
    ///
    /// This forces the server to send all pending responses without establishing
    /// a transaction boundary. Called automatically by read methods when needed.
    pub async fn flush(&mut self) -> Result<()> {
        if !self.conn.buffer_set.write_buffer.is_empty() {
            write_flush(&mut self.conn.buffer_set.write_buffer);
            let mut guard = std::mem::DropGuard::new(&mut *self.conn, |conn| conn.is_broken = true);
            let conn: &mut Conn = &mut guard;
            conn.stream.write_all(&conn.buffer_set.write_buffer).await?;
            conn.stream.flush().await?;
            conn.buffer_set.write_buffer.clear();
            std::mem::DropGuard::dismiss(guard);
        }
        Ok(())
    }

    /// Send a SYNC message to establish a transaction boundary.
    ///
    /// After calling sync, you must read all queued operations in order.
    /// The ReadyForQuery message will be consumed automatically after reading.
    pub async fn sync(&mut self) -> Result<()> {
        let result = self.sync_inner().await;
        if let Err(e) = &result
            && e.is_connection_broken()
        {
            self.conn.is_broken = true;
        }
        result
    }

    async fn sync_inner(&mut self) -> Result<()> {
        write_sync(&mut self.conn.buffer_set.write_buffer);
        self.expectations.push_back(Expectation::Sync);
        let mut guard = std::mem::DropGuard::new(&mut *self.conn, |conn| conn.is_broken = true);
        let conn: &mut Conn = &mut guard;
        conn.stream.write_all(&conn.buffer_set.write_buffer).await?;
        conn.stream.flush().await?;
        conn.buffer_set.write_buffer.clear();
        std::mem::DropGuard::dismiss(guard);
        Ok(())
    }

    /// Consume a single ReadyForQuery message.
    async fn consume_ready_for_query(&mut self) -> Result<()> {
        let mut guard = std::mem::DropGuard::new(&mut *self.conn, |conn| conn.is_broken = true);
        let conn: &mut Conn = &mut guard;
        let mut pending_error: Option<Error> = None;
        loop {
            conn.stream.read_message(&mut conn.buffer_set, None).await?;
            let type_byte = conn.buffer_set.type_byte;

            match type_byte {
                _ if RawMessage::is_async_type(type_byte) => conn.handle_raw_async_message()?,
                msg_type::ERROR_RESPONSE => {
                    let error = ErrorResponse::parse(&conn.buffer_set.read_buffer)?.into_error();
                    match error.is_connection_broken() {
                        true => return Err(error),
                        false => {
                            pending_error.get_or_insert(error);
                        }
                    }
                }
                msg_type::READY_FOR_QUERY => {
                    let ready = ReadyForQuery::parse(&conn.buffer_set.read_buffer)?;
                    conn.transaction_status = ready.transaction_status()?;
                    std::mem::DropGuard::dismiss(guard);
                    return match pending_error {
                        Some(error) => Err(error),
                        None => Ok(()),
                    };
                }
                _ => {}
            }
        }
    }

    /// Consume all pending Sync expectations from the front of the queue.
    async fn consume_pending_syncs(&mut self) -> Result<()> {
        let mut first_error: Option<Error> = None;
        while matches!(self.expectations.front(), Some(Expectation::Sync)) {
            self.expectations.pop_front();
            match self.consume_ready_for_query().await {
                Ok(()) => {}
                Err(error) if error.is_connection_broken() => return Err(error),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
            // Reset aborted state - after ReadyForQuery, pipeline can continue
            self.aborted = false;
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    // ========================================================================
    // Read Operations
    // ========================================================================

    /// Read with a custom handler.
    ///
    /// Results must be read in the same order they were queued.
    #[cfg(feature = "lowlevel")]
    pub async fn read<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
    ) -> std::result::Result<(), H::Error> {
        timeout(self.conn.query_timeout, self.read_with_handler(handler)).await
    }

    async fn read_with_handler<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
    ) -> std::result::Result<(), H::Error> {
        if self
            .expectations
            .iter()
            .all(|expectation| matches!(expectation, Expectation::Sync))
        {
            return Err(Error::InvalidUsage("no queued statement to read".into()).into());
        }

        // Auto-sync if buffer has unsent data
        if !self.conn.buffer_set.write_buffer.is_empty() {
            self.sync().await?;
        }

        if self.aborted {
            self.read_seq += 1;
            // Pop but don't process the exec expectation (server skipped it)
            self.expectations.pop_front();
            self.consume_pending_syncs().await?;
            return Err(Error::PipelineAborted.into());
        }

        let expectation = self.expectations.pop_front();

        let mut handler_error = None;
        let result = match expectation {
            Some(Expectation::ParseBindExecute) => {
                self.read_parse_bind_exec_inner(handler, &mut handler_error)
                    .await
            }
            Some(Expectation::BindExecute(stmt)) => {
                self.read_bind_exec_inner(handler, &mut handler_error, stmt)
                    .await
            }
            Some(Expectation::Sync) => {
                Err(Error::ProtocolBug("unexpected Sync expectation".into()))
            }
            None => Err(Error::ProtocolBug("no expectation in queue".into())),
        };

        self.read_seq += 1;
        let result = match result {
            Err(error) if error.is_connection_broken() => {
                self.conn.is_broken = true;
                self.aborted = true;
                Err(error)
            }
            Err(error) => {
                self.aborted = true;
                self.consume_pending_syncs().await.and(Err(error))
            }
            Ok(()) => self.consume_pending_syncs().await,
        };
        merge_handler_error(result, handler_error)
    }

    /// Read and collect all rows.
    ///
    /// Results must be read in the same order they were queued.
    pub async fn read_collect<T: for<'b> FromRow<'b>>(&mut self) -> Result<Vec<T>> {
        let mut handler = crate::handler::CollectHandler::<T>::new();
        timeout(
            self.conn.query_timeout,
            self.read_with_handler(&mut handler),
        )
        .await?;
        Ok(handler.into_rows())
    }

    /// Read and return just the first row.
    ///
    /// Results must be read in the same order they were queued.
    pub async fn read_first<T: for<'b> FromRow<'b>>(&mut self) -> Result<Option<T>> {
        let mut handler = crate::handler::FirstRowHandler::<T>::new();
        timeout(
            self.conn.query_timeout,
            self.read_with_handler(&mut handler),
        )
        .await?;
        Ok(handler.into_row())
    }

    /// Read and discard all rows.
    ///
    /// Results must be read in the same order they were queued.
    pub async fn read_drop(&mut self) -> Result<()> {
        let mut handler = crate::handler::DropHandler::new();
        timeout(
            self.conn.query_timeout,
            self.read_with_handler(&mut handler),
        )
        .await
    }

    /// Read Parse + Bind + Execute (for raw SQL exec() calls).
    async fn read_parse_bind_exec_inner<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
        handler_error: &mut Option<H::Error>,
    ) -> Result<()> {
        // Expect: ParseComplete
        self.read_next_message().await?;
        if self.conn.buffer_set.type_byte != msg_type::PARSE_COMPLETE {
            return self.unexpected_message("ParseComplete");
        }
        ParseComplete::parse(&self.conn.buffer_set.read_buffer)?;

        // Expect: BindComplete
        self.read_next_message().await?;
        if self.conn.buffer_set.type_byte != msg_type::BIND_COMPLETE {
            return self.unexpected_message("BindComplete");
        }
        BindComplete::parse(&self.conn.buffer_set.read_buffer)?;

        // Now read rows
        self.read_rows_inner(handler, handler_error).await
    }

    /// Read Bind + Execute (for prepared statement exec() calls).
    async fn read_bind_exec_inner<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
        handler_error: &mut Option<H::Error>,
        stmt: &PreparedStatement,
    ) -> Result<()> {
        // Expect: BindComplete
        self.read_next_message().await?;
        if self.conn.buffer_set.type_byte != msg_type::BIND_COMPLETE {
            return self.unexpected_message("BindComplete");
        }
        BindComplete::parse(&self.conn.buffer_set.read_buffer)?;

        // Use cached RowDescription from PreparedStatement (no copy)
        let row_desc = stmt.row_desc_payload();

        // Now read rows (no RowDescription/NoData expected from server)
        self.read_rows_cached_inner(handler, handler_error, row_desc)
            .await
    }

    /// Common row reading logic (reads RowDescription from server).
    async fn read_rows_inner<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
        handler_error: &mut Option<H::Error>,
    ) -> Result<()> {
        // Expect RowDescription or NoData
        self.read_next_message().await?;
        let has_rows = match self.conn.buffer_set.type_byte {
            msg_type::ROW_DESCRIPTION => {
                self.column_buffer.clear();
                self.column_buffer
                    .extend_from_slice(&self.conn.buffer_set.read_buffer);
                true
            }
            msg_type::NO_DATA => {
                NoData::parse(&self.conn.buffer_set.read_buffer)?;
                // No rows will follow, but we still need terminal message
                false
            }
            _ => {
                return Err(Error::ProtocolBug(format!(
                    "expected RowDescription or NoData, got '{}'",
                    self.conn.buffer_set.type_byte as char
                )));
            }
        };

        // Read data rows until terminal message
        loop {
            self.read_next_message().await?;
            let type_byte = self.conn.buffer_set.type_byte;

            match type_byte {
                msg_type::DATA_ROW => {
                    if !has_rows {
                        return Err(Error::ProtocolBug(
                            "received DataRow but no RowDescription".into(),
                        ));
                    }
                    let cols = RowDescription::parse(&self.column_buffer)?;
                    let row = DataRow::parse(&self.conn.buffer_set.read_buffer)?;
                    call_handler(handler_error, || {
                        handler.row(cols, row, &self.conn.type_registry)
                    });
                }
                msg_type::COMMAND_COMPLETE => {
                    let cmd = CommandComplete::parse(&self.conn.buffer_set.read_buffer)?;
                    call_handler(handler_error, || handler.result_end(cmd));
                    return Ok(());
                }
                msg_type::EMPTY_QUERY_RESPONSE => {
                    EmptyQueryResponse::parse(&self.conn.buffer_set.read_buffer)?;
                    return Ok(());
                }
                _ => {
                    return Err(Error::ProtocolBug(format!(
                        "unexpected message type in pipeline read: '{}'",
                        type_byte as char
                    )));
                }
            }
        }
    }

    /// Row reading logic with cached RowDescription (no server message expected).
    async fn read_rows_cached_inner<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
        handler_error: &mut Option<H::Error>,
        row_desc: Option<&[u8]>,
    ) -> Result<()> {
        // Read data rows until terminal message
        loop {
            self.read_next_message().await?;
            let type_byte = self.conn.buffer_set.type_byte;

            match type_byte {
                msg_type::DATA_ROW => {
                    let row_desc = row_desc.ok_or_else(|| {
                        Error::ProtocolBug("received DataRow but no RowDescription cached".into())
                    })?;
                    let cols = RowDescription::parse(row_desc)?;
                    let row = DataRow::parse(&self.conn.buffer_set.read_buffer)?;
                    call_handler(handler_error, || {
                        handler.row(cols, row, &self.conn.type_registry)
                    });
                }
                msg_type::COMMAND_COMPLETE => {
                    let cmd = CommandComplete::parse(&self.conn.buffer_set.read_buffer)?;
                    call_handler(handler_error, || handler.result_end(cmd));
                    return Ok(());
                }
                msg_type::EMPTY_QUERY_RESPONSE => {
                    EmptyQueryResponse::parse(&self.conn.buffer_set.read_buffer)?;
                    return Ok(());
                }
                _ => {
                    return Err(Error::ProtocolBug(format!(
                        "unexpected message type in pipeline read: '{}'",
                        type_byte as char
                    )));
                }
            }
        }
    }

    /// Read the next message, skipping async messages and handling errors.
    async fn read_next_message(&mut self) -> Result<()> {
        loop {
            let mut guard = std::mem::DropGuard::new(&mut *self.conn, |conn| conn.is_broken = true);
            let conn: &mut Conn = &mut guard;
            conn.stream.read_message(&mut conn.buffer_set, None).await?;
            std::mem::DropGuard::dismiss(guard);
            let type_byte = self.conn.buffer_set.type_byte;

            // Handle async messages
            if RawMessage::is_async_type(type_byte) {
                self.conn.handle_raw_async_message()?;
                continue;
            }

            // Handle error
            if type_byte == msg_type::ERROR_RESPONSE {
                let error = ErrorResponse::parse(&self.conn.buffer_set.read_buffer)?;
                return Err(error.into_error());
            }

            return Ok(());
        }
    }

    /// Create an error for unexpected message type.
    fn unexpected_message<T>(&self, expected: &str) -> Result<T> {
        Err(Error::ProtocolBug(format!(
            "expected {}, got '{}'",
            expected, self.conn.buffer_set.type_byte as char
        )))
    }

    /// Returns the number of operations that have been queued but not yet read.
    pub fn pending_count(&self) -> usize {
        self.queue_seq - self.read_seq
    }

    /// Returns true if the pipeline is in aborted state due to an error.
    pub fn is_aborted(&self) -> bool {
        self.aborted
    }
}
