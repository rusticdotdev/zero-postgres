#[cfg(test)]
#[path = "unit_tests.rs"]
mod tests;

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue};

fn decode_void(oid: Oid, bytes: &[u8]) -> Result<()> {
    if oid != oid::VOID {
        return Err(Error::Decode(format!("cannot decode oid {} as ()", oid)));
    }
    if !bytes.is_empty() {
        return Err(Error::Decode(format!(
            "invalid void length: {}",
            bytes.len()
        )));
    }
    Ok(())
}

impl FromWireValue<'_> for () {
    fn from_null() -> Result<Self> {
        Ok(())
    }

    fn from_text(oid: Oid, bytes: &[u8]) -> Result<Self> {
        decode_void(oid, bytes)
    }

    fn from_binary(oid: Oid, bytes: &[u8]) -> Result<Self> {
        decode_void(oid, bytes)
    }
}

impl ToWireValue for () {
    const NATURAL_OID: Oid = oid::VOID;

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>) -> Result<()> {
        match target_oid {
            oid::VOID => {
                buf.extend_from_slice(&0_i32.to_be_bytes());
                Ok(())
            }
            _ => Err(Error::type_mismatch(Self::NATURAL_OID, target_oid)),
        }
    }
}
