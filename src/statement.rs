//! Statement reference types for polymorphic exec_* methods.

use std::borrow::Cow;

use crate::error::Result;
use crate::state::extended::PreparedStatement;

/// A resolved reference to either raw SQL or a prepared statement.
///
/// Returned by [`IntoStatement::into_statement`] to allow exhaustive
/// matching at call sites, replacing the old `Option`-returning methods
/// that required `unwrap`.
pub enum Statement<'a> {
    Sql(Cow<'a, str>),
    Prepared(&'a PreparedStatement),
}

impl Statement<'_> {
    pub(crate) fn check_client_connection_id(self, client_connection_id: u64) -> Result<Self> {
        match &self {
            Statement::Sql(_) => {}
            Statement::Prepared(stmt) => stmt.check_client_connection_id(client_connection_id)?,
        }
        Ok(self)
    }
}

/// Sealed trait for types that can be used as statement references in exec_* methods.
///
/// This trait is sealed and cannot be implemented outside this crate.
pub trait IntoStatement: private::Sealed {
    /// Return a [`Statement`] discriminating raw SQL from a prepared statement.
    fn into_statement<'a>(self) -> Statement<'a>
    where
        Self: 'a;
}

mod private {
    use crate::state::extended::PreparedStatement;

    pub trait Sealed {}

    impl Sealed for &PreparedStatement {}
    impl Sealed for &str {}
    impl Sealed for &&str {}
    impl Sealed for String {}
    impl Sealed for &String {}
}

impl IntoStatement for &PreparedStatement {
    fn into_statement<'a>(self) -> Statement<'a>
    where
        Self: 'a,
    {
        Statement::Prepared(self)
    }
}

impl IntoStatement for &str {
    fn into_statement<'a>(self) -> Statement<'a>
    where
        Self: 'a,
    {
        Statement::Sql(Cow::Borrowed(self))
    }
}

impl IntoStatement for &&str {
    fn into_statement<'a>(self) -> Statement<'a>
    where
        Self: 'a,
    {
        Statement::Sql(Cow::Borrowed(*self))
    }
}

impl IntoStatement for String {
    fn into_statement<'a>(self) -> Statement<'a>
    where
        Self: 'a,
    {
        Statement::Sql(Cow::Owned(self))
    }
}

impl IntoStatement for &String {
    fn into_statement<'a>(self) -> Statement<'a>
    where
        Self: 'a,
    {
        Statement::Sql(Cow::Borrowed(self))
    }
}
