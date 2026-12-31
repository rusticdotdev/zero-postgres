//! Transaction support for asynchronous PostgreSQL connections.

use std::marker::PhantomData;

use super::Conn;
use super::conn::timeout;
use super::named_portal::NamedPortal;
use crate::conversion::ToParams;
use crate::error::{Error, Result};
use crate::statement::IntoStatement;

/// A PostgreSQL transaction for the asynchronous connection.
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
    pub async fn exec_portal_named<S: IntoStatement, P: ToParams>(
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
        timeout(
            conn.query_timeout,
            conn.create_named_portal(&portal_name, statement, &params),
        )
        .await?;

        Ok(NamedPortal::new(portal_name, conn.client_connection_id))
    }
}
