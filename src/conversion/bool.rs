use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::{ConnContext, FromWireValue, ToWireValue};

impl FromWireValue<'_> for bool {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::BOOL {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        match bytes {
            b"t" | b"true" | b"TRUE" | b"T" | b"1" => Ok(true),
            b"f" | b"false" | b"FALSE" | b"F" | b"0" => Ok(false),
            _ => Err(ValueDecodeError::malformed::<Self>(oid, "invalid boolean")),
        }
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
        if oid != oid::BOOL {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        if bytes.len() != 1 {
            return Err(ValueDecodeError::malformed::<Self>(
                oid,
                "invalid boolean length",
            ));
        }
        Ok(bytes[0] != 0)
    }
}

impl ToWireValue for bool {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::BOOL)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::BOOL => {
                buf.extend_from_slice(&1_i32.to_be_bytes());
                buf.push(if *self { 1 } else { 0 });
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bool_text() {
        assert!(bool::from_text(oid::BOOL, b"t", &ConnContext::default()).unwrap());
        assert!(bool::from_text(oid::BOOL, b"true", &ConnContext::default()).unwrap());
        assert!(!bool::from_text(oid::BOOL, b"f", &ConnContext::default()).unwrap());
        assert!(!bool::from_text(oid::BOOL, b"false", &ConnContext::default()).unwrap());
    }

    #[test]
    fn bool_binary() {
        assert!(bool::from_binary(oid::BOOL, &[1], &ConnContext::default()).unwrap());
        assert!(!bool::from_binary(oid::BOOL, &[0], &ConnContext::default()).unwrap());
    }
}
