//! Error types for zero-postgres.

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;

use core::ops::Range;
use std::borrow::Cow;

use thiserror::Error;

use crate::protocol::types::Oid;

/// Result type for zero-postgres operations.
pub type Result<T> = core::result::Result<T, Error>;

/// PostgreSQL error field type codes.
pub mod field_code {
    pub const SEVERITY: u8 = b'S';
    pub const SEVERITY_V: u8 = b'V';
    pub const SQLSTATE_CODE: u8 = b'C';
    pub const MESSAGE: u8 = b'M';
    pub const DETAIL: u8 = b'D';
    pub const HINT: u8 = b'H';
    pub const POSITION: u8 = b'P';
    pub const INTERNAL_POSITION: u8 = b'p';
    pub const INTERNAL_QUERY: u8 = b'q';
    pub const WHERE: u8 = b'W';
    pub const SCHEMA: u8 = b's';
    pub const TABLE: u8 = b't';
    pub const COLUMN: u8 = b'c';
    pub const DATA_TYPE: u8 = b'd';
    pub const CONSTRAINT: u8 = b'n';
    pub const FILE: u8 = b'F';
    pub const LINE: u8 = b'L';
    pub const ROUTINE: u8 = b'R';
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Fatal,
    Panic,
    Warning,
    Notice,
    Debug,
    Info,
    Log,
}

impl Severity {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "ERROR" => Some(Self::Error),
            "FATAL" => Some(Self::Fatal),
            "PANIC" => Some(Self::Panic),
            "WARNING" => Some(Self::Warning),
            "NOTICE" => Some(Self::Notice),
            "DEBUG" => Some(Self::Debug),
            "INFO" => Some(Self::Info),
            "LOG" => Some(Self::Log),
            _ => None,
        }
    }
}

/// PostgreSQL server error/notice message.
#[derive(derive_more::Debug, Clone)]
pub struct ServerError {
    severity: Severity,
    #[debug("{:?}", self.sqlstate_code())]
    sqlstate_code: [u8; 5],
    #[debug("{:?}", self.severity_localized())]
    severity_localized: Range<u32>,
    #[debug("{:?}", self.message())]
    message: Range<u32>,
    payload: Box<str>,
}

fn range_in_payload(start: usize, value: &str) -> Result<Range<u32>> {
    let too_large =
        |_error| Error::ProtocolBug("error or notice response is too large".to_string());
    let end = u32::try_from(start + value.len()).map_err(too_large)?;
    let start = u32::try_from(start).map_err(too_large)?;
    Ok(start..end)
}

impl ServerError {
    pub(crate) fn parse(payload: &[u8]) -> Result<Self> {
        let payload = match simdutf8::basic::from_utf8(payload) {
            Ok(text) => Cow::Borrowed(text),
            Err(_error) => String::from_utf8_lossy(payload),
        };
        let missing = |field: &str| {
            Error::ProtocolBug(format!("error or notice response has no {field} field"))
        };

        let mut severity = None;
        let mut sqlstate_code = None;
        let mut severity_localized = None;
        let mut message = None;
        let mut offset = 0;
        for field in payload.split('\0') {
            let mut chars = field.chars();
            let Some(code) = chars.next() else {
                break;
            };
            let value = chars.as_str();
            let value_start = offset + code.len_utf8();
            match u8::try_from(code) {
                Ok(field_code::SEVERITY) if severity_localized.is_none() => {
                    severity_localized = Some(range_in_payload(value_start, value)?);
                }
                Ok(field_code::SEVERITY_V) if severity.is_none() => {
                    severity = Some(Severity::parse(value).ok_or_else(|| {
                        Error::ProtocolBug(format!("unknown severity: {value:?}"))
                    })?);
                }
                Ok(field_code::SQLSTATE_CODE) if sqlstate_code.is_none() => {
                    sqlstate_code =
                        Some(<[u8; 5]>::try_from(value.as_bytes()).map_err(|_error| {
                            Error::ProtocolBug(format!("invalid SQLSTATE code: {value:?}"))
                        })?);
                }
                Ok(field_code::MESSAGE) if message.is_none() => {
                    message = Some(range_in_payload(value_start, value)?);
                }
                _ => {}
            }
            offset += field.len() + 1;
        }

        Ok(Self {
            severity: severity.ok_or_else(|| missing("non-localized severity"))?,
            sqlstate_code: sqlstate_code.ok_or_else(|| missing("SQLSTATE code"))?,
            severity_localized: severity_localized.ok_or_else(|| missing("severity"))?,
            message: message.ok_or_else(|| missing("message"))?,
            payload: Box::from(payload),
        })
    }

    fn payload_slice(&self, range: &Range<u32>) -> &str {
        self.payload
            .get(range.start as usize..range.end as usize)
            .unwrap_or_default()
    }

    // Always present (PostgreSQL 9.6+)

    /// Severity (localized): ERROR, FATAL, PANIC, WARNING, NOTICE, DEBUG, INFO, LOG
    pub fn severity_localized(&self) -> &str {
        self.payload_slice(&self.severity_localized)
    }

    /// Severity (non-localized, never translated)
    pub fn severity(&self) -> Severity {
        self.severity
    }

    /// SQLSTATE error code (5 characters)
    pub fn sqlstate_code(&self) -> &str {
        core::str::from_utf8(&self.sqlstate_code).unwrap_or_default()
    }

    /// Primary error message
    pub fn message(&self) -> &str {
        self.payload_slice(&self.message)
    }

    // Optional fields

    /// Detailed error explanation
    pub fn detail(&self) -> Option<&str> {
        self.get(field_code::DETAIL)
    }

    /// Suggestion for fixing the error
    pub fn hint(&self) -> Option<&str> {
        self.get(field_code::HINT)
    }

    /// Cursor position in query string (1-based)
    pub fn position(&self) -> Option<u32> {
        self.get(field_code::POSITION)?.parse().ok()
    }

    /// Position in internal query
    pub fn internal_position(&self) -> Option<u32> {
        self.get(field_code::INTERNAL_POSITION)?.parse().ok()
    }

    /// Failed internal command text
    pub fn internal_query(&self) -> Option<&str> {
        self.get(field_code::INTERNAL_QUERY)
    }

    /// Context/stack trace
    pub fn where_(&self) -> Option<&str> {
        self.get(field_code::WHERE)
    }

    /// Schema name
    pub fn schema(&self) -> Option<&str> {
        self.get(field_code::SCHEMA)
    }

    /// Table name
    pub fn table(&self) -> Option<&str> {
        self.get(field_code::TABLE)
    }

    /// Column name
    pub fn column(&self) -> Option<&str> {
        self.get(field_code::COLUMN)
    }

    /// Data type name
    pub fn data_type(&self) -> Option<&str> {
        self.get(field_code::DATA_TYPE)
    }

    /// Constraint name
    pub fn constraint(&self) -> Option<&str> {
        self.get(field_code::CONSTRAINT)
    }

    /// Source file name
    pub fn file(&self) -> Option<&str> {
        self.get(field_code::FILE)
    }

    /// Source line number
    pub fn line(&self) -> Option<u32> {
        self.get(field_code::LINE)?.parse().ok()
    }

    /// Source routine name
    pub fn routine(&self) -> Option<&str> {
        self.get(field_code::ROUTINE)
    }

    /// Get a field by its type code.
    pub fn get(&self, field_code: u8) -> Option<&str> {
        self.payload
            .split('\0')
            .take_while(|field| !field.is_empty())
            .find_map(|field| field.strip_prefix(char::from(field_code)))
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {} (SQLSTATE {})",
            self.severity_localized(),
            self.message(),
            self.sqlstate_code()
        )?;
        if let Some(detail) = self.detail() {
            write!(f, "\nDETAIL: {}", detail)?;
        }
        if let Some(hint) = self.hint() {
            write!(f, "\nHINT: {}", hint)?;
        }
        Ok(())
    }
}

/// Error type for zero-postgres.
#[derive(Debug, Error)]
pub enum Error {
    /// Invalid usage (e.g., nested transactions)
    #[error("Invalid usage: {0}")]
    InvalidUsage(String),

    #[error("Invalid options: {0}")]
    InvalidOpts(String),

    #[error("Encode error: {0}")]
    Encode(#[from] ParamsEncodeError),

    #[error("Decode error: {0}")]
    Decode(#[from] RowDecodeError),

    #[error("Pipeline aborted due to an earlier error")]
    PipelineAborted,

    #[error("PostgreSQL error: {0}")]
    Server(ServerError),

    #[error("Server inconsistent: {0}")]
    ServerInconsistent(String),

    #[error("Network error: {0}")]
    Network(#[from] std::io::Error),

    #[error("Timed out")]
    Timeout,

    #[error("TLS error: {0}")]
    Tls(TlsError),

    #[error("Authentication failed on the client side: {0}")]
    ClientSideAuth(ClientSideAuthError),

    #[error("Incompatible server: {0}")]
    IncompatibleServer(String),

    #[error("Unsupported: {0}")]
    Unsupported(String),

    /// Protocol error (malformed message, unexpected response, etc.)
    #[error("Protocol bug: {0}")]
    ProtocolBug(String),

    /// Connection is broken and cannot be reused
    #[error("Connection is broken")]
    ConnectionBroken,
}

#[derive(Debug, Error)]
pub enum TlsError {
    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    #[error("handshake failed: {0}")]
    HandshakeFailed(rustls::Error),
    #[error("requested but not supported by server")]
    NotOffered,
    #[error("{0}")]
    ChannelBindingUnavailable(String),
}

#[derive(Debug, Error)]
pub enum ClientSideAuthError {
    #[error("{0} required but not provided")]
    CredentialNotProvided(&'static str),
    #[error("credential callback failed: {0}")]
    CredentialCallback(Box<dyn std::error::Error + Send + Sync>),
    #[error("{0}")]
    Gss(String),
    #[error("Server signature verification failed")]
    ServerSignature,
    #[error("SCRAM iteration count {0} is outside the allowed range")]
    ScramIterationCount(u32),
}

#[derive(Debug, Error)]
pub enum RowDecodeError {
    #[error("column {index}: {source}")]
    Column {
        index: usize,
        source: ValueDecodeError,
    },
    #[error("{rust_type}: {reason}")]
    Shape {
        rust_type: &'static str,
        reason: String,
    },
}

impl RowDecodeError {
    pub fn shape<T: ?Sized>(reason: impl Into<String>) -> Self {
        RowDecodeError::Shape {
            rust_type: core::any::type_name::<T>(),
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Error)]
#[error("cannot decode oid {oid} as {rust_type}: {reason}")]
pub struct ValueDecodeError {
    pub oid: Oid,
    pub rust_type: &'static str,
    pub reason: ConversionReason,
}

impl ValueDecodeError {
    pub fn new<T: ?Sized>(oid: Oid, reason: ConversionReason) -> Self {
        ValueDecodeError {
            oid,
            rust_type: core::any::type_name::<T>(),
            reason,
        }
    }

    pub fn type_mismatch<T: ?Sized>(oid: Oid) -> Self {
        Self::new::<T>(oid, ConversionReason::TypeMismatch("type mismatch"))
    }

    pub fn out_of_range<T: ?Sized>(oid: Oid, description: &'static str) -> Self {
        Self::new::<T>(oid, ConversionReason::OutOfRange(description))
    }

    pub fn precision_loss<T: ?Sized>(oid: Oid, description: &'static str) -> Self {
        Self::new::<T>(oid, ConversionReason::PrecisionLoss(description))
    }

    pub fn malformed<T: ?Sized>(oid: Oid, description: &'static str) -> Self {
        Self::new::<T>(oid, ConversionReason::Malformed(description))
    }
}

#[derive(Debug, Error)]
pub enum ParamsEncodeError {
    #[error("parameter ${}: {source}", .index + 1)]
    Parameter {
        index: usize,
        source: ValueEncodeError,
    },
    #[error("parameter ${} of type {rust_type} has no natural OID; prepare the statement", .index + 1)]
    NoNaturalOid {
        index: usize,
        rust_type: &'static str,
    },
}

impl ParamsEncodeError {
    pub fn no_natural_oid<T: ?Sized>(index: usize) -> Self {
        ParamsEncodeError::NoNaturalOid {
            index,
            rust_type: core::any::type_name::<T>(),
        }
    }
}

#[derive(Debug, Error)]
#[error("cannot encode {rust_type} as oid {target_oid}: {reason}")]
pub struct ValueEncodeError {
    pub rust_type: &'static str,
    pub target_oid: Oid,
    pub reason: ConversionReason,
}

impl ValueEncodeError {
    pub fn new<T: ?Sized>(target_oid: Oid, reason: ConversionReason) -> Self {
        ValueEncodeError {
            rust_type: core::any::type_name::<T>(),
            target_oid,
            reason,
        }
    }

    pub fn type_mismatch<T: ?Sized>(target_oid: Oid) -> Self {
        Self::new::<T>(target_oid, ConversionReason::TypeMismatch("type mismatch"))
    }

    pub fn out_of_range<T: ?Sized>(target_oid: Oid, description: &'static str) -> Self {
        Self::new::<T>(target_oid, ConversionReason::OutOfRange(description))
    }

    pub fn precision_loss<T: ?Sized>(target_oid: Oid, description: &'static str) -> Self {
        Self::new::<T>(target_oid, ConversionReason::PrecisionLoss(description))
    }

    pub fn malformed<T: ?Sized>(target_oid: Oid, description: &'static str) -> Self {
        Self::new::<T>(target_oid, ConversionReason::Malformed(description))
    }
}

#[derive(Debug, Error)]
pub enum ConversionReason {
    #[error("{0}")]
    TypeMismatch(&'static str),
    #[error("unexpected NULL value")]
    UnexpectedNull,
    #[error("{0}")]
    OutOfRange(&'static str),
    #[error("{0}")]
    PrecisionLoss(&'static str),
    #[error("{0}")]
    Malformed(&'static str),
    #[error("{0}")]
    Other(Box<dyn std::error::Error + Send + Sync>),
}

impl Error {
    /// Returns true if the error indicates the connection is broken and cannot be reused.
    pub fn is_connection_broken(&self) -> bool {
        match self {
            Error::Server(err) => matches!(err.severity(), Severity::Fatal | Severity::Panic),
            Error::InvalidUsage(_)
            | Error::Encode(_)
            | Error::Decode(_)
            | Error::PipelineAborted
            | Error::ServerInconsistent(_) => false,
            Error::InvalidOpts(_)
            | Error::Network(_)
            | Error::Timeout
            | Error::Tls(_)
            | Error::ClientSideAuth(_)
            | Error::IncompatibleServer(_)
            | Error::Unsupported(_)
            | Error::ProtocolBug(_)
            | Error::ConnectionBroken => true,
        }
    }

    /// Get the SQLSTATE code if this is a server error.
    pub fn sqlstate_code(&self) -> Option<&str> {
        match self {
            Error::Server(err) => Some(err.sqlstate_code()),
            _ => None,
        }
    }
}

impl<Src: std::fmt::Debug, Dst: std::fmt::Debug + ?Sized> From<zerocopy::error::CastError<Src, Dst>>
    for Error
{
    fn from(err: zerocopy::error::CastError<Src, Dst>) -> Self {
        Error::ProtocolBug(format!("zerocopy cast error: {err:?}"))
    }
}

#[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
impl From<rustls::Error> for Error {
    fn from(err: rustls::Error) -> Self {
        Error::Tls(TlsError::HandshakeFailed(err))
    }
}

impl From<std::convert::Infallible> for Error {
    fn from(err: std::convert::Infallible) -> Self {
        match err {}
    }
}
