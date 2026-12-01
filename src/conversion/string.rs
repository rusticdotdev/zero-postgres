//! String type implementations (&str, String).

#[cfg(test)]
#[path = "string_tests.rs"]
mod tests;

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

const JSONB_VERSION: u8 = 1;
const JSONPATH_VERSION: u8 = 1;

#[cold]
#[inline(never)]
fn from_binary_for_non_builtin_oid<'a, T: FromWireValue<'a>>(
    oid: Oid,
    bytes: &'a [u8],
    types: &TypeRegistry,
    rust_type: &str,
) -> Result<T> {
    let wire_oid = types.wire_oid(oid);
    if wire_oid == oid {
        return Err(Error::Decode(format!(
            "cannot decode oid {} as {}",
            oid, rust_type
        )));
    }
    T::from_binary(wire_oid, bytes, types)
}

#[cold]
#[inline(never)]
fn encode_for_non_builtin_oid(
    text: &str,
    target_oid: Oid,
    buf: &mut Vec<u8>,
    types: &TypeRegistry,
) -> Result<()> {
    let wire_oid = types.wire_oid(target_oid);
    if wire_oid == target_oid {
        return Err(Error::type_mismatch(oid::TEXT, target_oid));
    }
    text.encode(wire_oid, buf, types)
}

impl<'a> FromWireValue<'a> for &'a str {
    fn from_text(_oid: Oid, bytes: &'a [u8], _types: &TypeRegistry) -> Result<Self> {
        simdutf8::compat::from_utf8(bytes)
            .map_err(|e| Error::Decode(format!("invalid UTF-8: {}", e)))
    }

    fn from_binary(oid: Oid, bytes: &'a [u8], types: &TypeRegistry) -> Result<Self> {
        match (oid, bytes.split_first()) {
            (oid::JSONB, Some((&JSONB_VERSION, text)))
            | (oid::JSONPATH, Some((&JSONPATH_VERSION, text))) => {
                return Self::from_binary(oid::TEXT, text, types);
            }
            (oid::JSONB | oid::JSONPATH, _) => {
                return Err(Error::Decode(format!(
                    "unsupported binary version for oid {}",
                    oid
                )));
            }
            _ => {}
        }
        // Note: NUMERIC binary format is NOT UTF-8, so we don't accept it here
        if !matches!(
            oid,
            oid::TEXT | oid::VARCHAR | oid::BPCHAR | oid::NAME | oid::JSON | oid::XML
        ) {
            return from_binary_for_non_builtin_oid(oid, bytes, types, "str");
        }
        simdutf8::compat::from_utf8(bytes)
            .map_err(|e| Error::Decode(format!("invalid UTF-8: {}", e)))
    }
}

impl FromWireValue<'_> for String {
    fn from_text(_oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        simdutf8::compat::from_utf8(bytes)
            .map(|s| s.to_owned())
            .map_err(|e| Error::Decode(format!("invalid UTF-8: {}", e)))
    }

    fn from_binary(oid: Oid, bytes: &[u8], types: &TypeRegistry) -> Result<Self> {
        match (oid, bytes.split_first()) {
            (oid::JSONB, Some((&JSONB_VERSION, text)))
            | (oid::JSONPATH, Some((&JSONPATH_VERSION, text))) => {
                return Self::from_binary(oid::TEXT, text, types);
            }
            (oid::JSONB | oid::JSONPATH, _) => {
                return Err(Error::Decode(format!(
                    "unsupported binary version for oid {}",
                    oid
                )));
            }
            _ => {}
        }
        // Note: NUMERIC binary format is NOT UTF-8, so we don't accept it here
        if !matches!(
            oid,
            oid::TEXT | oid::VARCHAR | oid::BPCHAR | oid::NAME | oid::JSON | oid::XML
        ) {
            return from_binary_for_non_builtin_oid(oid, bytes, types, "String");
        }
        simdutf8::compat::from_utf8(bytes)
            .map(|s| s.to_owned())
            .map_err(|e| Error::Decode(format!("invalid UTF-8: {}", e)))
    }
}

impl ToWireValue for str {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::TEXT)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, types: &TypeRegistry) -> Result<()> {
        match target_oid {
            oid::TEXT
            | oid::VARCHAR
            | oid::BPCHAR
            | oid::NAME
            | oid::JSON
            | oid::NUMERIC
            | oid::XML => {
                let bytes = self.as_bytes();
                buf.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
                buf.extend_from_slice(bytes);
                Ok(())
            }
            oid::JSONB => encode_with_version(JSONB_VERSION, self, buf),
            oid::JSONPATH => encode_with_version(JSONPATH_VERSION, self, buf),
            _ => encode_for_non_builtin_oid(self, target_oid, buf, types),
        }
    }
}

impl ToWireValue for String {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::TEXT)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, types: &TypeRegistry) -> Result<()> {
        self.as_str().encode(target_oid, buf, types)
    }
}

fn encode_with_version(version: u8, text: &str, buf: &mut Vec<u8>) -> Result<()> {
    let bytes = text.as_bytes();
    buf.extend_from_slice(&((bytes.len() + 1) as i32).to_be_bytes());
    buf.push(version);
    buf.extend_from_slice(bytes);
    Ok(())
}
