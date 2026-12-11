use crate::protocol::backend::{ReadyForQuery, msg_type};

const SIZEOF_MESSAGE_LENGTH: u32 = size_of::<u32>() as u32;
const SIZEOF_NUL: u32 = 1;

/// Largest buffer the server allocates, which caps a field and a message payload.
pub const SERVER_MAX_ALLOC_SIZE: u32 = 0x3fff_ffff;

/// Includes the 4-byte length, excludes the 1-byte type.
pub const LARGE_MESSAGE_LIMIT_FROM_CLIENT: u32 = SERVER_MAX_ALLOC_SIZE - SIZEOF_NUL;

/// Includes the 4-byte length, excludes the 1-byte type.
pub const LARGE_MESSAGE_LIMIT_FROM_SERVER: u32 =
    SERVER_MAX_ALLOC_SIZE - SIZEOF_NUL + SIZEOF_MESSAGE_LENGTH;

/// Includes the 4-byte length, excludes the 1-byte type.
pub const SMALL_MESSAGE_LIMIT_FROM_CLIENT: u32 = 10_000;

pub const MAX_STARTUP_MESSAGE_LENGTH: u32 = 30_000;

pub const SHORT_MESSAGE_LIMIT_FROM_SERVER: u32 = 30_000;

pub const fn message_limit_from_server(message_type: u8) -> u32 {
    match message_type {
        msg_type::COPY_DATA => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::DATA_ROW => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::ERROR_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::FUNCTION_CALL_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::NOTICE_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::NOTIFICATION_RESPONSE => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::ROW_DESCRIPTION => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::PARAMETER_DESCRIPTION => LARGE_MESSAGE_LIMIT_FROM_SERVER,
        msg_type::PARSE_COMPLETE => SIZEOF_MESSAGE_LENGTH,
        msg_type::BIND_COMPLETE => SIZEOF_MESSAGE_LENGTH,
        msg_type::CLOSE_COMPLETE => SIZEOF_MESSAGE_LENGTH,
        msg_type::NO_DATA => SIZEOF_MESSAGE_LENGTH,
        msg_type::PORTAL_SUSPENDED => SIZEOF_MESSAGE_LENGTH,
        msg_type::EMPTY_QUERY_RESPONSE => SIZEOF_MESSAGE_LENGTH,
        msg_type::READY_FOR_QUERY => SIZEOF_MESSAGE_LENGTH + size_of::<ReadyForQuery>() as u32,
        _ => SHORT_MESSAGE_LIMIT_FROM_SERVER,
    }
}
