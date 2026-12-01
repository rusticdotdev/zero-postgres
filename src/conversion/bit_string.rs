#[cfg(test)]
#[path = "bit_string_tests.rs"]
mod tests;

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::{FromWireValue, ToWireValue, TypeRegistry};

const MAX_BIT_LENGTH: usize = i32::MAX as usize - 7;

// ─── Encoding ────────────────────────────────────────────────────────────────

pub(super) fn encode_length_prefix_and_bit_length(
    bit_length: usize,
    target_oid: Oid,
    buf: &mut Vec<u8>,
) -> Result<()> {
    if !matches!(target_oid, oid::BIT | oid::VARBIT) {
        return Err(Error::type_mismatch(oid::VARBIT, target_oid));
    }
    if bit_length > MAX_BIT_LENGTH {
        return Err(Error::Encode(format!(
            "bit string of {} bits exceeds the maximum of {} bits",
            bit_length, MAX_BIT_LENGTH
        )));
    }
    let byte_length = bit_length.div_ceil(8);
    buf.extend_from_slice(&((4 + byte_length) as i32).to_be_bytes());
    buf.extend_from_slice(&(bit_length as i32).to_be_bytes());
    Ok(())
}

impl ToWireValue for (&[u8], u32) {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        None
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, _types: &TypeRegistry) -> Result<()> {
        if !matches!(target_oid, oid::BIT | oid::VARBIT) {
            return Err(Error::Encode(format!(
                "cannot encode (bytes, bit length) as oid {}; the target must be bit or varbit",
                target_oid
            )));
        }
        let (bytes, bit_length) = *self;
        let bit_length = bit_length as usize;
        if bytes.len() != bit_length.div_ceil(8) {
            return Err(Error::Encode(format!(
                "bit string of {} bits needs {} bytes, got {} bytes",
                bit_length,
                bit_length.div_ceil(8),
                bytes.len()
            )));
        }
        encode_length_prefix_and_bit_length(bit_length, target_oid, buf)?;
        buf.extend_from_slice(bytes);
        Ok(())
    }
}

impl ToWireValue for (Vec<u8>, u32) {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        None
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, types: &TypeRegistry) -> Result<()> {
        (self.0.as_slice(), self.1).encode(target_oid, buf, types)
    }
}

// ─── Decoding ────────────────────────────────────────────────────────────────

fn check_bit_string_oid(oid: Oid) -> Result<()> {
    match oid {
        oid::BIT | oid::VARBIT => Ok(()),
        _ => Err(Error::Decode(format!(
            "cannot decode oid {} as bit string",
            oid
        ))),
    }
}

fn bit_string_from_binary(bytes: &[u8]) -> Result<(&[u8], u32)> {
    let Some((bit_length, bit_bytes)) = bytes.split_first_chunk::<4>() else {
        return Err(Error::Decode(format!(
            "invalid bit string length: {}",
            bytes.len()
        )));
    };
    let bit_length = u32::from_be_bytes(*bit_length);
    if bit_length as usize > MAX_BIT_LENGTH {
        return Err(Error::Decode(format!("invalid bit length: {}", bit_length)));
    }
    if bit_bytes.len() != bit_length.div_ceil(8) as usize {
        return Err(Error::Decode(format!(
            "bit string of {} bits needs {} bytes, got {} bytes",
            bit_length,
            bit_length.div_ceil(8),
            bit_bytes.len()
        )));
    }
    Ok((bit_bytes, bit_length))
}

fn bit_string_from_text(text: &[u8]) -> Result<(Vec<u8>, u32)> {
    let bit_length = u32::try_from(text.len())
        .map_err(|e| Error::Decode(format!("invalid bit length: {}", e)))?;
    let mut bytes = Vec::with_capacity(text.len().div_ceil(8));
    for digits in text.chunks(8) {
        let mut byte = 0_u8;
        for (position, &digit) in digits.iter().enumerate() {
            match digit {
                b'0' => {}
                b'1' => byte |= 0x80 >> position,
                _ => return Err(Error::Decode("invalid bit string digit".into())),
            }
        }
        bytes.push(byte);
    }
    Ok((bytes, bit_length))
}

impl<'a> FromWireValue<'a> for (&'a [u8], u32) {
    fn from_text(oid: Oid, _bytes: &'a [u8], _types: &TypeRegistry) -> Result<Self> {
        check_bit_string_oid(oid)?;
        Err(Error::Decode(
            "cannot borrow bit string in text format as bytes; decode as (Vec<u8>, u32)".into(),
        ))
    }

    fn from_binary(oid: Oid, bytes: &'a [u8], _types: &TypeRegistry) -> Result<Self> {
        check_bit_string_oid(oid)?;
        bit_string_from_binary(bytes)
    }
}

impl FromWireValue<'_> for (Vec<u8>, u32) {
    fn from_text(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        check_bit_string_oid(oid)?;
        bit_string_from_text(bytes)
    }

    fn from_binary(oid: Oid, bytes: &[u8], _types: &TypeRegistry) -> Result<Self> {
        check_bit_string_oid(oid)?;
        let (bit_bytes, bit_length) = bit_string_from_binary(bytes)?;
        Ok((bit_bytes.to_vec(), bit_length))
    }
}
