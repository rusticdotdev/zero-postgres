use super::*;

#[test]
fn void_decode_empty() {
    <()>::from_text(oid::VOID, b"").unwrap();
    <()>::from_binary(oid::VOID, b"").unwrap();
}

#[test]
fn void_decode_non_empty() {
    <()>::from_text(oid::VOID, b"x").unwrap_err();
    <()>::from_text(oid::VOID, b"\0").unwrap_err();
    <()>::from_binary(oid::VOID, &[0, 0, 0, 0]).unwrap_err();
    <()>::from_binary(oid::VOID, &[0]).unwrap_err();
}

#[test]
fn void_decode_wrong_oid() {
    <()>::from_text(oid::TEXT, b"").unwrap_err();
    <()>::from_binary(oid::TEXT, b"").unwrap_err();
    <()>::from_text(oid::INT4, b"").unwrap_err();
    <()>::from_binary(oid::BYTEA, b"").unwrap_err();
}

#[test]
fn void_decode_null() {
    <()>::from_null().unwrap();
    assert_eq!(Option::<()>::from_null().unwrap(), None);
    assert_eq!(Option::<()>::from_text(oid::VOID, b"").unwrap(), Some(()));
    assert_eq!(Option::<()>::from_binary(oid::VOID, b"").unwrap(), Some(()));
    Option::<()>::from_binary(oid::VOID, b"x").unwrap_err();
}

#[test]
fn void_encode() {
    let mut buf = Vec::new();
    ().encode(oid::VOID, &mut buf).unwrap();
    assert_eq!(buf, [0, 0, 0, 0]);
    ().encode(oid::VOID, &mut buf).unwrap();
    assert_eq!(buf, [0, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn void_encode_wrong_oid() {
    let mut buf = Vec::new();
    ().encode(oid::INT4, &mut buf).unwrap_err();
    ().encode(oid::TEXT, &mut buf).unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn void_natural_oid() {
    assert_eq!(<() as ToWireValue>::NATURAL_OID, oid::VOID);
    assert_eq!(<Option<()> as ToWireValue>::NATURAL_OID, oid::VOID);
}
