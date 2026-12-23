use crate::error::{ValueDecodeError, ValueEncodeError};
use crate::protocol::types::Oid;

use super::{ConnContext, FromWireValue, ToWireValue};

impl FromWireValue<'_> for Oid {
    fn from_text(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        u32::from_text(oid, bytes, context).map(Self::new)
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        u32::from_unescaped_text(oid, bytes, context).map(Self::new)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        u32::from_binary(oid, bytes, context).map(Self::new)
    }
}

impl ToWireValue for Oid {
    fn natural_oid(context: &ConnContext) -> Option<Oid> {
        u32::natural_oid(context)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        self.get().encode(target_oid, buf, context)
    }
}
