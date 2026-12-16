#[cfg(test)]
#[path = "bitvec_tests.rs"]
mod tests;

use bitvec::domain::Domain;
use bitvec::field::BitField;
use bitvec::order::Msb0;
use bitvec::slice::BitSlice;
use bitvec::vec::BitVec;

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::bit_string::{
    bit_string_from_binary, bit_string_from_text, check_bit_string_oid,
    encode_length_prefix_and_bit_length,
};
use super::{ConnContext, FromWireValue, ToWireValue};

impl ToWireValue for BitSlice<u8, Msb0> {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::VARBIT)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        encode_length_prefix_and_bit_length(self.len(), target_oid, buf)
            .map_err(|reason| ValueEncodeError::new::<Self>(target_oid, reason))?;
        match self.domain() {
            Domain::Region {
                head: None,
                body,
                tail,
            } => {
                buf.extend_from_slice(body);
                if let Some(tail) = tail {
                    buf.push(tail.load_value());
                }
            }
            Domain::Region { head: Some(_), .. } | Domain::Enclave(_) => {
                buf.extend(
                    self.chunks(8)
                        .map(|bits| bits.load_be::<u8>() << (8 - bits.len())),
                );
            }
        }
        Ok(())
    }
}

impl ToWireValue for BitVec<u8, Msb0> {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        Some(oid::VARBIT)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        self.as_bitslice().encode(target_oid, buf, context)
    }
}

impl<'a> FromWireValue<'a> for &'a BitSlice<u8, Msb0> {
    fn from_text(
        oid: Oid,
        _bytes: &'a [u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        check_bit_string_oid::<Self>(oid)?;
        Err(ValueDecodeError::new::<Self>(
            oid,
            ConversionReason::TypeMismatch(
                "cannot borrow bit string in text format as BitSlice; decode as BitVec",
            ),
        ))
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        check_bit_string_oid::<Self>(oid)?;
        let (bit_bytes, bit_length) = bit_string_from_binary(bytes)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))?;
        BitSlice::try_from_slice(bit_bytes)
            .map_err(|_unhelpful_err| {
                ValueDecodeError::out_of_range::<Self>(oid, "invalid bit string")
            })?
            .get(..bit_length as usize)
            .ok_or_else(|| ValueDecodeError::malformed::<Self>(oid, "invalid bit length"))
    }
}

impl FromWireValue<'_> for BitVec<u8, Msb0> {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        check_bit_string_oid::<Self>(oid)?;
        let (bit_bytes, bit_length) = bit_string_from_text(bytes)
            .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))?;
        let mut bits = BitVec::try_from_vec(bit_bytes).map_err(|_unhelpful_err| {
            ValueDecodeError::out_of_range::<Self>(oid, "bit string is too long")
        })?;
        bits.truncate(bit_length as usize);
        Ok(bits)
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
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        <&BitSlice<u8, Msb0>>::from_binary(oid, bytes, context)
            .map(BitSlice::to_bitvec)
            .map_err(|error| ValueDecodeError::new::<Self>(error.oid, error.reason))
    }
}
