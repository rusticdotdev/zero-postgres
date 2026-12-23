use super::*;
use crate::error::Error;
use crate::protocol::types::{Oid, oid};

fn payload(fields: &[(&str, Oid)]) -> Vec<u8> {
    let mut payload = (fields.len() as u16).to_be_bytes().to_vec();
    for (name, type_oid) in fields {
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(&[0; 7]);
        payload.extend_from_slice(&type_oid.get().to_be_bytes());
        payload.extend_from_slice(&[0; 8]);
    }
    payload
}

fn write(buffer: &mut RowDescriptionBuffer, payload: &[u8]) -> Result<()> {
    buffer.write(|buf| buf.extend_from_slice(payload))
}

fn names_and_oids(buffer: &RowDescriptionBuffer) -> Vec<(String, Oid)> {
    buffer
        .row_description()
        .iter()
        .map(|field| (field.name.to_owned(), field.type_oid()))
        .collect()
}

#[test]
fn fields_stay_valid_after_a_move() {
    let mut buffer = RowDescriptionBuffer::with_capacity(0);
    write(
        &mut buffer,
        &payload(&[("id", oid::INT4), ("name", oid::TEXT)]),
    )
    .unwrap();
    let moved = Box::new(buffer);
    assert_eq!(
        names_and_oids(&moved),
        [("id".to_owned(), oid::INT4), ("name".to_owned(), oid::TEXT)]
    );
}

#[test]
fn write_replaces_the_fields_and_reuses_the_allocations() {
    let mut buffer = RowDescriptionBuffer::with_capacity(0);
    write(
        &mut buffer,
        &payload(&[("id", oid::INT4), ("name", oid::TEXT)]),
    )
    .unwrap();
    let pointers = (buffer.payload.as_ptr(), buffer.fields.as_ptr());

    write(&mut buffer, &payload(&[("total", oid::INT8)])).unwrap();
    assert_eq!(names_and_oids(&buffer), [("total".to_owned(), oid::INT8)]);
    assert_eq!((buffer.payload.as_ptr(), buffer.fields.as_ptr()), pointers);
}

#[test]
fn a_malformed_row_description_leaves_no_fields() {
    let mut buffer = RowDescriptionBuffer::with_capacity(0);
    write(&mut buffer, &payload(&[("id", oid::INT4)])).unwrap();

    let mut truncated = payload(&[("id", oid::INT4), ("name", oid::TEXT)]);
    truncated.pop();
    let error = write(&mut buffer, &truncated).unwrap_err();
    assert!(matches!(error, Error::ProtocolBug(_)), "{error}");
    assert!(buffer.row_description().is_empty());
}

#[test]
fn shrink_to_drops_the_fields() {
    let mut buffer = RowDescriptionBuffer::with_capacity(512);
    write(&mut buffer, &payload(&[("id", oid::INT4)])).unwrap();
    buffer.shrink_to(0);
    assert!(buffer.row_description().is_empty());
    assert_eq!(
        (buffer.payload.capacity(), buffer.fields.capacity()),
        (0, 0)
    );
}
