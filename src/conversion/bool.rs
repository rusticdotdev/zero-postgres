use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

impl FromWireValue<'_> for bool {
    fn from_text(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        if oid != oid::BOOL {
            return Err(Error::Decode(format!("cannot decode oid {} as bool", oid)));
        }
        match bytes {
            b"t" | b"true" | b"TRUE" | b"T" | b"1" => Ok(true),
            b"f" | b"false" | b"FALSE" | b"F" | b"0" => Ok(false),
            _ => Err(Error::Decode(format!(
                "invalid boolean: {:?}",
                String::from_utf8_lossy(bytes)
            ))),
        }
    }

    fn from_binary(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        if oid != oid::BOOL {
            return Err(Error::Decode(format!("cannot decode oid {} as bool", oid)));
        }
        if bytes.len() != 1 {
            return Err(Error::Decode(format!(
                "invalid boolean length: {}",
                bytes.len()
            )));
        }
        Ok(bytes[0] != 0)
    }
}

impl ToWireValue for bool {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::BOOL)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, _types: &TypeRegistry) -> Result<()> {
        match target_oid {
            oid::BOOL => {
                buf.extend_from_slice(&1_i32.to_be_bytes());
                buf.push(if *self { 1 } else { 0 });
                Ok(())
            }
            _ => Err(Error::type_mismatch(oid::BOOL, target_oid)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bool_text() {
        assert!(bool::from_text(oid::BOOL, b"t", &TypeRegistry::default()).unwrap());
        assert!(bool::from_text(oid::BOOL, b"true", &TypeRegistry::default()).unwrap());
        assert!(!bool::from_text(oid::BOOL, b"f", &TypeRegistry::default()).unwrap());
        assert!(!bool::from_text(oid::BOOL, b"false", &TypeRegistry::default()).unwrap());
    }

    #[test]
    fn bool_binary() {
        assert!(bool::from_binary(oid::BOOL, &[1], &TypeRegistry::default()).unwrap());
        assert!(!bool::from_binary(oid::BOOL, &[0], &TypeRegistry::default()).unwrap());
    }
}
