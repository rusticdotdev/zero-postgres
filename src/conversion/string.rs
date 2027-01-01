//! String type implementations (&str, String).

#[cfg(test)]
#[path = "string_tests.rs"]
mod tests;

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};
use crate::type_registry::{PgTypeKind, TypeRegistry};

use super::numeric_util::{encode_numeric_text, numeric_to_string};
use super::{ConnContext, FromWireValue, ToWireValue};

const JSONB_VERSION: u8 = 1;
const JSONPATH_VERSION: u8 = 1;

fn same_wire_format_oid(oid: Oid, registry: &TypeRegistry) -> Option<Oid> {
    let pg_type = registry.get(oid)?;
    match (&pg_type.kind, pg_type.same_wire_format_as) {
        (_, Some(same_oid)) => registry.get(same_oid).is_none().then_some(same_oid),
        (PgTypeKind::Enum, None) => Some(oid::TEXT),
        (_, None) => None,
    }
}

#[cold]
#[inline(never)]
fn from_binary_for_non_builtin_oid<'a, T: FromWireValue<'a>>(
    oid: Oid,
    bytes: &'a [u8],
    context: &ConnContext,
) -> Result<T, ValueDecodeError> {
    match same_wire_format_oid(oid, context.registry()) {
        Some(same_oid) => T::from_binary(same_oid, bytes, context),
        None => Err(ValueDecodeError::type_mismatch::<T>(oid)),
    }
}

#[cold]
#[inline(never)]
fn encode_for_non_builtin_oid(
    text: &str,
    target_oid: Oid,
    buf: &mut Vec<u8>,
    context: &ConnContext,
) -> Result<(), ValueEncodeError> {
    match same_wire_format_oid(target_oid, context.registry()) {
        Some(same_oid) => text.encode(same_oid, buf, context),
        None => Err(ValueEncodeError::type_mismatch::<str>(target_oid)),
    }
}

impl<'a> FromWireValue<'a> for &'a str {
    fn from_text(
        oid: Oid,
        _bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Err(ValueDecodeError::new::<Self>(
            oid,
            ConversionReason::TypeMismatch(
                "cannot borrow text with escaped characters as &str; decode as String",
            ),
        ))
    }

    fn from_borrowed_text(
        oid: Oid,
        bytes: &'a [u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        match (oid, bytes.split_first()) {
            (oid::JSONB, Some((&JSONB_VERSION, text)))
            | (oid::JSONPATH, Some((&JSONPATH_VERSION, text))) => {
                return Self::from_binary(oid::TEXT, text, context);
            }
            (oid::JSONB | oid::JSONPATH, _) => {
                return Err(ValueDecodeError::malformed::<Self>(
                    oid,
                    "unsupported binary version",
                ));
            }
            _ => {}
        }
        // Note: NUMERIC binary format is NOT UTF-8, so we don't accept it here
        if !matches!(
            oid,
            oid::TEXT | oid::VARCHAR | oid::BPCHAR | oid::NAME | oid::JSON | oid::XML
        ) {
            return from_binary_for_non_builtin_oid(oid, bytes, context);
        }
        simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))
    }
}

impl FromWireValue<'_> for String {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        simdutf8::compat::from_utf8(bytes)
            .map(|s| s.to_owned())
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        match (oid, bytes.split_first()) {
            (oid::JSONB, Some((&JSONB_VERSION, text)))
            | (oid::JSONPATH, Some((&JSONPATH_VERSION, text))) => {
                return Self::from_binary(oid::TEXT, text, context);
            }
            (oid::JSONB | oid::JSONPATH, _) => {
                return Err(ValueDecodeError::malformed::<Self>(
                    oid,
                    "unsupported binary version",
                ));
            }
            (oid::NUMERIC, _) => {
                return numeric_to_string(bytes)
                    .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason));
            }
            _ => {}
        }
        if !matches!(
            oid,
            oid::TEXT | oid::VARCHAR | oid::BPCHAR | oid::NAME | oid::JSON | oid::XML
        ) {
            return from_binary_for_non_builtin_oid(oid, bytes, context);
        }
        simdutf8::compat::from_utf8(bytes)
            .map(|s| s.to_owned())
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))
    }
}

impl ToWireValue for str {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::TEXT)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::TEXT | oid::VARCHAR | oid::BPCHAR | oid::NAME | oid::JSON | oid::XML => {
                let bytes = self.as_bytes();
                buf.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
                buf.extend_from_slice(bytes);
                Ok(())
            }
            oid::NUMERIC => {
                encode_numeric_text(self.as_bytes(), buf, context.server_major_version())
                    .map_err(|reason| ValueEncodeError::new::<str>(target_oid, reason))
            }
            oid::JSONB => encode_with_version(JSONB_VERSION, self, buf),
            oid::JSONPATH => encode_with_version(JSONPATH_VERSION, self, buf),
            _ => encode_for_non_builtin_oid(self, target_oid, buf, context),
        }
    }
}

impl ToWireValue for String {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::TEXT)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        self.as_str().encode(target_oid, buf, context)
    }
}

fn encode_with_version(version: u8, text: &str, buf: &mut Vec<u8>) -> Result<(), ValueEncodeError> {
    let bytes = text.as_bytes();
    buf.extend_from_slice(&((bytes.len() + 1) as i32).to_be_bytes());
    buf.push(version);
    buf.extend_from_slice(bytes);
    Ok(())
}
