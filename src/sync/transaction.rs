//! Transaction support for synchronous PostgreSQL connections.

use std::marker::PhantomData;

use super::Conn;
use super::named_portal::NamedPortal;
use crate::conversion::ToParams;
use crate::error::{Error, Result};
use crate::statement::IntoStatement;

/// A PostgreSQL transaction for the synchronous connection.
pub struct Transaction<'tx> {
    client_connection_id: u64,
    _marker: PhantomData<&'tx ()>,
}

impl Transaction<'_> {
    /// Create a new transaction (internal use only).
    pub(crate) fn new(client_connection_id: u64) -> Self {
        Self {
            client_connection_id,
            _marker: PhantomData,
        }
    }

    /// Create a named portal for iterative row fetching within this transaction.
    ///
    /// Named portals are safe to use within an explicit transaction because
    /// SYNC messages do not destroy them (only COMMIT/ROLLBACK does).
    ///
    /// The statement can be either:
    /// - A `&PreparedStatement` returned from `conn.prepare()`
    /// - A raw SQL `&str` for one-shot execution
    ///
    /// # Example
    ///
    /// ```ignore
    /// conn.transaction(|conn, tx| {
    ///     let mut portal = tx.exec_portal_named(conn, &stmt, ())?;
    ///
    ///     while !portal.is_complete() {
    ///         let rows: Vec<(i32,)> = portal.exec_collect(conn, 100)?;
    ///         process(rows);
    ///     }
    ///
    ///     portal.close(conn)
    /// })?;
    /// ```
    ///
    /// # Errors
    ///
    /// Returns `Error::InvalidUsage` if the connection is not the same
    /// as the one that started the transaction.
    pub fn exec_portal_named<S: IntoStatement, P: ToParams>(
        &self,
        conn: &mut Conn,
        statement: S,
        params: P,
    ) -> Result<NamedPortal<'_>> {
        let actual = conn.client_connection_id;
        if self.client_connection_id != actual {
            return Err(Error::InvalidUsage(format!(
                "connection mismatch: expected {}, got {}",
                self.client_connection_id, actual
            )));
        }

        let portal_name = conn.next_portal_name();
        conn.create_named_portal(&portal_name, statement, &params)?;

        Ok(NamedPortal::new(portal_name, conn.client_connection_id))
    }
}
