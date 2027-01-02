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

pub use action::{Action, AsyncMessage, StartupAction};
pub use connection::ConnectionStateMachine;
pub use extended::ExtendedQueryStateMachine;
pub use simple_query::SimpleQueryStateMachine;

use crate::buffer_set::BufferSet;
use crate::conversion::ConnContext;
use crate::error::{Error, Result};
use crate::protocol::backend::msg_type;
use crate::util::merge_error;

pub(crate) const COPY_IN_RESPONSE_TO_QUERY: &str = "`COPY .. FROM STDIN` requires Conn::copy_in";
const COPY_OUT_RESPONSE_TO_QUERY: &str = "`COPY .. TO STDOUT` requires Conn::copy_out";
pub(crate) const TRANSACTION_ENDED_BY_QUERY: &str =
    "`COMMIT` or `ROLLBACK` inside Conn::transaction requires returning Ok or Err from the closure";
pub(crate) const OK_AFTER_FAILED_QUERY: &str = "the transaction was rolled back because a query failed, but the Conn::transaction closure returned Ok; return the error";

/// Trait for state machines that can be driven by a connection.
pub trait StateMachine {
    fn step(&mut self, buffer_set: &mut BufferSet, context: &ConnContext) -> Result<Action>;

    fn expects_message(&self) -> bool {
        true
    }
}

pub(crate) fn reject_copy_response(type_byte: u8) -> Result<()> {
    match type_byte {
        msg_type::COPY_IN_RESPONSE => Err(Error::Unsupported(COPY_IN_RESPONSE_TO_QUERY.into())),
        msg_type::COPY_OUT_RESPONSE => Err(Error::Unsupported(COPY_OUT_RESPONSE_TO_QUERY.into())),
        _ => Ok(()),
    }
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

pub(crate) fn merge_handler_result<T, E: From<Error>>(
    library_result: Result<T>,
    handler_error: Option<E>,
) -> std::result::Result<T, E> {
    match (library_result, handler_error) {
        (Err(error), Some(handler_error)) => Err(merge_error(handler_error, error)),
        (Ok(_), Some(handler_error)) => Err(handler_error),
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
    use crate::state::extended::{
        BatchStateMachine, ExecutePortalStateMachine, PreparedStatement, SyncStateMachine,
    };
    use crate::state::pipeline::{PipelineDrainStateMachine, PipelineReadStateMachine};
    use crate::statement::Statement;

    #[test]
    fn prepared_statement_name_fits_the_largest_idx() {
        let statement = PreparedStatement::new(u64::MAX, 0);
        assert_eq!(statement.name(), "_zero_s_18446744073709551615");
    }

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
        buffer_set.receive(
            msg_type::ERROR_RESPONSE,
            &error_response_payload(severity, code),
        );
        buffer_set.next_message(None)?;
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

    fn batch_machine<'a>(
        handler: &'a mut DropHandler,
        buffer_set: &mut BufferSet,
    ) -> BatchStateMachine<'a, DropHandler> {
        BatchStateMachine::new(
            handler,
            buffer_set,
            Statement::Sql("SELECT 1".into()),
            &(),
            &ConnContext::default(),
        )
        .unwrap()
    }

    #[test]
    fn batch_rejects_ready_for_query_before_sync() {
        let mut buffer_set = BufferSet::new();
        let mut handler = DropHandler::new();
        let mut machine = batch_machine(&mut handler, &mut buffer_set);
        for type_byte in [
            msg_type::PARSE_COMPLETE,
            msg_type::BIND_COMPLETE,
            msg_type::NO_DATA,
            msg_type::EMPTY_QUERY_RESPONSE,
        ] {
            let result = step_message(&mut machine, type_byte);
            assert!(matches!(result, Ok(Action::ReadMessage)), "{result:?}");
        }
        assert!(!machine.expects_message());
        let result = step_message(&mut machine, msg_type::READY_FOR_QUERY);
        assert!(matches!(result, Err(Error::ProtocolBug(_))), "{result:?}");
    }

    #[test]
    fn batch_requires_raised_error_before_ready_for_query() {
        let mut buffer_set = BufferSet::new();
        let mut handler = DropHandler::new();
        let mut machine = batch_machine(&mut handler, &mut buffer_set);
        machine.raise_error_before_sync(&mut buffer_set).unwrap();
        for type_byte in [msg_type::PARSE_COMPLETE, msg_type::DATA_ROW] {
            let result = step_message(&mut machine, type_byte);
            assert!(matches!(result, Ok(Action::ReadMessage)), "{result:?}");
        }
        let result = step_message(&mut machine, msg_type::READY_FOR_QUERY);
        assert!(matches!(result, Err(Error::ProtocolBug(_))), "{result:?}");
    }

    #[test]
    fn batch_error_response_severity() {
        let mut buffer_set = BufferSet::new();
        let mut fatal_handler = DropHandler::new();
        let mut error_handler = DropHandler::new();
        assert_error_response_severity(
            batch_machine(&mut fatal_handler, &mut buffer_set),
            batch_machine(&mut error_handler, &mut buffer_set),
        );
    }

    #[test]
    fn sync_error_response_severity() {
        let mut buffer_set = BufferSet::new();
        assert_error_response_severity(
            SyncStateMachine::new(&mut buffer_set),
            SyncStateMachine::new(&mut buffer_set),
        );
    }

    #[test]
    fn batch_prepare_error_response_severity() {
        let mut buffer_set = BufferSet::new();
        assert_error_response_severity(
            BatchPrepareStateMachine::new(&mut buffer_set, &["SELECT 1"], 0, 0).unwrap(),
            BatchPrepareStateMachine::new(&mut buffer_set, &["SELECT 1"], 0, 0).unwrap(),
        );
    }

    fn step_message(machine: &mut impl StateMachine, type_byte: u8) -> Result<Action> {
        let context = ConnContext::default();
        let mut buffer_set = BufferSet::new();
        buffer_set.type_byte = type_byte;
        machine.step(&mut buffer_set, &context)
    }

    fn assert_copy_responses_rejected(
        mut copy_in_machine: impl StateMachine,
        mut copy_out_machine: impl StateMachine,
    ) {
        let copy_in = step_message(&mut copy_in_machine, msg_type::COPY_IN_RESPONSE);
        assert!(
            matches!(&copy_in, Err(Error::Unsupported(message)) if message == COPY_IN_RESPONSE_TO_QUERY),
            "{copy_in:?}"
        );
        let copy_out = step_message(&mut copy_out_machine, msg_type::COPY_OUT_RESPONSE);
        assert!(
            matches!(&copy_out, Err(Error::Unsupported(message)) if message == COPY_OUT_RESPONSE_TO_QUERY),
            "{copy_out:?}"
        );
    }

    #[test]
    fn reject_copy_response_accepts_other_messages() {
        for type_byte in [
            msg_type::COPY_DATA,
            msg_type::COPY_DONE,
            msg_type::COPY_BOTH_RESPONSE,
            msg_type::DATA_ROW,
            msg_type::COMMAND_COMPLETE,
            msg_type::READY_FOR_QUERY,
            msg_type::ERROR_RESPONSE,
        ] {
            let result = reject_copy_response(type_byte);
            assert!(result.is_ok(), "{}: {result:?}", type_byte as char);
        }
    }

    #[test]
    fn simple_query_rejects_copy_response() {
        let mut buffer_set = BufferSet::new();
        let mut copy_in_handler = DropHandler::new();
        let mut copy_out_handler = DropHandler::new();
        assert_copy_responses_rejected(
            SimpleQueryStateMachine::new(
                &mut copy_in_handler,
                &mut buffer_set,
                "COPY t FROM STDIN",
            )
            .unwrap(),
            SimpleQueryStateMachine::new(
                &mut copy_out_handler,
                &mut buffer_set,
                "COPY t TO STDOUT",
            )
            .unwrap(),
        );
    }

    #[test]
    fn extended_query_rejects_copy_response() {
        let mut buffer_set = BufferSet::new();
        let mut copy_in_handler = DropHandler::new();
        let mut copy_out_handler = DropHandler::new();
        assert_copy_responses_rejected(
            ExtendedQueryStateMachine::prepare(
                &mut copy_in_handler,
                &mut buffer_set,
                0,
                0,
                "COPY t FROM STDIN",
                &[],
            )
            .unwrap(),
            ExtendedQueryStateMachine::prepare(
                &mut copy_out_handler,
                &mut buffer_set,
                0,
                0,
                "COPY t TO STDOUT",
                &[],
            )
            .unwrap(),
        );
    }

    #[test]
    fn batch_rejects_copy_response() {
        let mut buffer_set = BufferSet::new();
        let mut copy_in_handler = DropHandler::new();
        let mut copy_out_handler = DropHandler::new();
        assert_copy_responses_rejected(
            batch_machine(&mut copy_in_handler, &mut buffer_set),
            batch_machine(&mut copy_out_handler, &mut buffer_set),
        );
    }

    #[test]
    fn execute_portal_rejects_copy_response() {
        let mut buffer_set = BufferSet::new();
        let mut copy_in_handler = DropHandler::new();
        let mut copy_out_handler = DropHandler::new();
        assert_copy_responses_rejected(
            ExecutePortalStateMachine::new(&mut copy_in_handler, &mut buffer_set, "", 0, false)
                .unwrap(),
            ExecutePortalStateMachine::new(&mut copy_out_handler, &mut buffer_set, "p", 1, true)
                .unwrap(),
        );
    }

    #[test]
    fn pipeline_read_rejects_copy_response() {
        let mut copy_in_handler = DropHandler::new();
        let mut copy_out_handler = DropHandler::new();
        assert_copy_responses_rejected(
            PipelineReadStateMachine::parse_bind_execute(&mut copy_in_handler, true),
            PipelineReadStateMachine::parse_bind_execute(&mut copy_out_handler, false),
        );
    }

    #[test]
    fn pipeline_drain_rejects_only_copy_in_response() {
        let copy_in = step_message(
            &mut PipelineDrainStateMachine::new(1),
            msg_type::COPY_IN_RESPONSE,
        );
        assert!(
            matches!(&copy_in, Err(Error::Unsupported(message)) if message == COPY_IN_RESPONSE_TO_QUERY),
            "{copy_in:?}"
        );
        let copy_out = step_message(
            &mut PipelineDrainStateMachine::new(1),
            msg_type::COPY_OUT_RESPONSE,
        );
        assert!(matches!(copy_out, Ok(Action::ReadMessage)), "{copy_out:?}");
    }

    #[test]
    fn merge_handler_result_prefers_broken_connection_then_handler_error() {
        let broken = merge_handler_result::<(), Error>(
            Err(Error::ConnectionBroken),
            Some(Error::InvalidUsage("handler".into())),
        );
        assert!(matches!(broken, Err(Error::ConnectionBroken)), "{broken:?}");

        let handler = merge_handler_result::<(), Error>(
            Err(Error::PipelineAborted),
            Some(Error::InvalidUsage("handler".into())),
        );
        assert!(
            matches!(&handler, Err(Error::InvalidUsage(message)) if message == "handler"),
            "{handler:?}"
        );

        let handler_after_ok =
            merge_handler_result::<(), Error>(Ok(()), Some(Error::ProtocolBug("handler".into())));
        assert!(
            matches!(&handler_after_ok, Err(Error::ProtocolBug(message)) if message == "handler"),
            "{handler_after_ok:?}"
        );

        let library = merge_handler_result::<(), Error>(Err(Error::PipelineAborted), None);
        assert!(
            matches!(library, Err(Error::PipelineAborted)),
            "{library:?}"
        );

        let ok = merge_handler_result::<u8, Error>(Ok(3), None);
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
