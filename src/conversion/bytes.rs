//! Byte type implementations (`&[u8]`, `Vec<u8>`).

#[cfg(test)]
#[path = "bytes_tests.rs"]
mod tests;

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::{ConnContext, FromWireValue, ToWireValue};

const BORROWED_TEXT_UNSUPPORTED: &str =
    "cannot borrow bytea in text format as bytes; decode as Vec<u8>";

impl<'a> FromWireValue<'a> for &'a [u8] {
    fn from_text(
        oid: Oid,
        _bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::BYTEA {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        Err(ValueDecodeError::new::<Self>(
            oid,
            ConversionReason::TypeMismatch(BORROWED_TEXT_UNSUPPORTED),
        ))
    }

    fn from_borrowed_text(
        oid: Oid,
        bytes: &'a [u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::BYTEA {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        match memchr::memchr(b'\\', bytes) {
            None => Ok(bytes),
            Some(0) if bytes == b"\\x" => Ok(&bytes[2..]),
            Some(_) => Err(ValueDecodeError::new::<Self>(
                oid,
                ConversionReason::TypeMismatch(BORROWED_TEXT_UNSUPPORTED),
            )),
        }
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::BYTEA {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        Ok(bytes)
    }
}

impl FromWireValue<'_> for Vec<u8> {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if oid != oid::BYTEA {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        if bytes.starts_with(b"\\x") {
            decode_hex(&bytes[2..])
        } else {
            decode_escape(bytes)
        }
        .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        if oid != oid::BYTEA {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        Ok(bytes.to_vec())
    }
}

impl ToWireValue for [u8] {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::BYTEA)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match target_oid {
            oid::BYTEA => {
                buf.extend_from_slice(&(self.len() as i32).to_be_bytes());
                buf.extend_from_slice(self);
                Ok(())
            }
            _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
        }
    }
}

impl ToWireValue for Vec<u8> {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::BYTEA)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        self.as_slice().encode(target_oid, buf, context)
    }
}

/// Nibble lookup table: ASCII byte → 0x00–0x0F for valid hex, 0xFF for invalid.
pub(super) static HEX_LOOKUP: [u8; 256] = {
    let mut table = [0xFF_u8; 256];
    let mut i: usize = 0;
    while i < 256 {
        table[i] = match i as u8 {
            b'0'..=b'9' => i as u8 - b'0',
            b'a'..=b'f' => i as u8 - b'a' + 10,
            b'A'..=b'F' => i as u8 - b'A' + 10,
            _ => 0xFF,
        };
        i += 1;
    }
    table
};

/// Decode hex string to bytes
fn decode_hex(hex: &[u8]) -> Result<Vec<u8>, ConversionReason> {
    if !hex.len().is_multiple_of(2) {
        return Err(ConversionReason::Malformed("invalid hex length"));
    }

    let mut result = Vec::with_capacity(hex.len() >> 1);
    for &[hi, lo] in hex.as_chunks::<2>().0 {
        let high = HEX_LOOKUP[hi as usize];
        let low = HEX_LOOKUP[lo as usize];
        if (high | low) > 0x0F {
            return Err(ConversionReason::Malformed("invalid hex digit"));
        }
        result.push((high << 4) | low);
    }
    Ok(result)
}

fn decode_escape(text: &[u8]) -> Result<Vec<u8>, ConversionReason> {
    let mut result = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = memchr::memchr(b'\\', rest) {
        result.extend_from_slice(&rest[..position]);
        match rest[position + 1..] {
            [b'\\', ..] => {
                result.push(b'\\');
                rest = &rest[position + 2..];
            }
            [
                high @ b'0'..=b'3',
                middle @ b'0'..=b'7',
                low @ b'0'..=b'7',
                ..,
            ] => {
                result.push(((high - b'0') << 6) | ((middle - b'0') << 3) | (low - b'0'));
                rest = &rest[position + 4..];
            }
            _ => return Err(ConversionReason::Malformed("invalid bytea escape")),
        }
    }
    result.extend_from_slice(rest);
    Ok(result)
}
