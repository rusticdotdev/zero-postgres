use super::*;

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const MACADDR: [u8; 6] = [0x08, 0x00, 0x2b, 0x01, 0x02, 0x03];
const MACADDR8: [u8; 8] = [0x08, 0x00, 0x2b, 0x01, 0x02, 0x03, 0x04, 0x05];

#[test]
fn macaddr_text() {
    assert_eq!(
        <[u8; 6]>::from_text(oid::MACADDR, b"08:00:2b:01:02:03", &TypeRegistry::default()).unwrap(),
        MACADDR
    );
    assert_eq!(
        <[u8; 6]>::from_text(oid::MACADDR, b"FF:ff:00:aB:Cd:9e", &TypeRegistry::default()).unwrap(),
        [0xff, 0xff, 0x00, 0xab, 0xcd, 0x9e]
    );
}

#[test]
fn macaddr8_text() {
    assert_eq!(
        <[u8; 8]>::from_text(
            oid::MACADDR8,
            b"08:00:2b:01:02:03:04:05",
            &TypeRegistry::default()
        )
        .unwrap(),
        MACADDR8
    );
}

#[test]
fn macaddr_text_invalid() {
    <[u8; 6]>::from_text(oid::MACADDR, b"", &TypeRegistry::default()).unwrap_err();
    <[u8; 6]>::from_text(oid::MACADDR, b"08:00:2b:01:02", &TypeRegistry::default()).unwrap_err();
    <[u8; 6]>::from_text(
        oid::MACADDR,
        b"08:00:2b:01:02:03:04:05",
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <[u8; 6]>::from_text(oid::MACADDR, b"08-00-2b-01-02-03", &TypeRegistry::default()).unwrap_err();
    <[u8; 6]>::from_text(oid::MACADDR, b"08002b:01:02:0304", &TypeRegistry::default()).unwrap_err();
    <[u8; 6]>::from_text(oid::MACADDR, b"08:00:2g:01:02:03", &TypeRegistry::default()).unwrap_err();
    <[u8; 6]>::from_text(oid::MACADDR, b"08:00:2b:01:02:0:", &TypeRegistry::default()).unwrap_err();
    <[u8; 8]>::from_text(
        oid::MACADDR8,
        b"08:00:2b:01:02:03",
        &TypeRegistry::default(),
    )
    .unwrap_err();
}

#[test]
fn macaddr_binary() {
    assert_eq!(
        <[u8; 6]>::from_binary(oid::MACADDR, &MACADDR, &TypeRegistry::default()).unwrap(),
        MACADDR
    );
    assert_eq!(
        <[u8; 8]>::from_binary(oid::MACADDR8, &MACADDR8, &TypeRegistry::default()).unwrap(),
        MACADDR8
    );
    <[u8; 6]>::from_binary(oid::MACADDR, &MACADDR8, &TypeRegistry::default()).unwrap_err();
    <[u8; 8]>::from_binary(oid::MACADDR8, &MACADDR, &TypeRegistry::default()).unwrap_err();
}

#[test]
fn macaddr_oid_mismatch() {
    <[u8; 6]>::from_text(
        oid::MACADDR8,
        b"08:00:2b:01:02:03",
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <[u8; 6]>::from_binary(oid::BYTEA, &MACADDR, &TypeRegistry::default()).unwrap_err();
    <[u8; 8]>::from_text(
        oid::MACADDR,
        b"08:00:2b:01:02:03:04:05",
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <[u8; 8]>::from_binary(oid::BYTEA, &MACADDR8, &TypeRegistry::default()).unwrap_err();
}

#[test]
fn macaddr_encode() {
    let mut buf = Vec::new();
    MACADDR
        .encode(oid::MACADDR, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[..4], 6_i32.to_be_bytes());
    assert_eq!(buf[4..], MACADDR);

    buf.clear();
    MACADDR8
        .encode(oid::MACADDR8, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[..4], 8_i32.to_be_bytes());
    assert_eq!(buf[4..], MACADDR8);
}

#[test]
fn macaddr_encode_oid_mismatch() {
    let mut buf = Vec::new();
    MACADDR
        .encode(oid::MACADDR8, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    MACADDR
        .encode(oid::BYTEA, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    MACADDR8
        .encode(oid::MACADDR, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    MACADDR
        .encode(0, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    MACADDR8
        .encode(0, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn macaddr_natural_oid() {
    assert_eq!(<[u8; 6]>::natural_oid(&TypeRegistry::default()), None);
    assert_eq!(<[u8; 8]>::natural_oid(&TypeRegistry::default()), None);
}

fn ipv4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

fn ipv6(text: &str) -> IpAddr {
    IpAddr::V6(text.parse::<Ipv6Addr>().unwrap())
}

#[test]
fn inet_text() {
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::INET, b"192.168.1.5/24", &TypeRegistry::default()).unwrap(),
        (ipv4(192, 168, 1, 5), 24)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::INET, b"192.168.1.5", &TypeRegistry::default()).unwrap(),
        (ipv4(192, 168, 1, 5), 32)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::INET, b"0.0.0.0/0", &TypeRegistry::default()).unwrap(),
        (ipv4(0, 0, 0, 0), 0)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::INET, b"::1", &TypeRegistry::default()).unwrap(),
        (ipv6("::1"), 128)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::INET, b"2001:db8::1/64", &TypeRegistry::default()).unwrap(),
        (ipv6("2001:db8::1"), 64)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::INET, b"::ffff:1.2.3.4", &TypeRegistry::default()).unwrap(),
        (ipv6("::ffff:102:304"), 128)
    );
}

#[test]
fn cidr_text() {
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::CIDR, b"192.168.1.0/24", &TypeRegistry::default()).unwrap(),
        (ipv4(192, 168, 1, 0), 24)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_text(oid::CIDR, b"2001:db8::/32", &TypeRegistry::default()).unwrap(),
        (ipv6("2001:db8::"), 32)
    );
}

#[test]
fn inet_text_invalid() {
    <(IpAddr, u8)>::from_text(oid::INET, b"", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"192.168.1/24", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"192.168.1.5/33", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"192.168.1.5/", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"192.168.1.5/-1", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"::1/129", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"::1/256", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::TEXT, b"192.168.1.5", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn inet_binary() {
    assert_eq!(
        <(IpAddr, u8)>::from_binary(
            oid::INET,
            &[2, 24, 0, 4, 192, 168, 1, 5],
            &TypeRegistry::default()
        )
        .unwrap(),
        (ipv4(192, 168, 1, 5), 24)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_binary(
            oid::CIDR,
            &[2, 24, 1, 4, 192, 168, 1, 0],
            &TypeRegistry::default()
        )
        .unwrap(),
        (ipv4(192, 168, 1, 0), 24)
    );
    let mut bytes = vec![3, 64, 0, 16];
    bytes.extend_from_slice(&"2001:db8::1".parse::<Ipv6Addr>().unwrap().octets());
    assert_eq!(
        <(IpAddr, u8)>::from_binary(oid::INET, &bytes, &TypeRegistry::default()).unwrap(),
        (ipv6("2001:db8::1"), 64)
    );
}

#[test]
fn inet_binary_invalid() {
    <(IpAddr, u8)>::from_binary(oid::INET, &[], &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_binary(
        oid::INET,
        &[1, 24, 0, 4, 192, 168, 1, 5],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <(IpAddr, u8)>::from_binary(
        oid::INET,
        &[2, 33, 0, 4, 192, 168, 1, 5],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <(IpAddr, u8)>::from_binary(
        oid::INET,
        &[2, 24, 0, 4, 192, 168, 1],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <(IpAddr, u8)>::from_binary(
        oid::INET,
        &[2, 24, 0, 4, 192, 168, 1, 5, 0],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <(IpAddr, u8)>::from_binary(
        oid::INET,
        &[2, 24, 0, 16, 192, 168, 1, 5],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <(IpAddr, u8)>::from_binary(
        oid::INET,
        &[3, 64, 0, 16, 0, 0, 0, 0],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    let mut bytes = vec![3, 129, 0, 16];
    bytes.extend_from_slice(&[0; 16]);
    <(IpAddr, u8)>::from_binary(oid::INET, &bytes, &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_binary(
        oid::BYTEA,
        &[2, 24, 0, 4, 192, 168, 1, 5],
        &TypeRegistry::default(),
    )
    .unwrap_err();
}

#[test]
fn inet_encode() {
    let mut buf = Vec::new();
    (ipv4(192, 168, 1, 5), 24_u8)
        .encode(oid::INET, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[..4], 8_i32.to_be_bytes());
    assert_eq!(buf[4..], [2, 24, 0, 4, 192, 168, 1, 5]);

    buf.clear();
    (ipv6("2001:db8::1"), 64_u8)
        .encode(oid::INET, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[..4], 20_i32.to_be_bytes());
    assert_eq!(buf[4..8], [3, 64, 0, 16]);
    assert_eq!(
        buf[8..],
        "2001:db8::1".parse::<Ipv6Addr>().unwrap().octets()
    );
}

#[test]
fn cidr_encode() {
    let mut buf = Vec::new();
    (ipv4(192, 168, 1, 0), 24_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[4..], [2, 24, 1, 4, 192, 168, 1, 0]);

    buf.clear();
    (ipv4(192, 168, 1, 5), 32_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[4..], [2, 32, 1, 4, 192, 168, 1, 5]);

    buf.clear();
    (ipv4(0, 0, 0, 0), 0_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[4..], [2, 0, 1, 4, 0, 0, 0, 0]);

    buf.clear();
    (ipv6("2001:db8::"), 32_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap();
    assert_eq!(buf[4..8], [3, 32, 1, 16]);
}

#[test]
fn cidr_encode_host_bits() {
    let mut buf = Vec::new();
    (ipv4(192, 168, 1, 5), 24_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv4(0, 0, 0, 1), 0_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv6("2001:db8::1"), 64_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv6("::1"), 127_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn inet_encode_invalid() {
    let mut buf = Vec::new();
    (ipv4(192, 168, 1, 5), 33_u8)
        .encode(oid::INET, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv6("::1"), 129_u8)
        .encode(oid::INET, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv4(192, 168, 1, 5), 24_u8)
        .encode(oid::TEXT, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv4(192, 168, 1, 5), 24_u8)
        .encode(0, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn inet_roundtrip() {
    for value in [
        (ipv4(10, 1, 2, 3), 8_u8),
        (ipv4(255, 255, 255, 255), 32),
        (ipv6("fe80::1"), 10),
        (ipv6("::"), 0),
    ] {
        let mut buf = Vec::new();
        value
            .encode(oid::INET, &mut buf, &TypeRegistry::default())
            .unwrap();
        assert_eq!(
            <(IpAddr, u8)>::from_binary(oid::INET, &buf[4..], &TypeRegistry::default()).unwrap(),
            value
        );
    }
}

#[test]
fn inet_natural_oid() {
    assert_eq!(<(IpAddr, u8)>::natural_oid(&TypeRegistry::default()), None);
}

#[test]
fn macaddr_text_non_ascii() {
    <[u8; 6]>::from_text(
        oid::MACADDR,
        b"\xff\xff:00:2b:01:02:03",
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <[u8; 8]>::from_text(
        oid::MACADDR8,
        b"08:00:2b:01:02:03:04:\xc3\xa9",
        &TypeRegistry::default(),
    )
    .unwrap_err();
    <[u8; 6]>::from_binary(oid::MACADDR, &[], &TypeRegistry::default()).unwrap_err();
}

#[test]
fn inet_text_rejects_non_utf8_and_zone() {
    <(IpAddr, u8)>::from_text(oid::INET, b"\xff.0.0.1", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"fe80::1%eth0", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::INET, b"10.0.0.1/8/8", &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_text(oid::CIDR, b"10.0.0.0/33", &TypeRegistry::default()).unwrap_err();
}

#[test]
fn inet_binary_prefix_length_boundaries_and_is_cidr_flag() {
    assert_eq!(
        <(IpAddr, u8)>::from_binary(
            oid::INET,
            &[2, 32, 1, 4, 10, 0, 0, 1],
            &TypeRegistry::default()
        )
        .unwrap(),
        (ipv4(10, 0, 0, 1), 32)
    );
    assert_eq!(
        <(IpAddr, u8)>::from_binary(
            oid::CIDR,
            &[2, 0, 0, 4, 0, 0, 0, 0],
            &TypeRegistry::default()
        )
        .unwrap(),
        (ipv4(0, 0, 0, 0), 0)
    );
    let mut bytes = vec![3, 128, 1, 16];
    bytes.extend_from_slice(&"::1".parse::<Ipv6Addr>().unwrap().octets());
    assert_eq!(
        <(IpAddr, u8)>::from_binary(oid::CIDR, &bytes, &TypeRegistry::default()).unwrap(),
        (ipv6("::1"), 128)
    );
}

#[test]
fn inet_binary_family_and_address_length_mismatch() {
    <(IpAddr, u8)>::from_binary(
        oid::INET,
        &[3, 24, 0, 4, 192, 168, 1, 5],
        &TypeRegistry::default(),
    )
    .unwrap_err();
    let mut bytes = vec![2, 24, 0, 4];
    bytes.extend_from_slice(&[0; 16]);
    <(IpAddr, u8)>::from_binary(oid::INET, &bytes, &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_binary(oid::INET, &[2, 24, 0, 4], &TypeRegistry::default()).unwrap_err();
    <(IpAddr, u8)>::from_binary(oid::INET, &[2, 24, 0], &TypeRegistry::default()).unwrap_err();
}

#[test]
fn cidr_encode_invalid_prefix_length() {
    let mut buf = Vec::new();
    (ipv4(0, 0, 0, 0), 33_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv6("::"), 129_u8)
        .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    (ipv6("::"), u8::MAX)
        .encode(oid::INET, &mut buf, &TypeRegistry::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn cidr_roundtrip() {
    for value in [
        (ipv4(10, 0, 0, 0), 8_u8),
        (ipv4(10, 1, 2, 3), 32),
        (ipv4(0, 0, 0, 0), 0),
        (ipv6("2001:db8::1"), 128),
        (ipv6("::"), 0),
        (ipv6("ff00::"), 8),
    ] {
        let mut buf = vec![0xAA];
        value
            .encode(oid::CIDR, &mut buf, &TypeRegistry::default())
            .unwrap();
        assert_eq!(buf[0], 0xAA);
        assert_eq!(buf[7], 1);
        assert_eq!(
            <(IpAddr, u8)>::from_binary(oid::CIDR, &buf[5..], &TypeRegistry::default()).unwrap(),
            value
        );
    }
}
