//! Action types for state machine I/O requests.

use crate::error::{Error, Result, ServerError};
use crate::protocol::backend::auth::{NotificationResponse, ParameterStatus};
use crate::protocol::backend::{NoticeResponse, RawMessage, msg_type};
use crate::protocol::types::TransactionStatus;

/// Action requested by a state machine.
#[derive(Debug)]
pub enum Action {
    ReadMessage,

    /// A server error occurred, but the connection is clean (ReadyForQuery received).
    /// The driver should return this error to the caller.
    NonFatalError(Error),

    ReadyForQuery(TransactionStatus),

    /// The state machine has finished successfully.
    Finished,
}

#[derive(Debug)]
pub enum StartupAction {
    ReadByte,

    ReadMessage,

    TlsHandshake,

    ScramStep,

    #[cfg(feature = "auth-gss")]
    GssStep,

    ReadyForQuery(TransactionStatus),
}

/// Asynchronous message from the server.
///
/// These can arrive at any time during query execution.
#[derive(Debug, Clone)]
pub enum AsyncMessage {
    /// Notification from LISTEN/NOTIFY.
    Notification {
        /// PID of the notifying backend process
        pid: u32,
        /// Channel name
        channel: String,
        /// Notification payload
        payload: String,
    },

    /// Non-fatal notice/warning from server.
    Notice(ServerError),

    /// Server parameter value changed.
    ParameterChanged {
        /// Parameter name
        name: String,
        /// New value
        value: String,
    },
}

impl AsyncMessage {
    pub(crate) fn parse(msg: &RawMessage<'_>) -> Result<Self> {
        match msg.type_byte {
            msg_type::NOTICE_RESPONSE => {
                let notice = NoticeResponse::parse(msg.payload)?;
                Ok(Self::Notice(notice.0))
            }
            msg_type::PARAMETER_STATUS => {
                let param = ParameterStatus::parse(msg.payload)?;
                Ok(Self::ParameterChanged {
                    name: param.name.to_string(),
                    value: param.value.to_string(),
                })
            }
            msg_type::NOTIFICATION_RESPONSE => {
                let notification = NotificationResponse::parse(msg.payload)?;
                Ok(Self::Notification {
                    pid: notification.pid,
                    channel: notification.channel.to_string(),
                    payload: notification.payload.to_string(),
                })
            }
            _ => Err(Error::ProtocolBug(format!(
                "Unknown async message type: '{}'",
                msg.type_byte as char
            ))),
        }
    }
}
