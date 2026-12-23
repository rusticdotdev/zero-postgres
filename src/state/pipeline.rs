use crate::buffer_set::BufferSet;
use crate::conversion::ConnContext;
use crate::error::{Error, Result};
use crate::handler::ExtendedHandler;
use crate::protocol::backend::{
    BindComplete, CommandComplete, DataRow, EmptyQueryResponse, ErrorResponse, NoData,
    ParseComplete, ReadyForQuery, msg_type,
};
use crate::state::extended::PreparedStatement;

use super::StateMachine;
use super::action::Action;

fn non_fatal_error(buffer_set: &BufferSet) -> Result<Error> {
    let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
    match error.is_connection_broken() {
        true => Err(error),
        false => Ok(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PipelineReadState {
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
            state: PipelineReadState::WaitingParse,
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
            state: PipelineReadState::WaitingBind,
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

    fn handle_bind_complete(&mut self, buffer_set: &mut BufferSet) -> Result<Action> {
        BindComplete::parse(buffer_set.payload())?;
        self.state = match (self.needs_parse, self.row_desc_payload) {
            (true, _) => PipelineReadState::WaitingRowDescription,
            (false, Some(payload)) => {
                buffer_set
                    .row_description_buffer
                    .write(|buf| buf.extend_from_slice(payload))?;
                let row_description = buffer_set.row_description_buffer.row_description();
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_start(row_description)
                });
                PipelineReadState::ProcessingRows
            }
            (false, None) => PipelineReadState::WaitingCommandComplete,
        };
        Ok(Action::ReadMessage)
    }
}

impl<H: ExtendedHandler> StateMachine for PipelineReadStateMachine<'_, H> {
    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        if type_byte == msg_type::ERROR_RESPONSE {
            let error = non_fatal_error(buffer_set)?;
            self.error.get_or_insert(error);
            return Ok(self.finish_statement());
        }

        super::reject_copy_response(type_byte)?;

        match (self.state, type_byte) {
            (PipelineReadState::WaitingParse, msg_type::PARSE_COMPLETE) => {
                ParseComplete::parse(buffer_set.payload())?;
                self.state = PipelineReadState::WaitingBind;
                Ok(Action::ReadMessage)
            }
            (PipelineReadState::WaitingBind, msg_type::BIND_COMPLETE) => {
                self.handle_bind_complete(buffer_set)
            }
            (PipelineReadState::WaitingRowDescription, msg_type::ROW_DESCRIPTION) => {
                buffer_set.save_row_description()?;
                let row_description = buffer_set.row_description_buffer.row_description();
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_start(row_description)
                });
                self.state = PipelineReadState::ProcessingRows;
                Ok(Action::ReadMessage)
            }
            (PipelineReadState::WaitingRowDescription, msg_type::NO_DATA) => {
                NoData::parse(buffer_set.payload())?;
                self.state = PipelineReadState::WaitingCommandComplete;
                Ok(Action::ReadMessage)
            }
            (PipelineReadState::ProcessingRows, msg_type::DATA_ROW) => {
                let row_description = buffer_set.row_description_buffer.row_description();
                let row = DataRow::parse(buffer_set.payload())?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.row(row_description, row, context)
                });
                Ok(Action::ReadMessage)
            }
            (
                PipelineReadState::ProcessingRows | PipelineReadState::WaitingCommandComplete,
                msg_type::COMMAND_COMPLETE,
            ) => {
                let complete = CommandComplete::parse(buffer_set.payload())?;
                super::call_handler(&mut self.handler_error, || {
                    self.handler.result_end(complete)
                });
                Ok(self.finish_statement())
            }
            (
                PipelineReadState::ProcessingRows | PipelineReadState::WaitingCommandComplete,
                msg_type::EMPTY_QUERY_RESPONSE,
            ) => {
                EmptyQueryResponse::parse(buffer_set.payload())?;
                Ok(self.finish_statement())
            }
            (PipelineReadState::WaitingReadyForQuery, msg_type::READY_FOR_QUERY) => {
                let ready = ReadyForQuery::parse(buffer_set.payload())?;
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

pub struct PipelineDrainStateMachine {
    remaining_ready_for_query: usize,
    error: Option<Error>,
}

impl PipelineDrainStateMachine {
    pub fn new(ready_for_query_count: usize) -> Self {
        Self {
            remaining_ready_for_query: ready_for_query_count,
            error: None,
        }
    }

    pub fn take_error(&mut self) -> Option<Error> {
        self.error.take()
    }
}

impl StateMachine for PipelineDrainStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        match type_byte {
            msg_type::ERROR_RESPONSE => {
                let error = non_fatal_error(buffer_set)?;
                self.error.get_or_insert(error);
                Ok(Action::ReadMessage)
            }
            msg_type::READY_FOR_QUERY => {
                let ready = ReadyForQuery::parse(buffer_set.payload())?;
                let transaction_status = ready.transaction_status()?;
                self.remaining_ready_for_query = self.remaining_ready_for_query.saturating_sub(1);
                match self.remaining_ready_for_query {
                    0 => Ok(Action::ReadyForQuery(transaction_status)),
                    _ => Ok(Action::ReadMessage),
                }
            }
            msg_type::COPY_IN_RESPONSE => {
                Err(Error::InvalidUsage(super::COPY_IN_RESPONSE_TO_QUERY.into()))
            }
            _ => Ok(Action::ReadMessage),
        }
    }
}
