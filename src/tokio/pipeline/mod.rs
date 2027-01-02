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
//!     p.sync();
//!
//!     // Read results in order with different methods
//!     let active: Vec<(i32, String)> = p.read_collect().await?;
//!     let inactive: Option<(i32, String)> = p.read_first().await?;
//!     let count: Vec<(i64,)> = p.read_collect().await?;
//!
//!     Ok::<_, Error>((active, inactive, count))
//! }).await?;
//! ```

use std::collections::VecDeque;

use crate::pipeline::Expectation;

use crate::buffer_set::BufferSet;
use crate::consts::RAISE_ERROR_BEFORE_SYNC_SQL;
use crate::conversion::{FromRow, ToParams};
use crate::error::{Error, Result};
use crate::handler::ExtendedHandler;
use crate::protocol::frontend::{
    write_bind, write_describe_portal, write_execute, write_flush, write_parse, write_sync,
};
use crate::state::extended::PreparedStatement;
use crate::state::merge_handler_result;
use crate::state::pipeline::{PipelineDrainStateMachine, PipelineReadStateMachine};
use crate::statement::{IntoStatement, Statement};

use super::conn::{Conn, timeout};

/// Async pipeline mode for batching multiple queries.
///
/// Created by [`Conn::pipeline`].
pub struct Pipeline<'conn, 'stmt> {
    conn: &'conn mut Conn,
    sync_needed: bool,
    flush_needed: bool,
    /// Whether the pipeline is in aborted state (error occurred)
    aborted: bool,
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
        Self {
            conn,
            sync_needed: false,
            flush_needed: false,
            aborted: false,
            expectations: VecDeque::new(),
        }
    }

    pub(crate) fn mark_broken(&mut self) {
        self.conn.is_broken = true;
    }

    /// Cleanup the pipeline, draining any unread responses.
    ///
    /// This is called automatically by [`Conn::pipeline`].
    /// Also available with the `lowlevel` feature for manual cleanup.
    #[cfg(feature = "lowlevel")]
    pub async fn cleanup(&mut self) -> Result<()> {
        self.cleanup_inner().await
    }

    #[cfg(not(feature = "lowlevel"))]
    pub(crate) async fn cleanup(&mut self) -> Result<()> {
        self.cleanup_inner().await
    }

    pub(crate) fn raise_error_before_sync(&mut self) -> Result<()> {
        match self.sync_needed {
            true => self
                .conn
                .buffer_set
                .write_messages(|buf| write_parse(buf, "", RAISE_ERROR_BEFORE_SYNC_SQL, &[])),
            false => Ok(()),
        }
    }

    async fn cleanup_inner(&mut self) -> Result<()> {
        if self.conn.is_broken {
            return Err(Error::ConnectionBroken);
        }
        if self.sync_needed {
            self.queue_sync();
        }
        let sync_count = self
            .expectations
            .iter()
            .filter(|expectation| matches!(expectation, Expectation::Sync))
            .count();
        self.expectations.clear();
        self.aborted = false;
        if sync_count == 0 {
            return Ok(());
        }
        let mut state_machine = PipelineDrainStateMachine::new(sync_count);
        timeout(self.conn.query_timeout, self.conn.drive(&mut state_machine)).await?;
        match state_machine.take_error() {
            Some(error) => Err(error),
            None => Ok(()),
        }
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
    /// a read method is called or the closure returns.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let stmt = conn.prepare("SELECT id, name FROM users WHERE id = $1").await?;
    ///
    /// let (r1, r2) = conn.pipeline(async |p| {
    ///     p.exec(&stmt, (1,))?;
    ///     p.exec("SELECT COUNT(*) FROM users", ())?;
    ///     p.sync();
    ///
    ///     let r1: Vec<(i32, String)> = p.read_collect().await?;
    ///     let r2: Option<(i64,)> = p.read_first().await?;
    ///     Ok::<_, Error>((r1, r2))
    /// }).await?;
    /// ```
    pub fn exec<S: IntoStatement + 'stmt, P: ToParams>(
        &mut self,
        statement: S,
        params: P,
    ) -> Result<()> {
        match statement.into_statement() {
            Statement::Sql(sql) => self.exec_sql_inner(&sql, &params),
            Statement::Prepared(stmt) => self.exec_prepared_inner(stmt, &params),
        }?;
        self.sync_needed = true;
        self.flush_needed = true;
        Ok(())
    }

    fn exec_sql_inner<P: ToParams>(&mut self, sql: &str, params: &P) -> Result<()> {
        let context = &self.conn.context;
        let buffer_set: &mut BufferSet = &mut self.conn.buffer_set;
        buffer_set.save_natural_oids(params, context)?;
        let natural_oids = &buffer_set.natural_oids;
        buffer_set.write_buffer.write_messages(|buf| {
            write_parse(buf, "", sql, natural_oids)?;
            write_bind(buf, "", "", params, natural_oids, context)?;
            write_describe_portal(buf, "")?;
            write_execute(buf, "", 0)
        })?;
        self.expectations.push_back(Expectation::ParseBindExecute);
        Ok(())
    }

    fn exec_prepared_inner<P: ToParams>(
        &mut self,
        stmt: &'stmt PreparedStatement,
        params: &P,
    ) -> Result<()> {
        stmt.check_client_connection_id(self.conn.client_connection_id)?;
        let context = &self.conn.context;
        self.conn.buffer_set.write_messages(|buf| {
            write_bind(buf, "", stmt.name(), params, &stmt.param_oids, context)?;
            // Skip write_describe_portal - use cached RowDescription from PreparedStatement
            write_execute(buf, "", 0)
        })?;
        self.expectations.push_back(Expectation::BindExecute(stmt));
        Ok(())
    }

    /// Queue a FLUSH message to trigger server response.
    ///
    /// This forces the server to send all pending responses without establishing
    /// a transaction boundary. Called automatically by read methods when needed.
    pub fn flush(&mut self) {
        if self.flush_needed {
            write_flush(&mut self.conn.buffer_set.write_buffer.bytes);
            self.flush_needed = false;
        }
    }

    /// Queue a SYNC message to establish a transaction boundary.
    ///
    /// After calling sync, you must read all queued operations in order.
    /// The ReadyForQuery message will be consumed automatically after reading.
    pub fn sync(&mut self) {
        self.queue_sync();
    }

    fn queue_sync(&mut self) {
        write_sync(&mut self.conn.buffer_set.write_buffer.bytes);
        self.expectations.push_back(Expectation::Sync);
        self.sync_needed = false;
        self.flush_needed = false;
    }

    async fn drain_pending_syncs(&mut self) -> Result<Option<Error>> {
        let sync_count = self
            .expectations
            .iter()
            .take_while(|expectation| matches!(expectation, Expectation::Sync))
            .count();
        match sync_count {
            0 => Ok(None),
            _ => {
                self.expectations.drain(..sync_count);
                let mut state_machine = PipelineDrainStateMachine::new(sync_count);
                self.conn.drive(&mut state_machine).await?;
                self.aborted = false;
                Ok(state_machine.take_error())
            }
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
        self.read_with_handler(handler).await
    }

    async fn read_with_handler<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
    ) -> std::result::Result<(), H::Error> {
        let mut handler_error = None;
        let result = timeout(
            self.conn.query_timeout,
            self.read_response(handler, &mut handler_error),
        )
        .await;
        merge_handler_result(result, handler_error)
    }

    async fn read_response<H: ExtendedHandler>(
        &mut self,
        handler: &mut H,
        handler_error: &mut Option<H::Error>,
    ) -> Result<()> {
        if self
            .expectations
            .iter()
            .all(|expectation| matches!(expectation, Expectation::Sync))
        {
            return Err(Error::InvalidUsage("no queued statement to read".into()));
        }

        self.flush();

        if let Some(error) = self.drain_pending_syncs().await? {
            return Err(error);
        }

        let expectation = self.expectations.pop_front();
        if self.aborted {
            self.drain_pending_syncs().await?;
            return Err(Error::PipelineAborted);
        }

        let sync_follows = matches!(self.expectations.front(), Some(Expectation::Sync));
        let mut state_machine = match expectation {
            Some(Expectation::ParseBindExecute) => {
                PipelineReadStateMachine::parse_bind_execute(handler, sync_follows)
            }
            Some(Expectation::BindExecute(stmt)) => {
                PipelineReadStateMachine::bind_execute(handler, stmt, sync_follows)
            }
            Some(Expectation::Sync) | None => {
                return Err(Error::ProtocolBug(
                    "no statement expectation in queue".into(),
                ));
            }
        };
        let result = self.conn.drive(&mut state_machine).await;
        *handler_error = state_machine.take_handler_error();
        result?;

        let error = state_machine.take_error();
        match state_machine.received_ready_for_query() {
            true => {
                self.expectations.pop_front();
                self.aborted = false;
            }
            false => self.aborted = error.is_some(),
        }
        let drained_error = self.drain_pending_syncs().await?;
        match error.or(drained_error) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Read and collect all rows.
    ///
    /// Results must be read in the same order they were queued.
    pub async fn read_collect<T: for<'b> FromRow<'b>>(&mut self) -> Result<Vec<T>> {
        let mut handler = crate::handler::CollectHandler::<T>::new();
        self.read_with_handler(&mut handler).await?;
        Ok(handler.into_rows())
    }

    /// Read and return just the first row.
    ///
    /// Results must be read in the same order they were queued.
    pub async fn read_first<T: for<'b> FromRow<'b>>(&mut self) -> Result<Option<T>> {
        let mut handler = crate::handler::FirstRowHandler::<T>::new();
        self.read_with_handler(&mut handler).await?;
        Ok(handler.into_row())
    }

    /// Read and discard all rows.
    ///
    /// Results must be read in the same order they were queued.
    pub async fn read_drop(&mut self) -> Result<()> {
        let mut handler = crate::handler::DropHandler::new();
        self.read_with_handler(&mut handler).await
    }

    /// Returns the number of operations that have been queued but not yet read.
    pub fn pending_count(&self) -> usize {
        self.expectations
            .iter()
            .filter(|expectation| !matches!(expectation, Expectation::Sync))
            .count()
    }

    /// Returns true if the pipeline is in aborted state due to an error.
    pub fn is_aborted(&self) -> bool {
        self.aborted
    }
}

impl Drop for Pipeline<'_, '_> {
    fn drop(&mut self) {
        if self.sync_needed || !self.expectations.is_empty() {
            self.conn.is_broken = true;
        }
    }
}
