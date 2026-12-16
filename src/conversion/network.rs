#[cfg(test)]
#[path = "network_tests.rs"]
mod tests;

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};

use super::bytes::HEX_LOOKUP;
use super::{ConnContext, FromWireValue, ToWireValue};

// A tag byte for inet and cidr
const IPV4_TAG: u8 = 2;
const IPV6_TAG: u8 = 3;

// ─── MAC Address ─────────────────────────────────────────────────────────────

fn mac_address_from_text<const N: usize>(text: &[u8]) -> Result<[u8; N], ConversionReason> {
    if text.len() != N * 3 - 1 {
        return Err(ConversionReason::Malformed("invalid MAC address length"));
    }
    let mut address = [0_u8; N];
    for (octet, chunk) in address.iter_mut().zip(text.chunks(3)) {
        let (&[high, low] | &[high, low, b':']) = chunk else {
            return Err(ConversionReason::Malformed("invalid MAC address separator"));
        };
        let high = HEX_LOOKUP[high as usize];
        let low = HEX_LOOKUP[low as usize];
        if (high | low) > 0x0F {
            return Err(ConversionReason::Malformed("invalid MAC address hex digit"));
        }
        *octet = (high << 4) | low;
    }
    Ok(address)
}

macro_rules! impl_mac_address {
    ($oid:ident, $length:literal) => {
        impl FromWireValue<'_> for [u8; $length] {
            fn from_text(
                oid: Oid,
                bytes: &[u8],
                _context: &ConnContext,
            ) -> Result<Self, ValueDecodeError> {
                if oid != oid::$oid {
                    return Err(ValueDecodeError::type_mismatch::<Self>(oid));
                }
                mac_address_from_text(bytes)
                    .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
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
                if oid != oid::$oid {
                    return Err(ValueDecodeError::type_mismatch::<Self>(oid));
                }
                bytes.try_into().map_err(|_unhelpful_err| {
                    ValueDecodeError::malformed::<Self>(oid, "invalid MAC address length")
                })
            }
        }

        impl ToWireValue for [u8; $length] {
            fn natural_oid(_context: &ConnContext) -> Option<Oid> {
                None
            }

            fn encode(
                &self,
                target_oid: Oid,
                buf: &mut Vec<u8>,
                _context: &ConnContext,
            ) -> Result<(), ValueEncodeError> {
                match target_oid {
                    oid::$oid => {
                        buf.extend_from_slice(&($length as i32).to_be_bytes());
                        buf.extend_from_slice(self);
                        Ok(())
                    }
                    _ => Err(ValueEncodeError::type_mismatch::<Self>(target_oid)),
                }
            }
        }
    };
}

impl_mac_address!(MACADDR, 6);
impl_mac_address!(MACADDR8, 8);

// ─── IP Address ──────────────────────────────────────────────────────────────

fn max_prefix_length(address: &IpAddr) -> u8 {
    match address {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    }
}

fn has_host_bits(address: &IpAddr, prefix_length: u8) -> bool {
    let prefix_length = u32::from(prefix_length);
    match address {
        IpAddr::V4(address) => {
            address.to_bits() & u32::MAX.checked_shr(prefix_length).unwrap_or(0) != 0
        }
        IpAddr::V6(address) => {
            address.to_bits() & u128::MAX.checked_shr(prefix_length).unwrap_or(0) != 0
        }
    }
}

fn inet_from_text(text: &[u8]) -> Result<(IpAddr, u8), ConversionReason> {
    let text = simdutf8::compat::from_utf8(text)
        .map_err(|_error| ConversionReason::Malformed("invalid UTF-8"))?;
    let (address, prefix_length) = match text.split_once('/') {
        Some((address, prefix_length)) => (address, Some(prefix_length)),
        None => (text, None),
    };
    let address: IpAddr = address
        .parse()
        .map_err(|_error| ConversionReason::Malformed("invalid IP address"))?;
    let prefix_length = match prefix_length {
        Some(prefix_length) => prefix_length
            .parse()
            .map_err(|_error| ConversionReason::Malformed("invalid prefix length"))?,
        None => max_prefix_length(&address),
    };
    if prefix_length > max_prefix_length(&address) {
        return Err(ConversionReason::Malformed("invalid prefix length"));
    }
    Ok((address, prefix_length))
}

fn inet_from_binary(bytes: &[u8]) -> Result<(IpAddr, u8), ConversionReason> {
    let (address, prefix_length) = match bytes.split_first_chunk::<4>() {
        Some((&[IPV4_TAG, prefix_length, _is_cidr, 4], octets)) => {
            let octets: [u8; 4] = octets.try_into().map_err(|_unhelpful_err| {
                ConversionReason::Malformed("invalid IP address length")
            })?;
            (IpAddr::V4(Ipv4Addr::from(octets)), prefix_length)
        }
        Some((&[IPV6_TAG, prefix_length, _is_cidr, 16], octets)) => {
            let octets: [u8; 16] = octets.try_into().map_err(|_unhelpful_err| {
                ConversionReason::Malformed("invalid IP address length")
            })?;
            (IpAddr::V6(Ipv6Addr::from(octets)), prefix_length)
        }
        _ => return Err(ConversionReason::Malformed("invalid IP address")),
    };
    if prefix_length > max_prefix_length(&address) {
        return Err(ConversionReason::Malformed("invalid prefix length"));
    }
    Ok((address, prefix_length))
}

impl FromWireValue<'_> for (IpAddr, u8) {
    fn from_text(oid: Oid, bytes: &[u8], _context: &ConnContext) -> Result<Self, ValueDecodeError> {
        match oid {
            oid::INET | oid::CIDR => {
                inet_from_text(bytes).map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
            }
            _ => Err(ValueDecodeError::type_mismatch::<Self>(oid)),
        }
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
        match oid {
            oid::INET | oid::CIDR => {
                inet_from_binary(bytes).map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
            }
            _ => Err(ValueDecodeError::type_mismatch::<Self>(oid)),
        }
    }
}

impl ToWireValue for (IpAddr, u8) {
    fn natural_oid(_context: &ConnContext) -> Option<Oid> {
        None
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        let (address, prefix_length) = *self;
        if !matches!(target_oid, oid::INET | oid::CIDR) {
            return Err(ValueEncodeError::new::<Self>(
                target_oid,
                ConversionReason::TypeMismatch("the target must be inet or cidr"),
            ));
        }
        if prefix_length > max_prefix_length(&address) {
            return Err(ValueEncodeError::out_of_range::<Self>(
                target_oid,
                "invalid prefix length for the address",
            ));
        }
        let is_cidr = target_oid == oid::CIDR;
        if is_cidr && has_host_bits(&address, prefix_length) {
            return Err(ValueEncodeError::malformed::<Self>(
                target_oid,
                "cidr has bits set to right of prefix",
            ));
        }
        match address {
            IpAddr::V4(address) => {
                buf.extend_from_slice(&8_i32.to_be_bytes());
                buf.extend_from_slice(&[IPV4_TAG, prefix_length, u8::from(is_cidr), 4]);
                buf.extend_from_slice(&address.octets());
            }
            IpAddr::V6(address) => {
                buf.extend_from_slice(&20_i32.to_be_bytes());
                buf.extend_from_slice(&[IPV6_TAG, prefix_length, u8::from(is_cidr), 16]);
                buf.extend_from_slice(&address.octets());
            }
        }
        Ok(())
    }
}
