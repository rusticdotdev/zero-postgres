/// Constants.
///
/// They are collected from the official documentation and server code.
///
/// When talking about message size limits, a message length includes the size of the message length itself (4 bytes).
///
use crate::error::Result;
use crate::protocol::backend::{ReadyForQuery, msg_type, protocol_bug};
use crate::protocol::frontend::msg_type as frontend_msg_type;

const SIZEOF_MESSAGE_LENGTH: u32 = size_of::<u32>() as u32;
const SIZEOF_NUL: u32 = 1;
const MAX_CANCEL_KEY_LENGTH: u32 = 256;
const SERVER_COMPLETION_TAG_BUFSIZE: u32 = 64;
const SERVER_MAX_AUTH_TOKEN_LENGTH: u32 = 0xffff;
const SERVER_MAX_TUPLE_ATTRIBUTE_NUMBER: u32 = 1664;
const COPY_RESPONSE_LIMIT: u32 =
    SIZEOF_MESSAGE_LENGTH + 1 + 2 + 2 * SERVER_MAX_TUPLE_ATTRIBUTE_NUMBER;

pub(crate) const SQLSTATE_QUERY_CANCELED: &str = "57014";

pub(crate) const RAISE_ERROR_BEFORE_SYNC_SQL: &str = "_zero_raise_error_before_sync";

pub(crate) const WRITE_BUFFER_FLUSH_THRESHOLD: usize = 64 * 1024;

/// Largest buffer the server allocates, which caps a field and a message payload.
pub const SERVER_MAX_ALLOC_SIZE: u32 = 0x3fff_ffff;

pub const LARGE_MESSAGE_LIMIT_FROM_CLIENT: u32 = SERVER_MAX_ALLOC_SIZE - SIZEOF_NUL;

pub const LARGE_MESSAGE_LIMIT_FROM_SERVER: u32 =
    SERVER_MAX_ALLOC_SIZE - SIZEOF_NUL + SIZEOF_MESSAGE_LENGTH;

pub const SMALL_MESSAGE_LIMIT_FROM_CLIENT: u32 = 10_000;

pub const STARTUP_PACKET_LIMIT_FROM_CLIENT: u32 =
    // from pg server codebase
    10_000 + SIZEOF_MESSAGE_LENGTH;

// This arbitrary number is from libpq
pub const SERVER_CONNECTION_PHASE_MESSAGE_LENGTH: u32 = 30_000;

// This arbitrary number is from libpq
pub const SERVER_CONNECTION_PHASE_AUTHENTICATION_LENGTH: u32 = 2_000;

pub fn message_limit_from_server(message_type: u8) -> Result<u32> {
    let limit = match message_type {
        msg_type::COPY_DATA => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::DATA_ROW => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::ERROR_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::FUNCTION_CALL_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::NOTICE_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::NOTIFICATION_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::ROW_DESCRIPTION => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::PARAMETER_DESCRIPTION => SIZEOF_MESSAGE_LENGTH + 2 + 4 * u16::MAX as u32,
        msg_type::COMMAND_COMPLETE => SIZEOF_MESSAGE_LENGTH + SERVER_COMPLETION_TAG_BUFSIZE,
        msg_type::COPY_IN_RESPONSE => COPY_RESPONSE_LIMIT,
        msg_type::COPY_OUT_RESPONSE => COPY_RESPONSE_LIMIT,
        msg_type::COPY_BOTH_RESPONSE => COPY_RESPONSE_LIMIT,
        msg_type::COPY_DONE => SIZEOF_MESSAGE_LENGTH,
        msg_type::PARSE_COMPLETE => SIZEOF_MESSAGE_LENGTH,
        msg_type::BIND_COMPLETE => SIZEOF_MESSAGE_LENGTH,
        msg_type::CLOSE_COMPLETE => SIZEOF_MESSAGE_LENGTH,
        msg_type::NO_DATA => SIZEOF_MESSAGE_LENGTH,
        msg_type::PORTAL_SUSPENDED => SIZEOF_MESSAGE_LENGTH,
        msg_type::EMPTY_QUERY_RESPONSE => SIZEOF_MESSAGE_LENGTH,
        msg_type::READY_FOR_QUERY => SIZEOF_MESSAGE_LENGTH + size_of::<ReadyForQuery>() as u32,
        msg_type::PARAMETER_STATUS => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::AUTHENTICATION => SERVER_CONNECTION_PHASE_AUTHENTICATION_LENGTH,
        msg_type::NEGOTIATE_PROTOCOL_VERSION => {
            // from pg server codebase
            SIZEOF_MESSAGE_LENGTH + 4 + 4 + 10_000
        }
        msg_type::BACKEND_KEY_DATA => SIZEOF_MESSAGE_LENGTH + 4 + MAX_CANCEL_KEY_LENGTH,
        _ => return protocol_bug("unknown backend message type"),
    };
    Ok(limit)
}

pub fn message_limit_from_client(message_type: u8) -> Result<u32> {
    let limit = match message_type {
        frontend_msg_type::QUERY => LARGE_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::FUNCTION_CALL => LARGE_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::COPY_DATA => LARGE_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::BIND => LARGE_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::PARSE => LARGE_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::PASSWORD => SERVER_MAX_AUTH_TOKEN_LENGTH,
        frontend_msg_type::EXECUTE => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::DESCRIBE => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::CLOSE => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::SYNC => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::FLUSH => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::COPY_DONE => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::COPY_FAIL => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        frontend_msg_type::TERMINATE => SMALL_MESSAGE_LIMIT_FROM_CLIENT,
        _ => return protocol_bug("unknown frontend message type"),
    };
    Ok(limit)
}
