//! Extended query protocol state machine.

use std::fmt::NumBuffer;

use arrayvec::ArrayString;

use crate::consts::WRITE_BUFFER_FLUSH_THRESHOLD;
use crate::conversion::{ConnContext, ToParams};
use crate::error::{Error, Result};
use crate::handler::ExtendedHandler;
use crate::protocol::backend::{
    BindComplete, CloseComplete, CommandComplete, DataRow, EmptyQueryResponse, ErrorResponse,
    NoData, ParameterDescription, ParseComplete, PortalSuspended, ReadyForQuery, RowDescription,
    msg_type,
};
use crate::protocol::frontend::{
    write_bind, write_close_portal, write_close_statement, write_describe_portal,
    write_describe_statement, write_execute, write_parse, write_sync,
};
use crate::protocol::types::Oid;
use crate::statement::Statement;

use super::StateMachine;
use super::action::Action;
use crate::buffer_set::BufferSet;

/// Extended query state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    WaitingParse,
    WaitingBind,
    WaitingDescribe,
    WaitingRowDesc,
    ProcessingRows,
    WaitingReady,
    Finished,
}

/// Prepared statement information.
#[derive(Debug, Clone)]
pub struct PreparedStatement {
    /// Statement index (unique within connection)
    pub idx: u64,
    name: ArrayString<28>,
    /// Parameter type OIDs
    pub param_oids: Vec<Oid>,
    /// Raw RowDescription payload (if the statement returns rows)
    pub(crate) row_desc_payload: Option<Vec<u8>>,
    pub(crate) client_connection_id: u64,
}

impl PreparedStatement {
    pub(crate) fn new(idx: u64, client_connection_id: u64) -> Self {
        let mut name = ArrayString::new();
        name.push_str("_zero_s_");
        name.push_str(idx.format_into(&mut NumBuffer::new()));
        Self {
            idx,
            name,
            param_oids: Vec::new(),
            row_desc_payload: None,
            client_connection_id,
        }
    }

    pub(crate) fn check_client_connection_id(&self, client_connection_id: u64) -> Result<()> {
        match self.client_connection_id == client_connection_id {
            true => Ok(()),
            false => Err(Error::InvalidUsage(
                "prepared statement was created by another connection or before the connection was reset"
                    .into(),
            )),
        }
    }

    /// Get the wire protocol statement name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Parse column descriptions from stored RowDescription payload.
    ///
    /// Returns `None` if the statement doesn't return rows.
    pub fn parse_columns(&self) -> Option<Result<RowDescription<'_>>> {
        self.row_desc_payload
            .as_ref()
            .map(|bytes| RowDescription::parse(bytes))
    }

    /// Get the raw RowDescription payload.
    ///
    /// Returns `None` if the statement doesn't return rows.
    pub fn row_desc_payload(&self) -> Option<&[u8]> {
        self.row_desc_payload.as_deref()
    }
}

/// Operation type marker for tracking what operation is in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    /// Preparing a statement (Parse + Describe + Sync)
    Prepare,
    /// Executing a prepared statement (Bind + Describe + Execute + Sync)
    Execute,
    /// Executing raw SQL (Parse + Bind + Describe + Execute + Sync)
    ExecuteSql,
    /// Closing a statement (Close + Sync)
    CloseStatement,
}

/// Extended query protocol state machine.
pub struct ExtendedQueryStateMachine<'a, H: ExtendedHandler> {
    state: State,
    handler: &'a mut H,
    operation: Operation,
    prepared_stmt: Option<PreparedStatement>,
    handler_error: Option<H::Error>,
}

impl<'a, H: ExtendedHandler> ExtendedQueryStateMachine<'a, H> {
    /// Take the prepared statement (after prepare completes).
    pub fn take_prepared_statement(&mut self) -> Option<PreparedStatement> {
        self.prepared_stmt.take()
    }

    pub fn take_handler_error(&mut self) -> Option<H::Error> {
        self.handler_error.take()
    }

    /// Prepare a statement.
    ///
    /// Writes Parse + DescribeStatement + Sync to `buffer_set.write_buffer`.
    pub fn prepare(
        handler: &'a mut H,
        buffer_set: &mut BufferSet,
        idx: u64,
        client_connection_id: u64,
        query: &str,
        param_oids: &[Oid],
    ) -> Result<Self> {
        let prepared_stmt = PreparedStatement::new(idx, client_connection_id);
        buffer_set.write_messages(|buf| {
            write_parse(buf, prepared_stmt.name(), query, param_oids)?;
            write_describe_statement(buf, prepared_stmt.name())?;
            write_sync(buf);
            Ok(())
        })?;

        Ok(Self {
            state: State::WaitingParse,
            handler,
            operation: Operation::Prepare,
            prepared_stmt: Some(prepared_stmt),
            handler_error: None,
        })
    }

    pub fn execute<P: ToParams>(
        handler: &'a mut H,
        buffer_set: &mut BufferSet,
        statement: Statement<'_>,
        params: &P,
        context: &ConnContext,
    ) -> Result<Self> {
        if let Statement::Sql(_) = statement {
            buffer_set.save_natural_oids(params, context)?;
        }
        let natural_oids = &buffer_set.natural_oids;
        let operation = buffer_set.write_buffer.write_messages(|buf| {
            let operation = match statement {
                Statement::Sql(sql) => {
                    write_parse(buf, "", &sql, natural_oids)?;
                    write_bind(buf, "", "", params, natural_oids, context)?;
                    Operation::ExecuteSql
                }
                Statement::Prepared(stmt) => {
                    write_bind(buf, "", stmt.name(), params, &stmt.param_oids, context)?;
                    Operation::Execute
                }
            };
            write_describe_portal(buf, "")?;
            write_execute(buf, "", 0)?;
            write_sync(buf);
            Ok(operation)
        })?;

        Ok(Self {
            state: match operation {
                Operation::ExecuteSql => State::WaitingParse,
                _ => State::WaitingBind,
            },
            handler,
            operation,
            prepared_stmt: None,
            handler_error: None,
        })
    }

    /// Close a prepared statement.
    ///
    /// Writes Close + Sync to `buffer_set.write_buffer`.
    pub fn close_statement(
        handler: &'a mut H,
        buffer_set: &mut BufferSet,
        name: &str,
    ) -> Result<Self> {
        buffer_set.write_messages(|buf| {
            write_close_statement(buf, name)?;
            write_sync(buf);
            Ok(())
        })?;

        Ok(Self {
            state: State::WaitingReady,
            handler,
            operation: Operation::CloseStatement,
            prepared_stmt: None,
            handler_error: None,
        })
    }

    fn handle_parse(&mut self, buffer_set: &BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;
        if type_byte != msg_type::PARSE_COMPLETE {
            return Err(Error::ProtocolBug(format!(
                "Expected ParseComplete, got '{}'",
                type_byte as char
            )));
        }

        ParseComplete::parse(buffer_set.payload())?;
        // For SQL execute, next we get BindComplete
        // For prepare, go to WaitingDescribe to get ParameterDescription
        self.state = match self.operation {
            Operation::ExecuteSql => State::WaitingBind,
            Operation::Prepare => State::WaitingDescribe,
            _ => {
                return Err(Error::ProtocolBug(
                    "handle_parse called for non-parse operation".into(),
                ));
            }
        };
        Ok(Action::ReadMessage)
    }

    fn handle_describe(&mut self, buffer_set: &BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;
        if type_byte != msg_type::PARAMETER_DESCRIPTION {
            return Err(Error::ProtocolBug(format!(
                "Expected ParameterDescription, got '{}'",
                type_byte as char
            )));
        }

        let param_desc = ParameterDescription::parse(buffer_set.payload())?;
        if let Some(stmt) = &mut self.prepared_stmt {
            stmt.param_oids = param_desc.oids().to_vec();
        }

        self.state = State::WaitingRowDesc;
        Ok(Action::ReadMessage)
    }

    fn handle_row_desc(&mut self, buffer_set: &BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        match type_byte {
            msg_type::ROW_DESCRIPTION => {
                if let Some(stmt) = &mut self.prepared_stmt {
                    stmt.row_desc_payload = Some(buffer_set.payload().to_vec());
                }
                self.state = State::WaitingReady;
                Ok(Action::ReadMessage)
            }
            msg_type::NO_DATA => {
                let payload = buffer_set.payload();
                NoData::parse(payload)?;
                // Statement doesn't return rows
                self.state = State::WaitingReady;
                Ok(Action::ReadMessage)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Expected RowDescription or NoData, got '{}'",
                type_byte as char
            ))),
        }
    }

    fn handle_bind(&mut self, buffer_set: &mut BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        match type_byte {
            msg_type::BIND_COMPLETE => {
                BindComplete::parse(buffer_set.payload())?;
                self.state = State::ProcessingRows;
                Ok(Action::ReadMessage)
            }
            msg_type::ROW_DESCRIPTION => {
                // Store the RowDescription for later use in row callbacks
                buffer_set.save_row_description()?;
                let row_description = buffer_set.row_description_buffer.row_description();
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_start(row_description)
                });
                self.state = State::ProcessingRows;
                Ok(Action::ReadMessage)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Expected BindComplete, got '{}'",
                type_byte as char
            ))),
        }
    }

    fn handle_rows(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;
        if type_byte == msg_type::ROW_DESCRIPTION {
            // Store the RowDescription for later use in row callbacks
            buffer_set.save_row_description()?;
            let row_description = buffer_set.row_description_buffer.row_description();
            super::call_handler(&mut self.handler_error, || {
                self.handler.result_start(row_description)
            });
            return Ok(Action::ReadMessage);
        }
        let payload = buffer_set.payload();

        match type_byte {
            msg_type::NO_DATA => {
                // Statement doesn't return rows (e.g., INSERT without RETURNING)
                NoData::parse(payload)?;
                Ok(Action::ReadMessage)
            }
            msg_type::DATA_ROW => {
                let row_description = buffer_set.row_description_buffer.row_description();
                let row = DataRow::parse(payload)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.row(row_description, row, context)
                });
                Ok(Action::ReadMessage)
            }
            msg_type::COMMAND_COMPLETE => {
                let complete = CommandComplete::parse(payload)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_end(complete)
                });
                self.state = State::WaitingReady;
                Ok(Action::ReadMessage)
            }
            msg_type::EMPTY_QUERY_RESPONSE => {
                EmptyQueryResponse::parse(payload)?;
                // Portal was created from an empty query string
                self.state = State::WaitingReady;
                Ok(Action::ReadMessage)
            }
            msg_type::PORTAL_SUSPENDED => {
                PortalSuspended::parse(payload)?;
                // Row limit reached, need to Execute again to get more
                self.state = State::WaitingReady;
                Ok(Action::ReadMessage)
            }
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(payload)?;
                let transaction_status = ready.transaction_status()?;
                self.state = State::Finished;
                Ok(Action::ReadyForQuery(transaction_status))
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected message in rows: '{}'",
                type_byte as char
            ))),
        }
    }

    fn handle_ready(&mut self, buffer_set: &BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;
        let payload = buffer_set.payload();

        match type_byte {
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(payload)?;
                let transaction_status = ready.transaction_status()?;
                self.state = State::Finished;
                Ok(Action::ReadyForQuery(transaction_status))
            }
            msg_type::CLOSE_COMPLETE => {
                CloseComplete::parse(payload)?;
                // Continue waiting for ReadyForQuery
                Ok(Action::ReadMessage)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Expected ReadyForQuery, got '{}'",
                type_byte as char
            ))),
        }
    }
}

impl<H: ExtendedHandler> StateMachine for ExtendedQueryStateMachine<'_, H> {
    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        // Handle error response
        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
            return match error.is_connection_broken() {
                true => Err(error),
                false => {
                    self.state = State::WaitingReady;
                    Ok(Action::NonFatalError(error))
                }
            };
        }

        super::reject_copy_response(type_byte)?;

        match self.state {
            State::WaitingParse => self.handle_parse(buffer_set),
            State::WaitingDescribe => self.handle_describe(buffer_set),
            State::WaitingRowDesc => self.handle_row_desc(buffer_set),
            State::WaitingBind => self.handle_bind(buffer_set),
            State::ProcessingRows => self.handle_rows(buffer_set, context),
            State::WaitingReady => self.handle_ready(buffer_set),
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected state {:?}",
                self.state
            ))),
        }
    }
}

// === Bind Portal State Machine ===
// Used by exec_iter to create a portal without executing it.

use crate::protocol::frontend::write_flush;

/// State for bind portal flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindState {
    WaitingParse,
    WaitingBind,
    WaitingReadyForQuery,
    Finished,
}

/// State machine for binding a portal (Parse + Bind, no Execute).
///
/// Used by `exec_iter` to create a portal that can be executed multiple times.
pub struct BindStateMachine {
    state: BindState,
    sync_follows: bool,
}

impl BindStateMachine {
    pub fn bind<P: ToParams>(
        buffer_set: &mut BufferSet,
        portal_name: &str,
        statement: Statement<'_>,
        params: &P,
        context: &ConnContext,
        sync_follows: bool,
    ) -> Result<Self> {
        if let Statement::Sql(_) = statement {
            buffer_set.save_natural_oids(params, context)?;
        }
        let natural_oids = &buffer_set.natural_oids;
        let state = buffer_set.write_buffer.write_messages(|buf| {
            let state = match statement {
                Statement::Sql(sql) => {
                    write_parse(buf, "", &sql, natural_oids)?;
                    write_bind(buf, portal_name, "", params, natural_oids, context)?;
                    BindState::WaitingParse
                }
                Statement::Prepared(stmt) => {
                    write_bind(
                        buf,
                        portal_name,
                        stmt.name(),
                        params,
                        &stmt.param_oids,
                        context,
                    )?;
                    BindState::WaitingBind
                }
            };
            match sync_follows {
                true => write_sync(buf),
                false => write_flush(buf),
            }
            Ok(state)
        })?;

        Ok(Self {
            state,
            sync_follows,
        })
    }
}

impl StateMachine for BindStateMachine {
    /// Process input and return the next action.
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        // Handle error response
        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
            return match (error.is_connection_broken(), self.state) {
                (true, _) => Err(error),
                (false, BindState::WaitingReadyForQuery) => Ok(Action::NonFatalError(error)),
                (false, _) => {
                    if !self.sync_follows {
                        write_sync(&mut buffer_set.write_buffer.bytes);
                    }
                    self.state = BindState::WaitingReadyForQuery;
                    Ok(Action::NonFatalError(error))
                }
            };
        }

        match self.state {
            BindState::WaitingParse => {
                if type_byte != msg_type::PARSE_COMPLETE {
                    return Err(Error::ProtocolBug(format!(
                        "Expected ParseComplete, got '{}'",
                        type_byte as char
                    )));
                }
                ParseComplete::parse(buffer_set.payload())?;
                self.state = BindState::WaitingBind;
                Ok(Action::ReadMessage)
            }
            BindState::WaitingBind => {
                if type_byte != msg_type::BIND_COMPLETE {
                    return Err(Error::ProtocolBug(format!(
                        "Expected BindComplete, got '{}'",
                        type_byte as char
                    )));
                }
                BindComplete::parse(buffer_set.payload())?;
                match self.sync_follows {
                    true => {
                        self.state = BindState::WaitingReadyForQuery;
                        Ok(Action::ReadMessage)
                    }
                    false => {
                        self.state = BindState::Finished;
                        Ok(Action::Finished)
                    }
                }
            }
            BindState::WaitingReadyForQuery => {
                if type_byte != msg_type::READY_FOR_QUERY {
                    return Err(Error::ProtocolBug(format!(
                        "Expected ReadyForQuery, got '{}'",
                        type_byte as char
                    )));
                }
                let ready = ReadyForQuery::parse(buffer_set.payload())?;
                Ok(Action::ReadyForQuery(ready.transaction_status()?))
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected state {:?}",
                self.state
            ))),
        }
    }
}

// === Batch Execution State Machine ===
// Used by exec_batch to execute multiple parameter sets efficiently.

/// State for batch execution flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchState {
    WaitingParse,
    WaitingBind,
    WaitingRowDescription,
    ProcessingRows,
    WaitingCommandComplete,
    Canceled,
    WaitingReadyForQuery,
    Finished,
}

/// State machine for batch execution (Parse? + (Bind + Execute)* + Sync).
///
/// Used by `exec_batch` to execute a statement with multiple parameter sets.
pub struct BatchStateMachine<'a, H: ExtendedHandler> {
    state: BatchState,
    handler: &'a mut H,
    handler_error: Option<H::Error>,
    statement: Statement<'a>,
    returns_rows: Option<bool>,
    sync_sent: bool,
}

impl<'a, H: ExtendedHandler> BatchStateMachine<'a, H> {
    pub fn new<P: ToParams>(
        handler: &'a mut H,
        buffer_set: &mut BufferSet,
        statement: Statement<'a>,
        params: &P,
        context: &ConnContext,
    ) -> Result<Self> {
        if let Statement::Sql(_) = statement {
            buffer_set.save_natural_oids(params, context)?;
        }
        let natural_oids = &buffer_set.natural_oids;
        let state = buffer_set.write_buffer.write_messages(|buf| {
            let state = match &statement {
                Statement::Sql(sql) => {
                    write_parse(buf, "", sql, natural_oids)?;
                    write_bind(buf, "", "", params, natural_oids, context)?;
                    BatchState::WaitingParse
                }
                Statement::Prepared(stmt) => {
                    write_bind(buf, "", stmt.name(), params, &stmt.param_oids, context)?;
                    BatchState::WaitingBind
                }
            };
            write_describe_portal(buf, "")?;
            write_execute(buf, "", 0)?;
            Ok(state)
        })?;

        Ok(Self {
            state,
            handler,
            handler_error: None,
            statement,
            returns_rows: None,
            sync_sent: false,
        })
    }

    pub fn push<P: ToParams>(
        &mut self,
        buffer_set: &mut BufferSet,
        params: &P,
        context: &ConnContext,
    ) -> Result<()> {
        let (stmt_name, param_oids) = match &self.statement {
            Statement::Sql(_) => ("", &buffer_set.natural_oids),
            Statement::Prepared(stmt) => (stmt.name(), &stmt.param_oids),
        };
        buffer_set.write_buffer.write_messages(|buf| {
            write_bind(buf, "", stmt_name, params, param_oids, context)?;
            write_execute(buf, "", 0)
        })
    }

    pub fn write_buffer_is_full(&self, buffer_set: &BufferSet) -> bool {
        buffer_set.write_buffer.bytes.len() >= WRITE_BUFFER_FLUSH_THRESHOLD
    }

    pub fn cancel(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        buffer_set
            .write_buffer
            .write_messages(|buf| write_parse(buf, "", "_zero_cancel_before_sync", &[]))?;
        self.sync(buffer_set);
        self.state = BatchState::Canceled;
        Ok(())
    }

    pub fn sync(&mut self, buffer_set: &mut BufferSet) {
        write_sync(&mut buffer_set.write_buffer.bytes);
        self.sync_sent = true;
    }

    pub fn take_handler_error(&mut self) -> Option<H::Error> {
        self.handler_error.take()
    }

    fn start_result(&mut self, buffer_set: &BufferSet) {
        let row_description = buffer_set.row_description_buffer.row_description();
        super::call_handler(&mut self.handler_error, || {
            self.handler.result_start(row_description)
        });
        self.state = BatchState::ProcessingRows;
    }
}

impl<H: ExtendedHandler> StateMachine for BatchStateMachine<'_, H> {
    fn expects_message(&self) -> bool {
        self.sync_sent
    }

    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
            return match error.is_connection_broken() {
                true => Err(error),
                false => {
                    if !self.sync_sent {
                        self.sync(buffer_set);
                    }
                    self.state = BatchState::WaitingReadyForQuery;
                    Ok(Action::NonFatalError(error))
                }
            };
        }

        super::reject_copy_response(type_byte)?;

        match (self.state, type_byte) {
            (BatchState::WaitingParse, msg_type::PARSE_COMPLETE) => {
                ParseComplete::parse(buffer_set.payload())?;
                self.state = BatchState::WaitingBind;
                Ok(Action::ReadMessage)
            }
            (BatchState::WaitingBind, msg_type::BIND_COMPLETE) => {
                BindComplete::parse(buffer_set.payload())?;
                match self.returns_rows {
                    None => self.state = BatchState::WaitingRowDescription,
                    Some(true) => self.start_result(buffer_set),
                    Some(false) => self.state = BatchState::WaitingCommandComplete,
                }
                Ok(Action::ReadMessage)
            }
            (BatchState::WaitingRowDescription, msg_type::ROW_DESCRIPTION) => {
                buffer_set.save_row_description()?;
                self.returns_rows = Some(true);
                self.start_result(buffer_set);
                Ok(Action::ReadMessage)
            }
            (BatchState::WaitingRowDescription, msg_type::NO_DATA) => {
                NoData::parse(buffer_set.payload())?;
                self.returns_rows = Some(false);
                self.state = BatchState::WaitingCommandComplete;
                Ok(Action::ReadMessage)
            }
            (BatchState::ProcessingRows, msg_type::DATA_ROW) => {
                let row_description = buffer_set.row_description_buffer.row_description();
                let row = DataRow::parse(buffer_set.payload())?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.row(row_description, row, context)
                });
                Ok(Action::ReadMessage)
            }
            (
                BatchState::ProcessingRows | BatchState::WaitingCommandComplete,
                msg_type::COMMAND_COMPLETE,
            ) => {
                let complete = CommandComplete::parse(buffer_set.payload())?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_end(complete)
                });
                self.state = BatchState::WaitingBind;
                Ok(Action::ReadMessage)
            }
            (
                BatchState::ProcessingRows | BatchState::WaitingCommandComplete,
                msg_type::EMPTY_QUERY_RESPONSE,
            ) => {
                EmptyQueryResponse::parse(buffer_set.payload())?;
                self.state = BatchState::WaitingBind;
                Ok(Action::ReadMessage)
            }
            (
                BatchState::WaitingBind | BatchState::WaitingReadyForQuery,
                msg_type::READY_FOR_QUERY,
            ) if self.sync_sent => {
                let ready = ReadyForQuery::parse(buffer_set.payload())?;
                let transaction_status = ready.transaction_status()?;
                self.state = BatchState::Finished;
                Ok(Action::ReadyForQuery(transaction_status))
            }
            (BatchState::Canceled, type_byte) if type_byte != msg_type::READY_FOR_QUERY => {
                Ok(Action::ReadMessage)
            }
            (state, _) => Err(Error::ProtocolBug(format!(
                "Unexpected message in batch: '{}' in state {:?}",
                type_byte as char, state
            ))),
        }
    }
}

// === Sync State Machine ===

pub struct SyncStateMachine;

impl SyncStateMachine {
    pub fn new(buffer_set: &mut BufferSet) -> Self {
        write_sync(&mut buffer_set.write_buffer.bytes);
        Self
    }
}

impl StateMachine for SyncStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        match type_byte {
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(buffer_set.payload())?;
                Ok(Action::ReadyForQuery(ready.transaction_status()?))
            }
            msg_type::ERROR_RESPONSE => {
                let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
                match error.is_connection_broken() {
                    true => Err(error),
                    false => Ok(Action::NonFatalError(error)),
                }
            }
            _ => Ok(Action::ReadMessage),
        }
    }
}

// === Execute Portal State Machine ===

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutePortalState {
    Processing,
    WaitingReadyForQuery,
}

pub struct ExecutePortalStateMachine<'a, H: ExtendedHandler> {
    state: ExecutePortalState,
    handler: &'a mut H,
    handler_error: Option<H::Error>,
    has_more: bool,
    sync_follows: bool,
}

impl<'a, H: ExtendedHandler> ExecutePortalStateMachine<'a, H> {
    pub fn new(
        handler: &'a mut H,
        buffer_set: &mut BufferSet,
        portal: &str,
        max_rows: u32,
        sync_follows: bool,
    ) -> Result<Self> {
        buffer_set.write_messages(|buf| {
            write_describe_portal(buf, portal)?;
            write_execute(buf, portal, max_rows)?;
            match sync_follows {
                true => write_sync(buf),
                false => write_flush(buf),
            }
            Ok(())
        })?;

        Ok(Self {
            state: ExecutePortalState::Processing,
            handler,
            handler_error: None,
            has_more: false,
            sync_follows,
        })
    }

    pub fn take_handler_error(&mut self) -> Option<H::Error> {
        self.handler_error.take()
    }

    pub fn has_more(&self) -> bool {
        self.has_more
    }

    fn finish_execute(&mut self, has_more: bool) -> Action {
        self.has_more = has_more;
        match self.sync_follows {
            true => {
                self.state = ExecutePortalState::WaitingReadyForQuery;
                Action::ReadMessage
            }
            false => Action::Finished,
        }
    }
}

impl<H: ExtendedHandler> StateMachine for ExecutePortalStateMachine<'_, H> {
    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
            return match (error.is_connection_broken(), self.state) {
                (true, _) => Err(error),
                (false, ExecutePortalState::WaitingReadyForQuery) => {
                    Ok(Action::NonFatalError(error))
                }
                (false, _) => {
                    if !self.sync_follows {
                        write_sync(&mut buffer_set.write_buffer.bytes);
                    }
                    self.state = ExecutePortalState::WaitingReadyForQuery;
                    Ok(Action::NonFatalError(error))
                }
            };
        }

        super::reject_copy_response(type_byte)?;

        if self.state == ExecutePortalState::WaitingReadyForQuery {
            if type_byte != msg_type::READY_FOR_QUERY {
                return Err(Error::ProtocolBug(format!(
                    "Expected ReadyForQuery, got '{}'",
                    type_byte as char
                )));
            }
            let ready = ReadyForQuery::parse(buffer_set.payload())?;
            return Ok(Action::ReadyForQuery(ready.transaction_status()?));
        }

        match type_byte {
            msg_type::ROW_DESCRIPTION => {
                buffer_set.save_row_description()?;
                let row_description = buffer_set.row_description_buffer.row_description();
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_start(row_description)
                });
                Ok(Action::ReadMessage)
            }
            msg_type::NO_DATA => {
                NoData::parse(buffer_set.payload())?;
                Ok(Action::ReadMessage)
            }
            msg_type::DATA_ROW => {
                let row_description = buffer_set.row_description_buffer.row_description();
                let row = DataRow::parse(buffer_set.payload())?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.row(row_description, row, context)
                });
                Ok(Action::ReadMessage)
            }
            msg_type::COMMAND_COMPLETE => {
                let complete = CommandComplete::parse(buffer_set.payload())?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_end(complete)
                });
                Ok(self.finish_execute(false))
            }
            msg_type::EMPTY_QUERY_RESPONSE => {
                EmptyQueryResponse::parse(buffer_set.payload())?;
                Ok(self.finish_execute(false))
            }
            msg_type::PORTAL_SUSPENDED => {
                PortalSuspended::parse(buffer_set.payload())?;
                Ok(self.finish_execute(true))
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected message in execute: '{}'",
                type_byte as char
            ))),
        }
    }
}

// === Close Portal State Machine ===

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClosePortalState {
    WaitingCloseComplete,
    WaitingReadyForQuery,
}

pub struct ClosePortalStateMachine {
    state: ClosePortalState,
}

impl ClosePortalStateMachine {
    pub fn new(buffer_set: &mut BufferSet, portal: &str) -> Result<Self> {
        buffer_set.write_messages(|buf| {
            write_close_portal(buf, portal)?;
            write_sync(buf);
            Ok(())
        })?;
        Ok(Self {
            state: ClosePortalState::WaitingCloseComplete,
        })
    }
}

impl StateMachine for ClosePortalStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        match (self.state, buffer_set.type_byte) {
            (_, msg_type::ERROR_RESPONSE) => {
                let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
                match (error.is_connection_broken(), self.state) {
                    (true, _) => Err(error),
                    (false, _) => {
                        self.state = ClosePortalState::WaitingReadyForQuery;
                        Ok(Action::NonFatalError(error))
                    }
                }
            }
            (ClosePortalState::WaitingCloseComplete, msg_type::CLOSE_COMPLETE) => {
                CloseComplete::parse(buffer_set.payload())?;
                self.state = ClosePortalState::WaitingReadyForQuery;
                Ok(Action::ReadMessage)
            }
            (ClosePortalState::WaitingReadyForQuery, msg_type::READY_FOR_QUERY) => {
                let ready = ReadyForQuery::parse(buffer_set.payload())?;
                Ok(Action::ReadyForQuery(ready.transaction_status()?))
            }
            (state, type_byte) => Err(Error::ProtocolBug(format!(
                "Unexpected message '{}' in close-portal state {state:?}",
                type_byte as char
            ))),
        }
    }
}
