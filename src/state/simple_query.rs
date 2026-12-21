//! Simple query protocol state machine.

use crate::buffer_set::BufferSet;
use crate::conversion::ConnContext;
use crate::error::{Error, Result};
use crate::handler::SimpleHandler;
use crate::protocol::backend::{
    CommandComplete, DataRow, EmptyQueryResponse, ErrorResponse, RawMessage, ReadyForQuery,
    RowDescription, msg_type,
};
use crate::protocol::frontend::write_query;

use super::StateMachine;
use super::action::{Action, AsyncMessage};

/// Simple query state machine state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Initial,
    WaitingResponse,
    ProcessingRows,
    WaitingReady,
    Finished,
}

/// Simple query protocol state machine.
pub struct SimpleQueryStateMachine<'a, H: SimpleHandler> {
    state: State,
    handler: &'a mut H,
    handler_error: Option<H::Error>,
}

impl<'a, H: SimpleHandler> SimpleQueryStateMachine<'a, H> {
    /// Create a new simple query state machine.
    ///
    /// Writes Query to `buffer_set.write_buffer`.
    pub fn new(handler: &'a mut H, buffer_set: &mut BufferSet, query: &str) -> Result<Self> {
        buffer_set.write_buffer.clear();
        write_query(&mut buffer_set.write_buffer, query)?;

        Ok(Self {
            state: State::Initial,
            handler,
            handler_error: None,
        })
    }

    pub fn take_handler_error(&mut self) -> Option<H::Error> {
        self.handler_error.take()
    }

    fn handle_response(&mut self, buffer_set: &mut BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;
        let payload = &buffer_set.read_buffer;

        match type_byte {
            msg_type::ROW_DESCRIPTION => {
                // Store column buffer for later use in row callbacks
                buffer_set.column_buffer.clear();
                buffer_set.column_buffer.extend_from_slice(payload);
                let cols = RowDescription::parse(&buffer_set.column_buffer)?;
                super::call_handler(&mut self.handler_error, || self.handler.result_start(cols));
                self.state = State::ProcessingRows;
                Ok(Action::ReadMessage)
            }
            msg_type::COMMAND_COMPLETE => {
                let complete = CommandComplete::parse(payload)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_end(complete)
                });
                // More commands may follow in a multi-statement query
                self.state = State::WaitingResponse;
                Ok(Action::ReadMessage)
            }
            msg_type::EMPTY_QUERY_RESPONSE => {
                EmptyQueryResponse::parse(payload)?;
                // Empty query string - silently ignore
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
                "Unexpected message in query response: '{}'",
                type_byte as char
            ))),
        }
    }

    fn handle_rows(&mut self, buffer_set: &BufferSet, context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;
        let payload = &buffer_set.read_buffer;

        match type_byte {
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
                // More commands may follow
                self.state = State::WaitingResponse;
                Ok(Action::ReadMessage)
            }
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(payload)?;
                let transaction_status = ready.transaction_status()?;
                self.state = State::Finished;
                Ok(Action::ReadyForQuery(transaction_status))
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected message in row processing: '{}'",
                type_byte as char
            ))),
        }
    }

    fn handle_ready(&mut self, buffer_set: &BufferSet) -> Result<Action> {
        if buffer_set.type_byte != msg_type::READY_FOR_QUERY {
            return Err(Error::ProtocolBug(format!(
                "Expected ReadyForQuery, got '{}'",
                buffer_set.type_byte as char
            )));
        }

        let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
        let transaction_status = ready.transaction_status()?;
        self.state = State::Finished;
        Ok(Action::ReadyForQuery(transaction_status))
    }
}

impl<H: SimpleHandler> StateMachine for SimpleQueryStateMachine<'_, H> {
    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action> {
        if self.state == State::Initial {
            self.state = State::WaitingResponse;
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
            State::WaitingResponse => self.handle_response(buffer_set),
            State::ProcessingRows => self.handle_rows(buffer_set, context),
            State::WaitingReady => self.handle_ready(buffer_set),
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected state {:?}",
                self.state
            ))),
        }
    }
}
