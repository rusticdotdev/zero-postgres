//! Sans-I/O state machines for PostgreSQL protocol.
//!
//! These state machines handle the protocol logic without performing any I/O.
//! They produce `Action` values that tell the caller what to do next.

pub mod action;
pub mod batch_prepare;
pub mod connection;
pub mod copy;
pub mod extended;
pub mod pipeline;
pub mod simple_query;

pub use action::{Action, AsyncMessage};
pub use connection::ConnectionStateMachine;
pub use extended::ExtendedQueryStateMachine;
pub use simple_query::SimpleQueryStateMachine;

use crate::buffer_set::BufferSet;
use crate::conversion::ConnContext;
use crate::error::{Error, Result};

/// Trait for state machines that can be driven by a connection.
pub trait StateMachine {
    /// Process input and return the next action to perform.
    ///
    /// The driver should:
    /// 1. Call `step()` to get the next action
    /// 2. Perform the action (read/write/tls handshake)
    /// 3. Repeat until `Action::Finished`
    ///
    /// When `Action::Write` is returned, the driver should write
    /// `buffer_set.write_buffer` to the socket.
    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action>;
}

pub(crate) fn call_handler<E>(
    handler_error: &mut Option<E>,
    call: impl FnOnce() -> std::result::Result<(), E>,
) {
    match handler_error {
        Some(_) => {}
        None => *handler_error = call().err(),
    }
}

pub(crate) fn merge_handler_error<T, E: From<Error>>(
    library_result: Result<T>,
    handler_error: Option<E>,
) -> std::result::Result<T, E> {
    match (library_result, handler_error) {
        (Err(error), _) if error.is_connection_broken() => Err(error.into()),
        (_, Some(handler_error)) => Err(handler_error),
        (Err(error), None) => Err(error.into()),
        (Ok(value), None) => Ok(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler::DropHandler;
    use crate::protocol::backend::msg_type;
    use crate::state::batch_prepare::BatchPrepareStateMachine;
    use crate::state::extended::{BatchStateMachine, SyncStateMachine};

    fn error_response_payload(severity: &str, code: &str) -> Vec<u8> {
        let mut payload = Vec::new();
        for (field, value) in [
            (b'S', severity),
            (b'V', severity),
            (b'C', code),
            (b'M', "error"),
        ] {
            payload.push(field);
            payload.extend_from_slice(value.as_bytes());
            payload.push(0);
        }
        payload.push(0);
        payload
    }

    fn step_error_response(
        machine: &mut impl StateMachine,
        severity: &str,
        code: &str,
    ) -> Result<Action> {
        let context = ConnContext::default();
        let mut buffer_set = BufferSet::new();
        machine.step(&mut buffer_set, &context)?;
        buffer_set.type_byte = msg_type::ERROR_RESPONSE;
        buffer_set.read_buffer = error_response_payload(severity, code);
        machine.step(&mut buffer_set, &context)
    }

    fn assert_error_response_severity(
        mut fatal_machine: impl StateMachine,
        mut error_machine: impl StateMachine,
    ) {
        let fatal = step_error_response(&mut fatal_machine, "FATAL", "57P01");
        assert!(
            matches!(&fatal, Err(Error::Server(server)) if server.sqlstate_code() == "57P01"),
            "{:?}",
            fatal.err()
        );
        let error = step_error_response(&mut error_machine, "ERROR", "42601");
        assert!(
            matches!(&error, Ok(Action::NonFatalError(Error::Server(server))) if server.sqlstate_code() == "42601"),
            "{:?}",
            error.err()
        );
    }

    #[test]
    fn simple_query_error_response_severity() {
        let mut buffer_set = BufferSet::new();
        let mut fatal_handler = DropHandler::new();
        let mut error_handler = DropHandler::new();
        assert_error_response_severity(
            SimpleQueryStateMachine::new(&mut fatal_handler, &mut buffer_set, "SELECT 1").unwrap(),
            SimpleQueryStateMachine::new(&mut error_handler, &mut buffer_set, "SELECT 1").unwrap(),
        );
    }

    #[test]
    fn extended_query_error_response_severity() {
        let mut buffer_set = BufferSet::new();
        let mut fatal_handler = DropHandler::new();
        let mut error_handler = DropHandler::new();
        assert_error_response_severity(
            ExtendedQueryStateMachine::prepare(
                &mut fatal_handler,
                &mut buffer_set,
                0,
                0,
                "SELECT 1",
                &[],
            )
            .unwrap(),
            ExtendedQueryStateMachine::prepare(
                &mut error_handler,
                &mut buffer_set,
                0,
                0,
                "SELECT 1",
                &[],
            )
            .unwrap(),
        );
    }

    #[test]
    fn batch_error_response_severity() {
        assert_error_response_severity(BatchStateMachine::new(true), BatchStateMachine::new(true));
    }

    #[test]
    fn sync_error_response_severity() {
        assert_error_response_severity(SyncStateMachine::new(), SyncStateMachine::new());
    }

    #[test]
    fn batch_prepare_error_response_severity() {
        let mut buffer_set = BufferSet::new();
        assert_error_response_severity(
            BatchPrepareStateMachine::new(&mut buffer_set, &["SELECT 1"], 0, 0).unwrap(),
            BatchPrepareStateMachine::new(&mut buffer_set, &["SELECT 1"], 0, 0).unwrap(),
        );
    }

    #[test]
    fn merge_handler_error_prefers_broken_connection_then_handler_error() {
        let broken = merge_handler_error::<(), Error>(
            Err(Error::ConnectionBroken),
            Some(Error::InvalidUsage("handler".into())),
        );
        assert!(matches!(broken, Err(Error::ConnectionBroken)), "{broken:?}");

        let handler = merge_handler_error::<(), Error>(
            Err(Error::PipelineAborted),
            Some(Error::InvalidUsage("handler".into())),
        );
        assert!(
            matches!(&handler, Err(Error::InvalidUsage(message)) if message == "handler"),
            "{handler:?}"
        );

        let handler_after_ok =
            merge_handler_error::<(), Error>(Ok(()), Some(Error::ProtocolBug("handler".into())));
        assert!(
            matches!(&handler_after_ok, Err(Error::ProtocolBug(message)) if message == "handler"),
            "{handler_after_ok:?}"
        );

        let library = merge_handler_error::<(), Error>(Err(Error::PipelineAborted), None);
        assert!(
            matches!(library, Err(Error::PipelineAborted)),
            "{library:?}"
        );

        let ok = merge_handler_error::<u8, Error>(Ok(3), None);
        assert!(matches!(ok, Ok(3)), "{ok:?}");
    }

    #[test]
    fn call_handler_keeps_first_error_and_stops_calling() {
        let mut handler_error = None;
        let mut calls = 0;
        for value in 1..=3 {
            call_handler(&mut handler_error, || {
                calls += 1;
                Err(value)
            });
        }
        assert_eq!(handler_error, Some(1));
        assert_eq!(calls, 1);
    }
}
