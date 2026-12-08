use crate::buffer_set::BufferSet;
use crate::conversion::TypeRegistry;
use crate::error::{Error, Result};
use crate::handler::ExtendedHandler;
use crate::protocol::backend::{
    BindComplete, CommandComplete, DataRow, EmptyQueryResponse, ErrorResponse, NoData,
    ParseComplete, RawMessage, ReadyForQuery, RowDescription, msg_type,
};
use crate::protocol::frontend::{write_flush, write_sync};
use crate::state::extended::PreparedStatement;

use super::StateMachine;
use super::action::{Action, AsyncMessage};

fn non_fatal_error(buffer_set: &BufferSet) -> Result<Error> {
    let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
    match error.is_connection_broken() {
        true => Err(error),
        false => Ok(error),
    }
}

fn async_message(buffer_set: &BufferSet) -> Result<Action> {
    let msg = RawMessage::new(buffer_set.type_byte, &buffer_set.read_buffer);
    Ok(Action::HandleAsyncMessageAndReadMessage(
        AsyncMessage::parse(&msg)?,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineSendState {
    Initial,
    Writing,
}

pub struct PipelineSendStateMachine {
    state: PipelineSendState,
    write_message: fn(&mut Vec<u8>),
}

impl PipelineSendStateMachine {
    pub fn flush() -> Self {
        Self {
            state: PipelineSendState::Initial,
            write_message: write_flush,
        }
    }

    pub fn sync() -> Self {
        Self {
            state: PipelineSendState::Initial,
            write_message: write_sync,
        }
    }
}

impl StateMachine for PipelineSendStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _registry: &TypeRegistry) -> Result<Action> {
        match self.state {
            PipelineSendState::Initial => {
                (self.write_message)(&mut buffer_set.write_buffer);
                self.state = PipelineSendState::Writing;
                Ok(Action::Write)
            }
            PipelineSendState::Writing => {
                buffer_set.write_buffer.clear();
                Ok(Action::Finished)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineReadState {
    Initial,
    WaitingParse,
    WaitingBind,
    WaitingRowDescription,
    ProcessingRows,
    WaitingCommandComplete,
    WaitingReadyForQuery,
}

pub struct PipelineReadStateMachine<'a, H: ExtendedHandler> {
    state: PipelineReadState,
    handler: &'a mut H,
    needs_parse: bool,
    row_desc_payload: Option<&'a [u8]>,
    sync_follows: bool,
    error: Option<Error>,
    handler_error: Option<H::Error>,
    received_ready_for_query: bool,
}

impl<'a, H: ExtendedHandler> PipelineReadStateMachine<'a, H> {
    pub fn parse_bind_execute(handler: &'a mut H, sync_follows: bool) -> Self {
        Self {
            state: PipelineReadState::Initial,
            handler,
            needs_parse: true,
            row_desc_payload: None,
            sync_follows,
            error: None,
            handler_error: None,
            received_ready_for_query: false,
        }
    }

    pub fn bind_execute(
        handler: &'a mut H,
        stmt: &'a PreparedStatement,
        sync_follows: bool,
    ) -> Self {
        Self {
            state: PipelineReadState::Initial,
            handler,
            needs_parse: false,
            row_desc_payload: stmt.row_desc_payload(),
            sync_follows,
            error: None,
            handler_error: None,
            received_ready_for_query: false,
        }
    }

    pub fn take_handler_error(&mut self) -> Option<H::Error> {
        self.handler_error.take()
    }

    pub fn take_error(&mut self) -> Option<Error> {
        self.error.take()
    }

    pub fn received_ready_for_query(&self) -> bool {
        self.received_ready_for_query
    }

    fn finish_statement(&mut self) -> Action {
        match self.sync_follows {
            true => {
                self.state = PipelineReadState::WaitingReadyForQuery;
                Action::ReadMessage
            }
            false => Action::Finished,
        }
    }

    fn handle_bind_complete(&mut self, buffer_set: &BufferSet) -> Result<Action> {
        BindComplete::parse(&buffer_set.read_buffer)?;
        self.state = match (self.needs_parse, self.row_desc_payload) {
            (true, _) => PipelineReadState::WaitingRowDescription,
            (false, Some(payload)) => {
                let cols = RowDescription::parse(payload)?;
                super::call_handler(&mut self.handler_error, || self.handler.result_start(cols));
                PipelineReadState::ProcessingRows
            }
            (false, None) => PipelineReadState::WaitingCommandComplete,
        };
        Ok(Action::ReadMessage)
    }
}

impl<H: ExtendedHandler> StateMachine for PipelineReadStateMachine<'_, H> {
    fn step(&mut self, buffer_set: &mut BufferSet, registry: &TypeRegistry) -> Result<Action> {
        if self.state == PipelineReadState::Initial {
            self.state = match self.needs_parse {
                true => PipelineReadState::WaitingParse,
                false => PipelineReadState::WaitingBind,
            };
            return Ok(Action::ReadMessage);
        }

        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            return async_message(buffer_set);
        }

        if type_byte == msg_type::ERROR_RESPONSE {
            let error = non_fatal_error(buffer_set)?;
            self.error.get_or_insert(error);
            return Ok(self.finish_statement());
        }

        match (self.state, type_byte) {
            (PipelineReadState::WaitingParse, msg_type::PARSE_COMPLETE) => {
                ParseComplete::parse(&buffer_set.read_buffer)?;
                self.state = PipelineReadState::WaitingBind;
                Ok(Action::ReadMessage)
            }
            (PipelineReadState::WaitingBind, msg_type::BIND_COMPLETE) => {
                self.handle_bind_complete(buffer_set)
            }
            (PipelineReadState::WaitingRowDescription, msg_type::ROW_DESCRIPTION) => {
                buffer_set.save_column_buffer();
                let cols = RowDescription::parse(&buffer_set.column_buffer)?;
                super::call_handler(&mut self.handler_error, || self.handler.result_start(cols));
                self.state = PipelineReadState::ProcessingRows;
                Ok(Action::ReadMessage)
            }
            (PipelineReadState::WaitingRowDescription, msg_type::NO_DATA) => {
                NoData::parse(&buffer_set.read_buffer)?;
                self.state = PipelineReadState::WaitingCommandComplete;
                Ok(Action::ReadMessage)
            }
            (PipelineReadState::ProcessingRows, msg_type::DATA_ROW) => {
                let payload = self.row_desc_payload.unwrap_or(&buffer_set.column_buffer);
                let cols = RowDescription::parse(payload)?;
                let row = DataRow::parse(&buffer_set.read_buffer)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.row(cols, row, registry)
                });
                Ok(Action::ReadMessage)
            }
            (
                PipelineReadState::ProcessingRows | PipelineReadState::WaitingCommandComplete,
                msg_type::COMMAND_COMPLETE,
            ) => {
                let complete = CommandComplete::parse(&buffer_set.read_buffer)?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_end(complete)
                });
                Ok(self.finish_statement())
            }
            (
                PipelineReadState::ProcessingRows | PipelineReadState::WaitingCommandComplete,
                msg_type::EMPTY_QUERY_RESPONSE,
            ) => {
                EmptyQueryResponse::parse(&buffer_set.read_buffer)?;
                Ok(self.finish_statement())
            }
            (PipelineReadState::WaitingReadyForQuery, msg_type::READY_FOR_QUERY) => {
                let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
                let transaction_status = ready.transaction_status()?;
                self.received_ready_for_query = true;
                Ok(Action::ReadyForQuery(transaction_status))
            }
            (state, _) => Err(Error::ProtocolBug(format!(
                "Unexpected message in pipeline read: '{}' in state {:?}",
                type_byte as char, state
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineDrainState {
    Initial,
    Reading,
}

pub struct PipelineDrainStateMachine {
    state: PipelineDrainState,
    remaining_ready_for_query: usize,
    error: Option<Error>,
}

impl PipelineDrainStateMachine {
    pub fn new(ready_for_query_count: usize) -> Self {
        Self {
            state: PipelineDrainState::Initial,
            remaining_ready_for_query: ready_for_query_count,
            error: None,
        }
    }

    pub fn take_error(&mut self) -> Option<Error> {
        self.error.take()
    }
}

impl StateMachine for PipelineDrainStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _registry: &TypeRegistry) -> Result<Action> {
        if self.state == PipelineDrainState::Initial {
            self.state = PipelineDrainState::Reading;
            return Ok(Action::ReadMessage);
        }

        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            return async_message(buffer_set);
        }

        match type_byte {
            msg_type::ERROR_RESPONSE => {
                let error = non_fatal_error(buffer_set)?;
                self.error.get_or_insert(error);
                Ok(Action::ReadMessage)
            }
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
                let transaction_status = ready.transaction_status()?;
                self.remaining_ready_for_query = self.remaining_ready_for_query.saturating_sub(1);
                match self.remaining_ready_for_query {
                    0 => Ok(Action::ReadyForQuery(transaction_status)),
                    _ => Ok(Action::ReadMessage),
                }
            }
            _ => Ok(Action::ReadMessage),
        }
    }
}
