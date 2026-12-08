//! Unnamed portal for async iterative row fetching.

use crate::conversion::FromRow;
use crate::error::Error;
use crate::handler::{ExtendedHandler, ForEachHandler};
use crate::state::extended::ExecutePortalStateMachine;
use crate::state::merge_handler_error;

use super::Conn;
use super::conn::timeout;

/// Handle to an unnamed portal for async iterative row fetching.
///
/// Created by [`Conn::exec_portal()`]. Use [`exec()`](Self::exec) to retrieve rows in batches.
pub struct UnnamedPortal<'a> {
    pub(crate) conn: &'a mut Conn,
}

impl<'a> UnnamedPortal<'a> {
    /// Execute the portal to fetch up to `max_rows` rows using the provided handler.
    ///
    /// Returns `Ok(true)` if more rows available (PortalSuspended received).
    /// Returns `Ok(false)` if all rows fetched (CommandComplete received).
    pub async fn exec<H: ExtendedHandler>(
        &mut self,
        max_rows: u32,
        handler: &mut H,
    ) -> Result<bool, H::Error> {
        let mut state_machine =
            ExecutePortalStateMachine::new(handler, &mut self.conn.buffer_set, "", max_rows)?;
        let result = timeout(self.conn.query_timeout, self.conn.drive(&mut state_machine)).await;
        let handler_error = state_machine.take_handler_error();
        merge_handler_error(
            result.and_then(|()| state_machine.into_result()),
            handler_error,
        )
    }

    /// Execute the portal and call a closure for each row.
    ///
    /// Returns `Ok(true)` if more rows available (PortalSuspended received).
    /// Returns `Ok(false)` if all rows fetched (CommandComplete received).
    pub async fn exec_foreach<T, F, E>(&mut self, max_rows: u32, f: F) -> Result<bool, Error>
    where
        T: for<'b> FromRow<'b>,
        F: FnMut(T) -> Result<(), E>,
        E: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let mut handler = ForEachHandler::<T, F>::new(f);
        self.exec(max_rows, &mut handler).await
    }
}
