#[cfg(test)]
#[path = "bit_string_tests.rs"]
mod tests;

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::{ConnContext, FromWireValue, ToWireValue};

const MAX_BIT_LENGTH: usize = i32::MAX as usize - 7;

// ─── Encoding ────────────────────────────────────────────────────────────────

pub(super) fn encode_length_prefix_and_bit_length(
    bit_length: usize,
    target_oid: Oid,
    buf: &mut Vec<u8>,
) -> Result<(), ConversionReason> {
    if !matches!(target_oid, oid::BIT | oid::VARBIT) {
        return Err(ConversionReason::TypeMismatch(
            "the target must be bit or varbit",
        ));
    }
    if bit_length > MAX_BIT_LENGTH {
        return Err(ConversionReason::OutOfRange(
            "bit string exceeds the maximum bit length 2147483640",
        ));
    }
    let byte_length = bit_length.div_ceil(8);
    buf.extend_from_slice(&((4 + byte_length) as i32).to_be_bytes());
    buf.extend_from_slice(&(bit_length as i32).to_be_bytes());
    Ok(())
}

impl ToWireValue for (&[u8], u32) {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        None
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        if !matches!(target_oid, oid::BIT | oid::VARBIT) {
            return Err(ValueEncodeError::type_mismatch::<Self>(target_oid));
        }
        let (bytes, bit_length) = *self;
        let bit_length = bit_length as usize;
        if bytes.len() != bit_length.div_ceil(8) {
            return Err(ValueEncodeError::malformed::<Self>(
                target_oid,
                "bit string byte length does not match its bit length",
            ));
        }
        encode_length_prefix_and_bit_length(bit_length, target_oid, buf)
            .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))?;
        buf.extend_from_slice(bytes);
        Ok(())
    }
}

impl ToWireValue for (Vec<u8>, u32) {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        None
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        (self.0.as_slice(), self.1).encode(target_oid, buf, context)
    }
}

// ─── Decoding ────────────────────────────────────────────────────────────────

pub(super) fn check_bit_string_oid<T: ?Sized>(oid: Oid) -> Result<(), ValueDecodeError> {
    match oid {
        oid::BIT | oid::VARBIT => Ok(()),
        _ => Err(ValueDecodeError::type_mismatch::<T>(oid)),
    }
}

pub(super) fn bit_string_from_binary(bytes: &[u8]) -> Result<(&[u8], u32), ConversionReason> {
    let Some((bit_length, bit_bytes)) = bytes.split_first_chunk::<4>() else {
        return Err(ConversionReason::Malformed("invalid bit string length"));
    };
    let bit_length = u32::from_be_bytes(*bit_length);
    if bit_length as usize > MAX_BIT_LENGTH {
        return Err(ConversionReason::Malformed("invalid bit length"));
    }
    if bit_bytes.len() != bit_length.div_ceil(8) as usize {
        return Err(ConversionReason::Malformed(
            "bit string byte length does not match its bit length",
        ));
    }
    Ok((bit_bytes, bit_length))
}

pub(super) fn bit_string_from_text(text: &[u8]) -> Result<(Vec<u8>, u32), ConversionReason> {
    let bit_length = u32::try_from(text.len())
        .map_err(|_unhelpful_err| ConversionReason::OutOfRange("invalid bit length"))?;
    let mut bytes = Vec::with_capacity(text.len().div_ceil(8));
    for digits in text.chunks(8) {
        let mut byte = 0_u8;
        for (position, &digit) in digits.iter().enumerate() {
            match digit {
                b'0' => {}
                b'1' => byte |= 0x80 >> position,
                _ => {
                    return Err(ConversionReason::Malformed("invalid bit string digit"));
                }
            }
        }
        bytes.push(byte);
    }
    Ok((bytes, bit_length))
}

impl<'a> FromWireValue<'a> for (&'a [u8], u32) {
    fn from_text(
        oid: Oid,
        _bytes: &'a [u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        check_bit_string_oid::<Self>(oid)?;
        Err(ValueDecodeError::new::<Self>(
            oid,
            ConversionReason::TypeMismatch(
                "cannot borrow bit string in text format as bytes; decode as (Vec<u8>, u32)",
            ),
        ))
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        check_bit_string_oid::<Self>(oid)?;
        bit_string_from_binary(bytes).map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
    }
}

impl FromWireValue<'_> for (Vec<u8>, u32) {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        check_bit_string_oid::<Self>(oid)?;
        bit_string_from_text(bytes).map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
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
        check_bit_string_oid::<Self>(oid)?;
        let (bit_bytes, bit_length) = bit_string_from_binary(bytes)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))?;
        Ok((bit_bytes.to_vec(), bit_length))
    }
}
