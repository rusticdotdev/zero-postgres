//! Batch prepare state machine.
//!
//! Used by `prepare_batch` to prepare multiple statements in a single round-trip.

use crate::buffer_set::BufferSet;
use crate::conversion::ConnContext;
use crate::error::{Error, Result};
use crate::protocol::backend::{
    ErrorResponse, NoData, ParameterDescription, ParseComplete, ReadyForQuery, msg_type,
};
use crate::protocol::frontend::{write_describe_statement, write_parse, write_sync};

use super::StateMachine;
use super::action::Action;
use super::extended::PreparedStatement;

/// State for batch prepare flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Processing,
    Finished,
}

/// State machine for batch prepare (Parse + Describe)* + Sync.
///
/// Prepares multiple statements in a single round-trip by sending all
/// Parse and DescribeStatement messages followed by a single Sync.
pub struct BatchPrepareStateMachine {
    state: State,
    /// Statements being prepared
    statements: Vec<PreparedStatement>,
    /// Current statement index we're processing responses for
    current_stmt: usize,
}

impl BatchPrepareStateMachine {
    /// Create a new batch prepare state machine.
    ///
    /// Writes all Parse + DescribeStatement messages followed by Sync to the buffer.
    pub fn new(
        buffer_set: &mut BufferSet,
        queries: &[&str],
        start_idx: u64,
        client_connection_id: u64,
    ) -> Result<Self> {
        let statements = buffer_set.write_messages(|buf| {
            let mut statements = Vec::with_capacity(queries.len());
            for (i, query) in queries.iter().enumerate() {
                let idx = start_idx.wrapping_add(i as u64);
                let stmt_name = format!("_zero_s_{}", idx);
                write_parse(buf, &stmt_name, query, &[])?;
                write_describe_statement(buf, &stmt_name)?;
                statements.push(PreparedStatement {
                    idx,
                    param_oids: Vec::new(),
                    row_desc_payload: None,
                    client_connection_id,
                });
            }
            write_sync(buf);
            Ok(statements)
        })?;

        Ok(Self {
            state: State::Processing,
            statements,
            current_stmt: 0,
        })
    }

    /// Take the prepared statements after completion.
    pub fn take_statements(&mut self) -> Vec<PreparedStatement> {
        std::mem::take(&mut self.statements)
    }
}

impl StateMachine for BatchPrepareStateMachine {
    /// Process input and return the next action.
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        // Handle error response
        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(buffer_set.payload())?.into_error();
            return match error.is_connection_broken() {
                true => Err(error),
                false => Ok(Action::NonFatalError(error)),
            };
        }

        match self.state {
            State::Processing => match type_byte {
                msg_type::PARSE_COMPLETE => {
                    ParseComplete::parse(buffer_set.payload())?;
                    Ok(Action::ReadMessage)
                }
                msg_type::PARAMETER_DESCRIPTION => {
                    let param_desc = ParameterDescription::parse(buffer_set.payload())?;
                    if self.current_stmt < self.statements.len() {
                        self.statements[self.current_stmt].param_oids = param_desc.oids().to_vec();
                    }
                    Ok(Action::ReadMessage)
                }
                msg_type::ROW_DESCRIPTION => {
                    if self.current_stmt < self.statements.len() {
                        self.statements[self.current_stmt].row_desc_payload =
                            Some(buffer_set.payload().to_vec());
                    }
                    self.current_stmt += 1;
                    Ok(Action::ReadMessage)
                }
                msg_type::NO_DATA => {
                    NoData::parse(buffer_set.payload())?;
                    // Statement doesn't return rows
                    self.current_stmt += 1;
                    Ok(Action::ReadMessage)
                }
                msg_type::READY_FOR_QUERY => {
                    let ready = ReadyForQuery::parse(buffer_set.payload())?;
                    let transaction_status = ready.transaction_status()?;
                    self.state = State::Finished;
                    Ok(Action::ReadyForQuery(transaction_status))
                }
                _ => Err(Error::ProtocolBug(format!(
                    "Unexpected message in batch prepare: '{}'",
                    type_byte as char
                ))),
            },
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected state {:?}",
                self.state
            ))),
        }
    }
}
