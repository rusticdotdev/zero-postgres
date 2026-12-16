//! UUID type implementation (uuid crate).

use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::{ConnContext, FromWireValue, ToWireValue};

impl FromWireValue<'_> for uuid::Uuid {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::UUID {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let s = simdutf8::compat::from_utf8(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UTF-8"))?;
        uuid::Uuid::parse_str(s)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UUID"))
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
        if oid != oid::UUID {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        uuid::Uuid::from_slice(bytes)
            .map_err(|_error| ValueDecodeError::malformed::<Self>(oid, "invalid UUID"))
    }
}

impl ToWireValue for uuid::Uuid {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::UUID)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::UUID => {
                buf.extend_from_slice(&16_i32.to_be_bytes());
                buf.extend_from_slice(self.as_bytes());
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
    fn uuid_text() {
        let uuid_str = b"a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";
        let uuid = uuid::Uuid::from_text(oid::UUID, uuid_str, &ConnContext::default()).unwrap();
        assert_eq!(uuid.to_string(), "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11");
    }

    #[test]
    fn uuid_binary() {
        let bytes: [u8; 16] = [
            0xa0, 0xee, 0xbc, 0x99, 0x9c, 0x0b, 0x4e, 0xf8, 0xbb, 0x6d, 0x6b, 0xb9, 0xbd, 0x38,
            0x0a, 0x11,
        ];
        let uuid = uuid::Uuid::from_binary(oid::UUID, &bytes, &ConnContext::default()).unwrap();
        assert_eq!(uuid.to_string(), "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11");
    }

    #[test]
    fn uuid_roundtrip() {
        let original = uuid::Uuid::parse_str("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11").unwrap();
        let mut buf = Vec::new();
        original
            .encode(
                uuid::Uuid::natural_oid(&ConnContext::default()).unwrap(),
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        // Skip the 4-byte length prefix
        let decoded =
            uuid::Uuid::from_binary(oid::UUID, &buf[4..], &ConnContext::default()).unwrap();
        assert_eq!(original, decoded);
    }
}
