#[cfg(test)]
#[path = "bitvec_tests.rs"]
mod tests;

use bitvec::domain::Domain;
use bitvec::field::BitField;
use bitvec::order::Msb0;
use bitvec::slice::BitSlice;
use bitvec::vec::BitVec;

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};

use super::bit_string::encode_length_prefix_and_bit_length;
use super::{FromWireValue, ToWireValue, TypeRegistry};

impl ToWireValue for BitSlice<u8, Msb0> {
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::VARBIT)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, _types: &TypeRegistry) -> Result<()> {
        encode_length_prefix_and_bit_length(self.len(), target_oid, buf)?;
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
    fn natural_oid(_types: &TypeRegistry) -> Option<Oid> {
        Some(oid::VARBIT)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, types: &TypeRegistry) -> Result<()> {
        self.as_bitslice().encode(target_oid, buf, types)
    }
}

impl<'a> FromWireValue<'a> for &'a BitSlice<u8, Msb0> {
    fn from_text(oid: Oid, bytes: &'a [u8], types: &TypeRegistry) -> Result<Self> {
        <(&[u8], u32)>::from_text(oid, bytes, types)?;
        Err(Error::Decode(
            "cannot borrow bit string in text format as BitSlice; decode as BitVec".into(),
        ))
    }

    fn from_binary(oid: Oid, bytes: &'a [u8], types: &TypeRegistry) -> Result<Self> {
        let (bit_bytes, bit_length) = <(&[u8], u32)>::from_binary(oid, bytes, types)?;
        BitSlice::try_from_slice(bit_bytes)
            .map_err(|e| Error::Decode(format!("invalid bit string: {}", e)))?
            .get(..bit_length as usize)
            .ok_or_else(|| Error::Decode(format!("invalid bit length: {}", bit_length)))
    }
}

impl FromWireValue<'_> for BitVec<u8, Msb0> {
    fn from_text(oid: Oid, bytes: &[u8], types: &TypeRegistry) -> Result<Self> {
        let (bit_bytes, bit_length) = <(Vec<u8>, u32)>::from_text(oid, bytes, types)?;
        let mut bits = BitVec::try_from_vec(bit_bytes)
            .map_err(|_unhelpful_err| Error::Decode("bit string is too long".into()))?;
        bits.truncate(bit_length as usize);
        Ok(bits)
    }

    fn from_binary(oid: Oid, bytes: &[u8], types: &TypeRegistry) -> Result<Self> {
        <&BitSlice<u8, Msb0>>::from_binary(oid, bytes, types).map(BitSlice::to_bitvec)
    }
}
