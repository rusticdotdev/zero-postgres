use super::*;

#[test]
fn void_decode_empty() {
    <()>::from_text(oid::VOID, b"", &ConnContext::default()).unwrap();
    <()>::from_binary(oid::VOID, b"", &ConnContext::default()).unwrap();
}

#[test]
fn void_decode_non_empty() {
    <()>::from_text(oid::VOID, b"x", &ConnContext::default()).unwrap_err();
    <()>::from_text(oid::VOID, b"\0", &ConnContext::default()).unwrap_err();
    <()>::from_binary(oid::VOID, &[0, 0, 0, 0], &ConnContext::default()).unwrap_err();
    <()>::from_binary(oid::VOID, &[0], &ConnContext::default()).unwrap_err();
}

#[test]
fn void_decode_wrong_oid() {
    <()>::from_text(oid::TEXT, b"", &ConnContext::default()).unwrap_err();
    <()>::from_binary(oid::TEXT, b"", &ConnContext::default()).unwrap_err();
    <()>::from_text(oid::INT4, b"", &ConnContext::default()).unwrap_err();
    <()>::from_binary(oid::BYTEA, b"", &ConnContext::default()).unwrap_err();
}

#[test]
fn void_decode_null() {
    <()>::from_null(oid::VOID).unwrap();
    assert_eq!(Option::<()>::from_null(oid::VOID).unwrap(), None);
    assert_eq!(
        Option::<()>::from_text(oid::VOID, b"", &ConnContext::default()).unwrap(),
        Some(())
    );
    assert_eq!(
        Option::<()>::from_binary(oid::VOID, b"", &ConnContext::default()).unwrap(),
        Some(())
    );
    Option::<()>::from_binary(oid::VOID, b"x", &ConnContext::default()).unwrap_err();
}

#[test]
fn void_encode() {
    let mut buf = Vec::new();
    ().encode(oid::VOID, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 0]);
    ().encode(oid::VOID, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn void_encode_wrong_oid() {
    let mut buf = Vec::new();
    ().encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap_err();
    ().encode(oid::TEXT, &mut buf, &ConnContext::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn void_natural_oid() {
    assert_eq!(
        <() as ToWireValue>::natural_oid(&ConnContext::default()),
        Some(oid::VOID)
    );
    assert_eq!(
        <Option<()> as ToWireValue>::natural_oid(&ConnContext::default()),
        Some(oid::VOID)
    );
}
