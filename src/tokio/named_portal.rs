//! Named portal for async iterative row fetching.

use std::marker::PhantomData;

use crate::conversion::FromRow;
use crate::error::{Error, Result};
use crate::handler::{CollectHandler, ExtendedHandler, ForEachHandler};
use crate::state::extended::{ExecutePortalStateMachine, SyncStateMachine};
use crate::state::merge_handler_error;

use super::Conn;
use super::conn::timeout;

/// Handle to a named portal for async iterative row fetching.
///
/// Created by [`Transaction::exec_portal_named()`](super::Transaction::exec_portal_named). Use [`exec()`](Self::exec) to retrieve rows
/// in batches. The lifetime parameter ties the portal to the transaction that created it,
/// preventing the transaction from being committed/rolled back while the portal is alive.
///
/// # Example
///
/// ```ignore
/// conn.transaction(async |conn, tx| {
///     let mut portal = tx.exec_portal_named(conn, &stmt, ()).await?;
///
///     while !portal.is_complete() {
///         let rows: Vec<(i32,)> = portal.exec_collect(conn, 100).await?;
///         process(rows);
///     }
///
///     portal.close(conn).await?;
///     tx.commit(conn).await
/// }).await?;
/// ```
pub struct NamedPortal<'tx> {
    pub(crate) name: String,
    complete: bool,
    client_connection_id: u64,
    _marker: PhantomData<&'tx ()>,
}

impl<'tx> NamedPortal<'tx> {
    /// Create a new named portal.
    pub(crate) fn new(name: String, client_connection_id: u64) -> Self {
        Self {
            name,
            complete: false,
            client_connection_id,
            _marker: PhantomData,
        }
    }

    fn check_client_connection_id(&self, conn: &Conn) -> Result<()> {
        match self.client_connection_id == conn.client_connection_id {
            true => Ok(()),
            false => Err(Error::InvalidUsage(
                "portal was created by another connection or before the connection was reset"
                    .into(),
            )),
        }
    }

    /// Get the portal name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Check if portal execution is complete (no more rows available).
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Execute the portal with a handler.
    ///
    /// Fetches up to `max_rows` rows. Pass 0 to fetch all remaining rows.
    /// Updates internal completion status.
    pub async fn exec<H: ExtendedHandler>(
        &mut self,
        conn: &mut Conn,
        max_rows: u32,
        handler: &mut H,
    ) -> std::result::Result<(), H::Error> {
        self.check_client_connection_id(conn)?;
        let mut state_machine =
            ExecutePortalStateMachine::new(handler, &mut conn.buffer_set, &self.name, max_rows)?;
        let result = timeout(conn.query_timeout, conn.drive(&mut state_machine)).await;
        let handler_error = state_machine.take_handler_error();
        let library_result = result.map(|()| state_machine.has_more());
        if let Ok(has_more) = library_result {
            self.complete = !has_more;
        }
        merge_handler_error(library_result.map(|_| ()), handler_error)
    }

    /// Execute the portal and collect typed rows.
    ///
    /// Fetches up to `max_rows` rows. Pass 0 to fetch all remaining rows.
    pub async fn exec_collect<T: for<'a> FromRow<'a>>(
        &mut self,
        conn: &mut Conn,
        max_rows: u32,
    ) -> Result<Vec<T>> {
        let mut handler = CollectHandler::<T>::new();
        self.exec(conn, max_rows, &mut handler).await?;
        Ok(handler.into_rows())
    }

    /// Execute the portal and call a closure for each row.
    ///
    /// Fetches up to `max_rows` rows. Pass 0 to fetch all remaining rows.
    pub async fn exec_foreach<T, F, E>(
        &mut self,
        conn: &mut Conn,
        max_rows: u32,
        f: F,
    ) -> std::result::Result<(), E>
    where
        T: for<'a> FromRow<'a>,
        F: FnMut(T) -> std::result::Result<(), E>,
        E: From<Error>,
    {
        let mut handler = ForEachHandler::<T, F>::new(f);
        self.exec(conn, max_rows, &mut handler).await
    }

    /// Close the portal and sync.
    ///
    /// This sends Close(Portal) followed by Sync to end the transaction.
    pub async fn close(self, conn: &mut Conn) -> Result<()> {
        self.check_client_connection_id(conn)?;
        conn.lowlevel_close_portal(&self.name).await?;
        let mut sync = SyncStateMachine::new(&mut conn.buffer_set);
        timeout(conn.query_timeout, conn.drive(&mut sync)).await
    }
}
