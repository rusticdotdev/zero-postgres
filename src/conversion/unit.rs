#[cfg(test)]
#[path = "unit_tests.rs"]
mod tests;

use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::{ConnContext, FromWireValue, ToWireValue};

fn decode_void(oid: Oid, bytes: &[u8]) -> Result<(), ValueDecodeError> {
    if oid != oid::VOID {
        return Err(ValueDecodeError::type_mismatch::<()>(oid));
    }
    if !bytes.is_empty() {
        return Err(ValueDecodeError::malformed::<()>(
            oid,
            "invalid void length",
        ));
    }
    Ok(())
}

impl FromWireValue<'_> for () {
    fn from_null(_oid: Oid) -> Result<Self, ValueDecodeError> {
        Ok(())
    }

    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        decode_void(oid, bytes)
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Self::from_text(oid, bytes, context)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        decode_void(oid, bytes)
    }
}

impl ToWireValue for () {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::VOID)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::VOID => {
                buf.extend_from_slice(&0_i32.to_be_bytes());
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}
