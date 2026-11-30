#[cfg(test)]
#[path = "unit_tests.rs"]
mod tests;

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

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

    fn from_text(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        decode_void(oid, bytes)
    }

    fn from_binary(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        decode_void(oid, bytes)
    }
}

impl ToWireValue for () {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::VOID)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, _types: &TypeRegistry) -> Result<()> {
        match target_oid {
            oid::VOID => {
                buf.extend_from_slice(&0_i32.to_be_bytes());
                Ok(())
            }
            _ => Err(Error::type_mismatch(oid::VOID, target_oid)),
        }
    }
}
