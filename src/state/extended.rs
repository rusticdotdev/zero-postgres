//! Extended query protocol state machine.

use crate::conversion::{ConnContext, ToParams};
use crate::error::{Error, Result};
use crate::handler::ExtendedHandler;
use crate::protocol::backend::{
    BindComplete, CloseComplete, CommandComplete, DataRow, EmptyQueryResponse, ErrorResponse,
    NoData, ParameterDescription, ParseComplete, PortalSuspended, RawMessage, ReadyForQuery,
    RowDescription, msg_type,
};
use crate::protocol::frontend::{
    write_bind, write_close_statement, write_describe_portal, write_describe_statement,
    write_execute, write_parse, write_sync,
};
use crate::protocol::types::Oid;
use crate::statement::Statement;

use super::StateMachine;
use super::action::{Action, AsyncMessage};
use crate::buffer_set::BufferSet;

/// Extended query state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Initial,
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
    /// Parameter type OIDs
    pub param_oids: Vec<Oid>,
    /// Raw RowDescription payload (if the statement returns rows)
    pub(crate) row_desc_payload: Option<Vec<u8>>,
    pub(crate) client_connection_id: u64,
}

impl PreparedStatement {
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
    pub fn wire_name(&self) -> String {
        format!("_zero_s_{}", self.idx)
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
        let stmt_name = format!("_zero_s_{}", idx);
        buffer_set.write_buffer.clear();
        write_parse(&mut buffer_set.write_buffer, &stmt_name, query, param_oids)?;
        write_describe_statement(&mut buffer_set.write_buffer, &stmt_name)?;
        write_sync(&mut buffer_set.write_buffer);

        Ok(Self {
            state: State::Initial,
            handler,
            operation: Operation::Prepare,
            prepared_stmt: Some(PreparedStatement {
                idx,
                param_oids: Vec::new(),
                row_desc_payload: None,
                client_connection_id,
            }),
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
        buffer_set.write_buffer.clear();
        let operation = match statement {
            Statement::Sql(sql) => {
                let param_oids = params.natural_oids(context)?;
                write_parse(&mut buffer_set.write_buffer, "", &sql, &param_oids)?;
                write_bind(
                    &mut buffer_set.write_buffer,
                    "",
                    "",
                    params,
                    &param_oids,
                    context,
                )?;
                Operation::ExecuteSql
            }
            Statement::Prepared(stmt) => {
                write_bind(
                    &mut buffer_set.write_buffer,
                    "",
                    &stmt.wire_name(),
                    params,
                    &stmt.param_oids,
                    context,
                )?;
                Operation::Execute
            }
        };
        write_describe_portal(&mut buffer_set.write_buffer, "")?;
        write_execute(&mut buffer_set.write_buffer, "", 0)?;
        write_sync(&mut buffer_set.write_buffer);

        Ok(Self {
            state: State::Initial,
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
        buffer_set.write_buffer.clear();
        write_close_statement(&mut buffer_set.write_buffer, name)?;
        write_sync(&mut buffer_set.write_buffer);

        Ok(Self {
            state: State::Initial,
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

        ParseComplete::parse(&buffer_set.read_buffer)?;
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

        let param_desc = ParameterDescription::parse(&buffer_set.read_buffer)?;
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
                    stmt.row_desc_payload = Some(buffer_set.read_buffer.clone());
                }
                self.state = State::WaitingReady;
                Ok(Action::ReadMessage)
            }
            msg_type::NO_DATA => {
                let payload = &buffer_set.read_buffer;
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
                BindComplete::parse(&buffer_set.read_buffer)?;
                self.state = State::ProcessingRows;
                Ok(Action::ReadMessage)
            }
            msg_type::ROW_DESCRIPTION => {
                // Store column buffer for later use in row callbacks
                buffer_set.column_buffer.clear();
                buffer_set
                    .column_buffer
                    .extend_from_slice(&buffer_set.read_buffer);
                let cols = RowDescription::parse(&buffer_set.column_buffer)?;
                super::call_handler(&mut self.handler_error, || self.handler.result_start(cols));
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
        let payload = &buffer_set.read_buffer;

        match type_byte {
            msg_type::ROW_DESCRIPTION => {
                // Store column buffer for later use in row callbacks
                buffer_set.column_buffer.clear();
                buffer_set.column_buffer.extend_from_slice(payload);
                let cols = RowDescription::parse(&buffer_set.column_buffer)?;
                super::call_handler(&mut self.handler_error, || self.handler.result_start(cols));
                Ok(Action::ReadMessage)
            }
            msg_type::NO_DATA => {
                // Statement doesn't return rows (e.g., INSERT without RETURNING)
                NoData::parse(payload)?;
                Ok(Action::ReadMessage)
            }
            msg_type::DATA_ROW => {
                let cols = RowDescription::parse(&buffer_set.column_buffer)?;
                let row = DataRow::parse(payload)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.row(cols, row, context)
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
        let payload = &buffer_set.read_buffer;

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
        // Initial state: write buffer was pre-filled by constructor
        if self.state == State::Initial {
            // Determine initial waiting state based on operation
            self.state = match self.operation {
                Operation::Prepare => State::WaitingParse,
                Operation::Execute => State::WaitingBind, // First we get BindComplete
                Operation::ExecuteSql => State::WaitingParse,
                Operation::CloseStatement => State::WaitingReady,
            };
            return Ok(Action::WriteAndReadMessage);
        }

        let type_byte = buffer_set.type_byte;

        // Handle async messages
        if RawMessage::is_async_type(type_byte) {
            let msg = RawMessage::new(type_byte, &buffer_set.read_buffer);
            return Ok(Action::HandleAsyncMessageAndReadMessage(
                AsyncMessage::parse(&msg)?,
            ));
        }
        // Handle error response
        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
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
    Initial,
    WaitingParse,
    WaitingBind,
    SendingSync,
    WaitingReadyForQuery,
    Finished,
}

/// State machine for binding a portal (Parse + Bind, no Execute/Sync).
///
/// Used by `exec_iter` to create a portal that can be executed multiple times.
pub struct BindStateMachine {
    state: BindState,
    needs_parse: bool,
    pending_error: Option<Error>,
}

impl BindStateMachine {
    pub fn bind<P: ToParams>(
        buffer_set: &mut BufferSet,
        portal_name: &str,
        statement: Statement<'_>,
        params: &P,
        context: &ConnContext,
    ) -> Result<Self> {
        buffer_set.write_buffer.clear();
        let needs_parse = match statement {
            Statement::Sql(sql) => {
                let param_oids = params.natural_oids(context)?;
                write_parse(&mut buffer_set.write_buffer, "", &sql, &param_oids)?;
                write_bind(
                    &mut buffer_set.write_buffer,
                    portal_name,
                    "",
                    params,
                    &param_oids,
                    context,
                )?;
                true
            }
            Statement::Prepared(stmt) => {
                write_bind(
                    &mut buffer_set.write_buffer,
                    portal_name,
                    &stmt.wire_name(),
                    params,
                    &stmt.param_oids,
                    context,
                )?;
                false
            }
        };
        write_flush(&mut buffer_set.write_buffer);

        Ok(Self {
            state: BindState::Initial,
            needs_parse,
            pending_error: None,
        })
    }
}

impl StateMachine for BindStateMachine {
    /// Process input and return the next action.
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        // Initial state: write buffer was pre-filled by constructor
        match self.state {
            BindState::Initial => {
                self.state = if self.needs_parse {
                    BindState::WaitingParse
                } else {
                    BindState::WaitingBind
                };
                return Ok(Action::WriteAndReadMessage);
            }
            BindState::SendingSync => {
                self.state = BindState::WaitingReadyForQuery;
                return Ok(match self.pending_error.take() {
                    Some(error) => Action::NonFatalError(error),
                    None => Action::ReadMessage,
                });
            }
            BindState::WaitingParse
            | BindState::WaitingBind
            | BindState::WaitingReadyForQuery
            | BindState::Finished => {}
        }

        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            let msg = RawMessage::new(type_byte, &buffer_set.read_buffer);
            return Ok(Action::HandleAsyncMessageAndReadMessage(
                AsyncMessage::parse(&msg)?,
            ));
        }

        // Handle error response
        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
            return match (error.is_connection_broken(), self.state) {
                (true, _) => Err(error),
                (false, BindState::WaitingReadyForQuery) => Ok(Action::NonFatalError(error)),
                (false, _) => {
                    buffer_set.write_buffer.clear();
                    write_sync(&mut buffer_set.write_buffer);
                    self.pending_error = Some(error);
                    self.state = BindState::SendingSync;
                    Ok(Action::Write)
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
                ParseComplete::parse(&buffer_set.read_buffer)?;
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
                BindComplete::parse(&buffer_set.read_buffer)?;
                self.state = BindState::Finished;
                Ok(Action::Finished)
            }
            BindState::WaitingReadyForQuery => {
                if type_byte != msg_type::READY_FOR_QUERY {
                    return Err(Error::ProtocolBug(format!(
                        "Expected ReadyForQuery, got '{}'",
                        type_byte as char
                    )));
                }
                let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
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
    Initial,
    WaitingParse,
    Processing,
    Finished,
}

/// State machine for batch execution (Parse? + (Bind + Execute)* + Sync).
///
/// Used by `exec_batch` to execute a statement with multiple parameter sets.
pub struct BatchStateMachine {
    state: BatchState,
    needs_parse: bool,
}

impl BatchStateMachine {
    /// Create a new batch state machine.
    ///
    /// The caller is responsible for populating `buffer_set.write_buffer` with:
    /// - Parse (optional, if needs_parse is true)
    /// - Bind + Execute for each parameter set
    /// - Sync
    pub fn new(needs_parse: bool) -> Self {
        Self {
            state: BatchState::Initial,
            needs_parse,
        }
    }
}

impl StateMachine for BatchStateMachine {
    /// Process input and return the next action.
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        // Initial state: write buffer was pre-filled by caller
        if self.state == BatchState::Initial {
            self.state = if self.needs_parse {
                BatchState::WaitingParse
            } else {
                BatchState::Processing
            };
            return Ok(Action::WriteAndReadMessage);
        }

        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            let msg = RawMessage::new(type_byte, &buffer_set.read_buffer);
            return Ok(Action::HandleAsyncMessageAndReadMessage(
                AsyncMessage::parse(&msg)?,
            ));
        }
        // Handle error response - continue reading until ReadyForQuery
        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
            return match error.is_connection_broken() {
                true => Err(error),
                false => {
                    self.state = BatchState::Processing;
                    Ok(Action::NonFatalError(error))
                }
            };
        }

        super::reject_copy_response(type_byte)?;

        match self.state {
            BatchState::WaitingParse => {
                if type_byte != msg_type::PARSE_COMPLETE {
                    return Err(Error::ProtocolBug(format!(
                        "Expected ParseComplete, got '{}'",
                        type_byte as char
                    )));
                }
                ParseComplete::parse(&buffer_set.read_buffer)?;
                self.state = BatchState::Processing;
                Ok(Action::ReadMessage)
            }
            BatchState::Processing => {
                match type_byte {
                    msg_type::BIND_COMPLETE => {
                        BindComplete::parse(&buffer_set.read_buffer)?;
                        Ok(Action::ReadMessage)
                    }
                    msg_type::NO_DATA => {
                        NoData::parse(&buffer_set.read_buffer)?;
                        Ok(Action::ReadMessage)
                    }
                    msg_type::ROW_DESCRIPTION => {
                        // Discard row description - we don't process rows in batch
                        RowDescription::parse(&buffer_set.read_buffer)?;
                        Ok(Action::ReadMessage)
                    }
                    msg_type::DATA_ROW => {
                        // Discard data rows - batch doesn't return data
                        Ok(Action::ReadMessage)
                    }
                    msg_type::COMMAND_COMPLETE => {
                        CommandComplete::parse(&buffer_set.read_buffer)?;
                        Ok(Action::ReadMessage)
                    }
                    msg_type::EMPTY_QUERY_RESPONSE => {
                        EmptyQueryResponse::parse(&buffer_set.read_buffer)?;
                        Ok(Action::ReadMessage)
                    }
                    msg_type::READY_FOR_QUERY => {
                        let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
                        let transaction_status = ready.transaction_status()?;
                        self.state = BatchState::Finished;
                        Ok(Action::ReadyForQuery(transaction_status))
                    }
                    _ => Err(Error::ProtocolBug(format!(
                        "Unexpected message in batch: '{}'",
                        type_byte as char
                    ))),
                }
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected state {:?}",
                self.state
            ))),
        }
    }
}

// === Sync State Machine ===

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SyncState {
    #[default]
    Initial,
    WaitingReadyForQuery,
}

#[derive(Default)]
pub struct SyncStateMachine {
    state: SyncState,
}

impl SyncStateMachine {
    pub fn new() -> Self {
        Self::default()
    }
}

impl StateMachine for SyncStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        if self.state == SyncState::Initial {
            buffer_set.write_buffer.clear();
            write_sync(&mut buffer_set.write_buffer);
            self.state = SyncState::WaitingReadyForQuery;
            return Ok(Action::WriteAndReadMessage);
        }

        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            let msg = RawMessage::new(type_byte, &buffer_set.read_buffer);
            return Ok(Action::HandleAsyncMessageAndReadMessage(
                AsyncMessage::parse(&msg)?,
            ));
        }

        match type_byte {
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
                Ok(Action::ReadyForQuery(ready.transaction_status()?))
            }
            msg_type::ERROR_RESPONSE => {
                let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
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
    Initial,
    Processing,
    SendingSync,
    WaitingReadyForQuery,
}

pub struct ExecutePortalStateMachine<'a, H: ExtendedHandler> {
    state: ExecutePortalState,
    handler: &'a mut H,
    pending_error: Option<Error>,
    handler_error: Option<H::Error>,
    has_more: bool,
}

impl<'a, H: ExtendedHandler> ExecutePortalStateMachine<'a, H> {
    pub fn new(
        handler: &'a mut H,
        buffer_set: &mut BufferSet,
        portal: &str,
        max_rows: u32,
    ) -> Result<Self> {
        buffer_set.write_buffer.clear();
        write_describe_portal(&mut buffer_set.write_buffer, portal)?;
        write_execute(&mut buffer_set.write_buffer, portal, max_rows)?;
        write_flush(&mut buffer_set.write_buffer);

        Ok(Self {
            state: ExecutePortalState::Initial,
            handler,
            pending_error: None,
            handler_error: None,
            has_more: false,
        })
    }

    pub fn take_handler_error(&mut self) -> Option<H::Error> {
        self.handler_error.take()
    }

    pub fn has_more(&self) -> bool {
        self.has_more
    }
}

impl<H: ExtendedHandler> StateMachine for ExecutePortalStateMachine<'_, H> {
    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action> {
        match self.state {
            ExecutePortalState::Initial => {
                self.state = ExecutePortalState::Processing;
                return Ok(Action::WriteAndReadMessage);
            }
            ExecutePortalState::SendingSync => {
                self.state = ExecutePortalState::WaitingReadyForQuery;
                return Ok(match self.pending_error.take() {
                    Some(error) => Action::NonFatalError(error),
                    None => Action::ReadMessage,
                });
            }
            ExecutePortalState::Processing | ExecutePortalState::WaitingReadyForQuery => {}
        }

        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            let msg = RawMessage::new(type_byte, &buffer_set.read_buffer);
            return Ok(Action::HandleAsyncMessageAndReadMessage(
                AsyncMessage::parse(&msg)?,
            ));
        }

        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
            return match (error.is_connection_broken(), self.state) {
                (true, _) => Err(error),
                (false, ExecutePortalState::WaitingReadyForQuery) => {
                    Ok(Action::NonFatalError(error))
                }
                (false, _) => {
                    buffer_set.write_buffer.clear();
                    write_sync(&mut buffer_set.write_buffer);
                    self.pending_error = Some(error);
                    self.state = ExecutePortalState::SendingSync;
                    Ok(Action::Write)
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
            let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
            return Ok(Action::ReadyForQuery(ready.transaction_status()?));
        }

        match type_byte {
            msg_type::ROW_DESCRIPTION => {
                buffer_set.save_column_buffer();
                let cols = RowDescription::parse(&buffer_set.column_buffer)?;
                super::call_handler(&mut self.handler_error, || self.handler.result_start(cols));
                Ok(Action::ReadMessage)
            }
            msg_type::NO_DATA => {
                NoData::parse(&buffer_set.read_buffer)?;
                Ok(Action::ReadMessage)
            }
            msg_type::DATA_ROW => {
                let cols = RowDescription::parse(&buffer_set.column_buffer)?;
                let row = DataRow::parse(&buffer_set.read_buffer)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.row(cols, row, context)
                });
                Ok(Action::ReadMessage)
            }
            msg_type::COMMAND_COMPLETE => {
                let complete = CommandComplete::parse(&buffer_set.read_buffer)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_end(complete)
                });
                self.has_more = false;
                Ok(Action::Finished)
            }
            msg_type::EMPTY_QUERY_RESPONSE => {
                EmptyQueryResponse::parse(&buffer_set.read_buffer)?;
                self.has_more = false;
                Ok(Action::Finished)
            }
            msg_type::PORTAL_SUSPENDED => {
                PortalSuspended::parse(&buffer_set.read_buffer)?;
                self.has_more = true;
                Ok(Action::Finished)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected message in execute: '{}'",
                type_byte as char
            ))),
        }
    }
}
