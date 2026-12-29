#![warn(
    clippy::expect_used,
    clippy::get_unwrap,
    clippy::unwrap_in_result,
    clippy::unwrap_used
)]

//! A high-performance PostgreSQL client library.
//!
//! [User Guide](https://rusticdotdev.github.io/zero-postgres/)

// private
#[cfg(any(feature = "sync", feature = "tokio", feature = "compio"))]
mod backoff;
mod buffer_pool;
mod buffer_set;
mod conn_context;
mod error;
#[cfg(feature = "auth-gss")]
mod gss;
mod object_id;
mod opts;
mod pipeline;
mod reported_parameters;
mod row_description_buffer;
mod statement;
#[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
mod tls;
mod type_registry;
mod util;

// pub
pub mod consts;
pub mod conversion;
pub mod handler;
pub mod protocol;
pub mod state;

#[cfg(feature = "sync")]
pub mod sync;

#[cfg(feature = "tokio")]
pub mod tokio;

#[cfg(feature = "compio")]
pub mod compio;

#[cfg(feature = "diesel")]
pub mod diesel;

#[cfg(feature = "derive")]
pub use zero_postgres_derive as r#macro;

pub use buffer_pool::BufferPool;
pub use buffer_set::BufferSet;
pub use conn_context::ConnContext;
pub use conversion::PG_EPOCH_JULIAN_DAY;
pub use error::{
    ClientSideAuthError, ConversionReason, Error, ParamsEncodeError, Result, RowDecodeError,
    ServerError, Severity, TlsError, ValueDecodeError, ValueEncodeError,
};
pub use handler::AsyncMessageHandler;
pub use opts::{ClientTimeout, Opts, TlsMode};
pub use reported_parameters::ReportedParameters;
pub use state::action::AsyncMessage;
pub use state::extended::PreparedStatement;
pub use statement::{IntoStatement, Statement};
pub use type_registry::{PgType, PgTypeKind, TypeRegistry};

/// The rustls version used for TLS, for building [`Opts::tls_config`].
#[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
pub use rustls;
