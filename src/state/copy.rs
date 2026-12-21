//! COPY sub-protocol state machines.

use std::ops::Range;

use crate::buffer_set::BufferSet;
use crate::consts::LARGE_MESSAGE_LIMIT_FROM_CLIENT;
use crate::conversion::{ConnContext, ToParams};
use crate::error::{Error, Result};
use crate::protocol::backend::{
    CommandComplete, CopyDone, ErrorResponse, RawMessage, ReadyForQuery, msg_type,
};
use crate::protocol::codec::{read_u8, write_i16, write_i32, write_u8, write_u16, write_u32};
use crate::protocol::frontend::{
    begin_copy_data, end_copy_data, write_copy_done, write_copy_fail, write_query,
};
use crate::protocol::types::{FormatCode, Oid};

use super::StateMachine;
use super::action::{Action, AsyncMessage};

const NOT_COPY_OUT: &str = "Conn::copy_out requires a single `COPY .. TO STDOUT` statement";
const NOT_COPY_IN: &str = "Conn::copy_in requires a single `COPY .. FROM STDIN` statement";
const COPY_IN_CLOSURE_FAILED: &str = "the Conn::copy_in closure returned an error";
const BINARY_SIGNATURE: [u8; 11] = *b"PGCOPY\n\xff\r\n\0";
const BINARY_CRITICAL_FLAGS: u32 = 0xffff_0000;
const BINARY_HEADER: [u8; 19] = *b"PGCOPY\n\xff\r\n\0\0\0\0\0\0\0\0\0";
const BINARY_TRAILER: i16 = -1;
const COPY_IN_FLUSH_THRESHOLD: usize = 64 * 1024;

pub(crate) fn merge_usage_error(driven: Result<()>, usage: Result<()>) -> Result<()> {
    match (driven, usage) {
        (Err(error), _) if error.is_connection_broken() => Err(error),
        (_, Err(usage_error)) => Err(usage_error),
        (driven, Ok(())) => driven,
    }
}

fn is_binary(copy_response: &[u8]) -> Result<bool> {
    let (format, _) = read_u8(copy_response)?;
    Ok(matches!(
        FormatCode::from_u16(format as u16),
        FormatCode::Binary
    ))
}

fn binary_header_length(copy_data: &[u8]) -> Result<usize> {
    match copy_data.first_chunk::<19>() {
        Some(
            [
                signature @ ..,
                flag_0,
                flag_1,
                flag_2,
                flag_3,
                extension_0,
                extension_1,
                extension_2,
                extension_3,
            ],
        ) if *signature == BINARY_SIGNATURE => {
            let flags = u32::from_be_bytes([*flag_0, *flag_1, *flag_2, *flag_3]);
            let extension_length =
                u32::from_be_bytes([*extension_0, *extension_1, *extension_2, *extension_3]);
            match flags & BINARY_CRITICAL_FLAGS {
                0 => Ok(BINARY_HEADER.len() + extension_length as usize),
                _ => Err(Error::Unsupported(format!(
                    "binary COPY header flags {flags:#010x}"
                ))),
            }
        }
        _ => Err(Error::InvalidUsage(
            "CopyOut::read_row did not find the binary COPY header; it cannot follow CopyOut::read_row_bytes"
                .into(),
        )),
    }
}

fn discard_unexpected_response(buffer_set: &mut BufferSet, usage: &str) -> Result<Action> {
    match buffer_set.type_byte {
        msg_type::COPY_IN_RESPONSE => {
            buffer_set.write_buffer.clear();
            write_copy_fail(&mut buffer_set.write_buffer, usage)?;
            Ok(Action::WriteAndReadMessage)
        }
        msg_type::ROW_DESCRIPTION
        | msg_type::DATA_ROW
        | msg_type::COMMAND_COMPLETE
        | msg_type::EMPTY_QUERY_RESPONSE
        | msg_type::COPY_OUT_RESPONSE
        | msg_type::COPY_DATA
        | msg_type::COPY_DONE => Ok(Action::ReadMessage),
        type_byte => Err(Error::ProtocolBug(format!(
            "Unexpected message '{}' in place of a COPY response",
            type_byte as char
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyOutState {
    Initial,
    WaitingCopyOutResponse,
    CopyOutMode,
    CopyOutModePaused,
    WaitingCommandComplete,
    WaitingReadyForQuery,
    Finished,
}

pub struct CopyOutStateMachine {
    state: CopyOutState,
    discard_copy_data: bool,
    not_copy_out: bool,
    is_binary: bool,
    binary_header_read: bool,
    oid_count: Option<usize>,
    rows: Option<u64>,
}

impl CopyOutStateMachine {
    pub fn new(buffer_set: &mut BufferSet, sql: &str) -> Result<Self> {
        buffer_set.write_buffer.clear();
        write_query(&mut buffer_set.write_buffer, sql)?;

        Ok(Self {
            state: CopyOutState::Initial,
            discard_copy_data: false,
            not_copy_out: false,
            is_binary: false,
            binary_header_read: false,
            oid_count: None,
            rows: None,
        })
    }

    pub fn set_oids(&mut self, buffer_set: &mut BufferSet, oids: &[Oid]) -> Result<()> {
        let Ok(field_count) = u16::try_from(oids.len()) else {
            return Err(Error::InvalidUsage(format!(
                "{} OIDs exceed the protocol limit of {}",
                oids.len(),
                u16::MAX
            )));
        };
        let row_description = &mut buffer_set.column_buffer;
        row_description.clear();
        write_u16(row_description, field_count);
        for &oid in oids {
            write_u8(row_description, 0);
            write_u32(row_description, 0);
            write_i16(row_description, 0);
            write_u32(row_description, oid);
            write_i16(row_description, 0);
            write_i32(row_description, -1);
            write_u16(row_description, FormatCode::Binary as u16);
        }
        self.oid_count = Some(oids.len());
        Ok(())
    }

    pub fn binary_tuple(&mut self, copy_data: &[u8]) -> Result<Option<Range<usize>>> {
        match (self.oid_count, self.is_binary) {
            (None, _) => Err(Error::InvalidUsage(
                "CopyOut::read_row requires CopyOut::set_oids".into(),
            )),
            (Some(_), false) => Err(Error::InvalidUsage(
                "CopyOut::read_row requires `COPY .. TO STDOUT (FORMAT binary)`".into(),
            )),
            (Some(oid_count), true) => {
                let tuple_start = match self.binary_header_read {
                    true => 0,
                    false => binary_header_length(copy_data)?,
                };
                self.binary_header_read = true;
                let field_count = copy_data
                    .get(tuple_start..)
                    .and_then(|tuple| tuple.first_chunk::<2>())
                    .map(|field_count| i16::from_be_bytes(*field_count));
                match field_count {
                    Some(BINARY_TRAILER) => Ok(None),
                    Some(field_count) if usize::try_from(field_count) == Ok(oid_count) => {
                        Ok(Some(tuple_start..copy_data.len()))
                    }
                    Some(field_count) => Err(Error::InvalidUsage(format!(
                        "row has {field_count} fields, but CopyOut::set_oids was given {oid_count}"
                    ))),
                    None => Err(Error::ProtocolBug(
                        "binary COPY tuple has no field count".into(),
                    )),
                }
            }
        }
    }

    pub fn discard_remaining_copy_data(&mut self) {
        self.discard_copy_data = true;
    }

    pub fn has_copy_data(&self) -> bool {
        self.state == CopyOutState::CopyOutModePaused
    }

    pub fn is_finished(&self) -> bool {
        self.state == CopyOutState::Finished
    }

    pub fn is_binary(&self) -> bool {
        self.is_binary
    }

    pub fn rows(&self) -> Option<u64> {
        self.rows
    }

    pub fn check_copy_out(&self) -> Result<()> {
        match self.not_copy_out {
            true => Err(Error::InvalidUsage(NOT_COPY_OUT.into())),
            false => Ok(()),
        }
    }

    fn handle_message(&mut self, buffer_set: &mut BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            let msg = RawMessage::new(type_byte, &buffer_set.read_buffer);
            return Ok(Action::HandleAsyncMessageAndReadMessage(
                AsyncMessage::parse(&msg)?,
            ));
        }

        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
            return match error.is_connection_broken() {
                true => Err(error),
                false => {
                    self.state = CopyOutState::WaitingReadyForQuery;
                    Ok(Action::NonFatalError(error))
                }
            };
        }

        match (self.state, type_byte) {
            (CopyOutState::WaitingCopyOutResponse, msg_type::COPY_OUT_RESPONSE) => {
                self.is_binary = is_binary(&buffer_set.read_buffer)?;
                self.state = CopyOutState::CopyOutMode;
                Ok(Action::ReadMessage)
            }
            (CopyOutState::CopyOutMode, msg_type::COPY_DATA) => match self.discard_copy_data {
                true => Ok(Action::ReadMessage),
                false => {
                    self.state = CopyOutState::CopyOutModePaused;
                    Ok(Action::Finished)
                }
            },
            (CopyOutState::CopyOutMode, msg_type::COPY_DONE) => {
                CopyDone::parse(&buffer_set.read_buffer)?;
                self.state = CopyOutState::WaitingCommandComplete;
                Ok(Action::ReadMessage)
            }
            (CopyOutState::WaitingCommandComplete, msg_type::COMMAND_COMPLETE) => {
                self.rows = CommandComplete::parse(&buffer_set.read_buffer)?.rows_affected();
                self.state = CopyOutState::WaitingReadyForQuery;
                Ok(Action::ReadMessage)
            }
            (CopyOutState::WaitingReadyForQuery, msg_type::READY_FOR_QUERY) => {
                let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
                let transaction_status = ready.transaction_status()?;
                self.state = CopyOutState::Finished;
                Ok(Action::ReadyForQuery(transaction_status))
            }
            (CopyOutState::WaitingCopyOutResponse | CopyOutState::WaitingReadyForQuery, _) => {
                let action = discard_unexpected_response(buffer_set, NOT_COPY_OUT)?;
                self.not_copy_out = true;
                self.state = CopyOutState::WaitingReadyForQuery;
                Ok(action)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected message '{}' in copy-out state {:?}",
                type_byte as char, self.state
            ))),
        }
    }
}

impl StateMachine for CopyOutStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        match self.state {
            CopyOutState::Initial => {
                self.state = CopyOutState::WaitingCopyOutResponse;
                Ok(Action::WriteAndReadMessage)
            }
            CopyOutState::CopyOutModePaused => {
                self.state = CopyOutState::CopyOutMode;
                Ok(Action::ReadMessage)
            }
            CopyOutState::WaitingCopyOutResponse
            | CopyOutState::CopyOutMode
            | CopyOutState::WaitingCommandComplete
            | CopyOutState::WaitingReadyForQuery => self.handle_message(buffer_set),
            CopyOutState::Finished => Err(Error::ProtocolBug(
                "copy-out state machine stepped after it finished".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyInState {
    Initial,
    WaitingCopyInResponse,
    CopyInMode,
    CopyDataWritten,
    CopyDataSent,
    CopyDoneWritten,
    CopyFailWritten,
    WaitingCommandComplete,
    WaitingErrorResponse,
    WaitingReadyForQuery,
    Finished,
}

pub struct CopyInStateMachine {
    state: CopyInState,
    not_copy_in: bool,
    is_binary: bool,
    binary_header_written: bool,
    bytes_pushed: bool,
    natural_oids: Option<Vec<Oid>>,
    rows: Option<u64>,
}

impl CopyInStateMachine {
    pub fn new(buffer_set: &mut BufferSet, sql: &str) -> Result<Self> {
        buffer_set.write_buffer.clear();
        write_query(&mut buffer_set.write_buffer, sql)?;

        Ok(Self {
            state: CopyInState::Initial,
            not_copy_in: false,
            is_binary: false,
            binary_header_written: false,
            bytes_pushed: false,
            natural_oids: None,
            rows: None,
        })
    }

    pub fn rows(&self) -> Option<u64> {
        self.rows
    }

    pub fn check_copy_in(&self) -> Result<()> {
        match self.not_copy_in {
            true => Err(Error::InvalidUsage(NOT_COPY_IN.into())),
            false => Ok(()),
        }
    }

    pub fn push<R: ToParams>(
        &mut self,
        buffer_set: &mut BufferSet,
        row: &R,
        context: &ConnContext,
    ) -> Result<()> {
        match (self.state, self.is_binary, self.bytes_pushed) {
            (CopyInState::CopyInMode, true, false) => {
                let buf = &mut buffer_set.write_buffer;
                let row_start = buf.len();
                let natural_oids = match self.natural_oids.take() {
                    Some(natural_oids) => natural_oids,
                    None => row.natural_oids(context)?,
                };
                let written =
                    write_binary_row(buf, row, &natural_oids, self.binary_header_written, context);
                self.natural_oids = Some(natural_oids);
                match written {
                    Ok(()) => {
                        self.binary_header_written = true;
                        Ok(())
                    }
                    Err(error) => {
                        buf.truncate(row_start);
                        Err(error)
                    }
                }
            }
            (CopyInState::CopyInMode, _, true) => Err(Error::InvalidUsage(
                "CopyIn::push cannot follow CopyIn::push_bytes".into(),
            )),
            (CopyInState::CopyInMode, false, false) => Err(Error::InvalidUsage(
                "CopyIn::push requires `COPY .. FROM STDIN (FORMAT binary)`".into(),
            )),
            _ => Err(Error::ProtocolBug(format!(
                "row pushed in copy-in state {:?}",
                self.state
            ))),
        }
    }

    pub fn push_bytes(&mut self, buffer_set: &mut BufferSet, bytes: &[u8]) -> Result<usize> {
        match (self.state, self.binary_header_written) {
            (CopyInState::CopyInMode, false) => {
                let buf = &mut buffer_set.write_buffer;
                let room = COPY_IN_FLUSH_THRESHOLD.saturating_sub(buf.len()).max(1);
                let (accepted, _) = bytes.split_at(room.min(bytes.len()));
                if !accepted.is_empty() {
                    begin_copy_data_if_empty(buf);
                    buf.extend_from_slice(accepted);
                    self.bytes_pushed = true;
                }
                Ok(accepted.len())
            }
            (CopyInState::CopyInMode, true) => Err(Error::InvalidUsage(
                "CopyIn::push_bytes cannot follow CopyIn::push".into(),
            )),
            _ => Err(Error::ProtocolBug(format!(
                "bytes pushed in copy-in state {:?}",
                self.state
            ))),
        }
    }

    pub fn write_buffer_is_full(&self, buffer_set: &BufferSet) -> bool {
        buffer_set.write_buffer.len() >= COPY_IN_FLUSH_THRESHOLD
    }

    pub fn flush(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        end_copy_data(&mut buffer_set.write_buffer)?;
        self.state = CopyInState::CopyDataWritten;
        Ok(())
    }

    pub fn copy_done(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        let buf = &mut buffer_set.write_buffer;
        match (
            self.is_binary,
            self.bytes_pushed,
            self.binary_header_written,
        ) {
            (true, false, true) => {
                begin_copy_data_if_empty(buf);
                write_i16(buf, BINARY_TRAILER);
            }
            (true, false, false) => {
                begin_copy_data_if_empty(buf);
                buf.extend_from_slice(&BINARY_HEADER);
                write_i16(buf, BINARY_TRAILER);
            }
            (false, _, _) | (true, true, _) => {}
        }
        match buf.is_empty() {
            true => {}
            false => end_copy_data(buf)?,
        }
        write_copy_done(buf);
        self.state = CopyInState::CopyDoneWritten;
        Ok(())
    }

    pub fn copy_fail(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        buffer_set.write_buffer.clear();
        write_copy_fail(&mut buffer_set.write_buffer, COPY_IN_CLOSURE_FAILED)?;
        self.state = CopyInState::CopyFailWritten;
        Ok(())
    }

    fn handle_message(&mut self, buffer_set: &mut BufferSet) -> Result<Action> {
        let type_byte = buffer_set.type_byte;

        if RawMessage::is_async_type(type_byte) {
            let msg = RawMessage::new(type_byte, &buffer_set.read_buffer);
            return Ok(Action::HandleAsyncMessageAndReadMessage(
                AsyncMessage::parse(&msg)?,
            ));
        }

        if type_byte == msg_type::ERROR_RESPONSE {
            let error = ErrorResponse::parse(&buffer_set.read_buffer)?.into_error();
            return match error.is_connection_broken() {
                true => Err(error),
                false => {
                    self.state = CopyInState::WaitingReadyForQuery;
                    Ok(Action::NonFatalError(error))
                }
            };
        }

        match (self.state, type_byte) {
            (CopyInState::WaitingCopyInResponse, msg_type::COPY_IN_RESPONSE) => {
                self.is_binary = is_binary(&buffer_set.read_buffer)?;
                buffer_set.write_buffer.clear();
                self.state = CopyInState::CopyInMode;
                Ok(Action::Finished)
            }
            (CopyInState::WaitingCommandComplete, msg_type::COMMAND_COMPLETE) => {
                self.rows = CommandComplete::parse(&buffer_set.read_buffer)?.rows_affected();
                self.state = CopyInState::WaitingReadyForQuery;
                Ok(Action::ReadMessage)
            }
            (CopyInState::WaitingReadyForQuery, msg_type::READY_FOR_QUERY) => {
                let ready = ReadyForQuery::parse(&buffer_set.read_buffer)?;
                let transaction_status = ready.transaction_status()?;
                self.state = CopyInState::Finished;
                Ok(Action::ReadyForQuery(transaction_status))
            }
            (CopyInState::WaitingCopyInResponse | CopyInState::WaitingReadyForQuery, _) => {
                let action = discard_unexpected_response(buffer_set, NOT_COPY_IN)?;
                self.not_copy_in = true;
                self.state = CopyInState::WaitingReadyForQuery;
                Ok(action)
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unexpected message '{}' in copy-in state {:?}",
                type_byte as char, self.state
            ))),
        }
    }
}

fn begin_copy_data_if_empty(buf: &mut Vec<u8>) {
    if buf.is_empty() {
        begin_copy_data(buf);
    }
}

fn write_binary_row<R: ToParams>(
    buf: &mut Vec<u8>,
    row: &R,
    natural_oids: &[Oid],
    binary_header_written: bool,
    context: &ConnContext,
) -> Result<()> {
    let field_count = match (
        row.param_count() == natural_oids.len(),
        i16::try_from(row.param_count()),
    ) {
        (true, Ok(field_count)) => field_count,
        (false, _) => {
            return Err(Error::InvalidUsage(format!(
                "row has {} fields, but the first row had {}",
                row.param_count(),
                natural_oids.len()
            )));
        }
        (true, Err(_)) => {
            return Err(Error::InvalidUsage(format!(
                "{} fields exceed the COPY limit of {}",
                row.param_count(),
                i16::MAX
            )));
        }
    };
    begin_copy_data_if_empty(buf);
    match binary_header_written {
        true => {}
        false => buf.extend_from_slice(&BINARY_HEADER),
    }
    write_i16(buf, field_count);
    row.encode(natural_oids, buf, context)?;
    match u32::try_from(buf.len()) {
        Ok(len) if len <= LARGE_MESSAGE_LIMIT_FROM_CLIENT => Ok(()),
        _ => Err(Error::InvalidUsage(format!(
            "row does not fit in a CopyData message of at most {LARGE_MESSAGE_LIMIT_FROM_CLIENT} bytes"
        ))),
    }
}

impl StateMachine for CopyInStateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, _context: &ConnContext) -> Result<Action> {
        match self.state {
            CopyInState::Initial => {
                self.state = CopyInState::WaitingCopyInResponse;
                Ok(Action::WriteAndReadMessage)
            }
            CopyInState::CopyDataWritten => {
                self.state = CopyInState::CopyDataSent;
                Ok(Action::Write)
            }
            CopyInState::CopyDataSent => {
                buffer_set.write_buffer.clear();
                self.state = CopyInState::CopyInMode;
                Ok(Action::Finished)
            }
            CopyInState::CopyDoneWritten => {
                self.state = CopyInState::WaitingCommandComplete;
                Ok(Action::WriteAndReadMessage)
            }
            CopyInState::CopyFailWritten => {
                self.state = CopyInState::WaitingErrorResponse;
                Ok(Action::WriteAndReadMessage)
            }
            CopyInState::WaitingCopyInResponse
            | CopyInState::WaitingCommandComplete
            | CopyInState::WaitingErrorResponse
            | CopyInState::WaitingReadyForQuery => self.handle_message(buffer_set),
            CopyInState::CopyInMode | CopyInState::Finished => Err(Error::ProtocolBug(format!(
                "copy-in state machine stepped in state {:?}",
                self.state
            ))),
        }
    }
}
