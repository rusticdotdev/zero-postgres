use super::*;

use bitvec::bits;
use bitvec::bitvec;

const ELEVEN_BITS_BINARY: [u8; 6] = [0, 0, 0, 11, 0xB3, 0xA0];

fn encoded<V: ToWireValue + ?Sized>(value: &V, target_oid: Oid) -> Vec<u8> {
    let mut buf = Vec::new();
    value
        .encode(target_oid, &mut buf, &TypeRegistry::default())
        .unwrap();
    buf
}

fn eleven_bits() -> BitVec<u8, Msb0> {
    bitvec![u8, Msb0; 1, 0, 1, 1, 0, 0, 1, 1, 1, 0, 1]
}

#[test]
fn bitvec_encode() {
    let buf = encoded(&eleven_bits(), oid::VARBIT);
    assert_eq!(buf[..4], 6_i32.to_be_bytes());
    assert_eq!(buf[4..], ELEVEN_BITS_BINARY);

    assert_eq!(encoded(eleven_bits().as_bitslice(), oid::BIT), buf);
}

#[test]
fn bitvec_encode_whole_bytes() {
    let buf = encoded(BitSlice::<u8, Msb0>::from_slice(&[0xDE, 0xAD]), oid::VARBIT);
    assert_eq!(buf, [0, 0, 0, 6, 0, 0, 0, 16, 0xDE, 0xAD]);
}

#[test]
fn bitvec_encode_empty() {
    let buf = encoded(&BitVec::<u8, Msb0>::new(), oid::VARBIT);
    assert_eq!(buf, [0, 0, 0, 4, 0, 0, 0, 0]);
}

#[test]
fn bitvec_encode_clears_unused_bits() {
    let storage = [0xFF_u8, 0xFF];
    let bits = &BitSlice::<u8, Msb0>::from_slice(&storage)[..11];
    let buf = encoded(bits, oid::VARBIT);
    assert_eq!(buf[4..], [0, 0, 0, 11, 0xFF, 0xE0]);
}

#[test]
fn bitvec_encode_slice_not_starting_at_byte_boundary() {
    let storage = eleven_bits();

    let within_one_byte = &storage[2..5];
    assert_eq!(within_one_byte, bits![u8, Msb0; 1, 1, 0]);
    assert_eq!(
        encoded(within_one_byte, oid::VARBIT)[4..],
        [0, 0, 0, 3, 0xC0]
    );

    let across_bytes = &storage[2..];
    assert_eq!(across_bytes, bits![u8, Msb0; 1, 1, 0, 0, 1, 1, 1, 0, 1]);
    assert_eq!(
        encoded(across_bytes, oid::VARBIT)[4..],
        [0, 0, 0, 9, 0xCE, 0x80]
    );
}

#[test]
fn bitvec_encode_oid_mismatch() {
    let mut buf = Vec::new();
    eleven_bits()
        .encode(oid::BYTEA, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn bitvec_natural_oid() {
    assert_eq!(
        BitVec::<u8, Msb0>::natural_oid(&TypeRegistry::default()),
        Some(oid::VARBIT)
    );
    assert_eq!(
        BitSlice::<u8, Msb0>::natural_oid(&TypeRegistry::default()),
        Some(oid::VARBIT)
    );
}

#[test]
fn bitvec_binary() {
    assert_eq!(
        BitVec::<u8, Msb0>::from_binary(oid::VARBIT, &ELEVEN_BITS_BINARY, &TypeRegistry::default())
            .unwrap(),
        eleven_bits()
    );
    assert_eq!(
        <&BitSlice<u8, Msb0>>::from_binary(oid::BIT, &ELEVEN_BITS_BINARY, &TypeRegistry::default())
            .unwrap(),
        eleven_bits()
    );
    assert!(
        BitVec::<u8, Msb0>::from_binary(oid::VARBIT, &[0, 0, 0, 0], &TypeRegistry::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn bitvec_binary_invalid() {
    BitVec::<u8, Msb0>::from_binary(oid::VARBIT, &[0, 0, 0, 11, 0xB3], &TypeRegistry::default())
        .unwrap_err();
    <&BitSlice<u8, Msb0>>::from_binary(oid::VARBIT, &[0, 0, 0], &TypeRegistry::default())
        .unwrap_err();
    BitVec::<u8, Msb0>::from_binary(oid::BYTEA, &ELEVEN_BITS_BINARY, &TypeRegistry::default())
        .unwrap_err();
}

#[test]
fn bitvec_text() {
    assert_eq!(
        BitVec::<u8, Msb0>::from_text(oid::VARBIT, b"10110011101", &TypeRegistry::default())
            .unwrap(),
        eleven_bits()
    );
    assert!(
        BitVec::<u8, Msb0>::from_text(oid::BIT, b"", &TypeRegistry::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn bitvec_text_invalid() {
    BitVec::<u8, Msb0>::from_text(oid::VARBIT, b"1012", &TypeRegistry::default()).unwrap_err();
    BitVec::<u8, Msb0>::from_text(oid::TEXT, b"101", &TypeRegistry::default()).unwrap_err();
    <&BitSlice<u8, Msb0>>::from_text(oid::VARBIT, b"101", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn bitvec_roundtrip() {
    let bits = eleven_bits();
    let buf = encoded(&bits, oid::VARBIT);
    assert_eq!(
        BitVec::<u8, Msb0>::from_binary(oid::VARBIT, &buf[4..], &TypeRegistry::default()).unwrap(),
        bits
    );
}

#[test]
fn bitvec_encode_unspecified_oid() {
    let mut buf = Vec::new();
    eleven_bits()
        .encode(0, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    eleven_bits()
        .as_bitslice()
        .encode(oid::TEXT, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn bitvec_binary_ignores_padding_bits() {
    assert_eq!(
        BitVec::<u8, Msb0>::from_binary(
            oid::VARBIT,
            &[0, 0, 0, 11, 0xB3, 0xBF],
            &TypeRegistry::default()
        )
        .unwrap(),
        eleven_bits()
    );
    assert_eq!(
        <&BitSlice<u8, Msb0>>::from_binary(
            oid::BIT,
            &[0, 0, 0, 11, 0xB3, 0xBF],
            &TypeRegistry::default()
        )
        .unwrap(),
        eleven_bits()
    );
}

#[test]
fn bitvec_roundtrip_at_every_length_and_offset() {
    let storage: BitVec<u8, Msb0> = (0..26).map(|index| index % 3 == 0).collect();
    for start in 0..9 {
        for end in start..storage.len() {
            let bits = &storage[start..end];
            let buf = encoded(bits, oid::VARBIT);
            assert_eq!(buf[4..8], ((end - start) as u32).to_be_bytes());
            assert_eq!(
                BitVec::<u8, Msb0>::from_binary(oid::VARBIT, &buf[4..], &TypeRegistry::default())
                    .unwrap(),
                bits
            );
            let digits: Vec<u8> = bits
                .iter()
                .map(|bit| if *bit { b'1' } else { b'0' })
                .collect();
            assert_eq!(
                BitVec::<u8, Msb0>::from_text(oid::VARBIT, &digits, &TypeRegistry::default())
                    .unwrap(),
                bits
            );
        }
    }
}
