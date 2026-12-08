//! Shared pipeline types.

use crate::state::extended::PreparedStatement;

/// What response sequence to expect for a queued operation.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Expectation<'stmt> {
    /// Parse + Bind + Execute: ParseComplete + BindComplete + RowDescription/NoData + DataRow* + terminal
    ParseBindExecute,
    /// Bind + Execute with cached RowDescription: BindComplete + DataRow* + terminal
    BindExecute(&'stmt PreparedStatement),
    /// Sync: ReadyForQuery
    Sync,
}
