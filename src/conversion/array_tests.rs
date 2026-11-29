use super::*;

fn encoded<V: ToWireValue>(value: &V, target_oid: Oid) -> Vec<u8> {
    let mut buf = Vec::new();
    value.encode(target_oid, &mut buf).unwrap();
    buf
}

fn words(words: &[i32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

#[test]
fn new_accepts_matching_dimensions() {
    let array = PgArray::new(&[2, 3], &[1, 0], vec![1, 2, 3, 4, 5, 6]).unwrap();
    assert_eq!(array.shape(), &[2, 3]);
    assert_eq!(array.start_indices(), &[1, 0]);
    assert_eq!(array.elements(), &[1, 2, 3, 4, 5, 6]);
    assert_eq!(array.into_elements(), vec![1, 2, 3, 4, 5, 6]);

    let empty = PgArray::<i32>::new(&[], &[], Vec::new()).unwrap();
    assert!(empty.shape().is_empty());
    assert!(empty.start_indices().is_empty());
}

#[test]
fn new_rejects_inconsistent_dimensions() {
    PgArray::new(&[2, 3], &[1, 1], vec![1, 2, 3, 4, 5]).unwrap_err();
    PgArray::new(&[], &[], vec![1]).unwrap_err();
    PgArray::new(&[2], &[1, 1], vec![1, 2]).unwrap_err();
    PgArray::new(&[1; 7], &[1; 7], vec![1]).unwrap_err();
    PgArray::new(&[2], &[i32::MAX], vec![1, 2]).unwrap_err();
    PgArray::new(&[1], &[i32::MAX], vec![1]).unwrap();
    PgArray::new(&[usize::MAX, 2], &[1, 1], vec![1]).unwrap_err();
}

#[test]
fn natural_oid_is_the_array_of_the_element_natural_oid() {
    assert_eq!(PgArray::<i16>::NATURAL_OID, oid::INT2_ARRAY);
    assert_eq!(PgArray::<i32>::NATURAL_OID, oid::INT4_ARRAY);
    assert_eq!(PgArray::<Option<i64>>::NATURAL_OID, oid::INT8_ARRAY);
    assert_eq!(PgArray::<&str>::NATURAL_OID, oid::TEXT_ARRAY);
    assert_eq!(PgArray::<Vec<u8>>::NATURAL_OID, oid::BYTEA_ARRAY);
    assert_eq!(
        PgArray::<core::ops::Range<i32>>::NATURAL_OID,
        oid::INT4RANGE_ARRAY
    );
    assert_eq!(PgArray::<[u8; 6]>::NATURAL_OID, 0);
}

#[test]
fn encode_one_dimension_with_null() {
    let array = PgArray::new(&[3], &[1], vec![Some(1_i32), None, Some(3)]).unwrap();
    let mut expected = words(&[40, 1, 1, 23, 3, 1, 4, 1, -1, 4, 3]);
    assert_eq!(encoded(&array, oid::INT4_ARRAY), expected);

    let without_null = PgArray::new(&[2], &[-2], vec![7_i32, 8]).unwrap();
    expected = words(&[36, 1, 0, 23, 2, -2, 4, 7, 4, 8]);
    assert_eq!(encoded(&without_null, oid::INT4_ARRAY), expected);
}

#[test]
fn encode_two_dimensions_and_empty() {
    let array = PgArray::new(&[2, 3], &[1, 1], vec![1_i32, 2, 3, 4, 5, 6]).unwrap();
    let expected = words(&[76, 2, 0, 23, 2, 1, 3, 1, 4, 1, 4, 2, 4, 3, 4, 4, 4, 5, 4, 6]);
    assert_eq!(encoded(&array, oid::INT4_ARRAY), expected);

    let empty = PgArray::<i32>::new(&[], &[], Vec::new()).unwrap();
    assert_eq!(encoded(&empty, oid::INT4_ARRAY), words(&[12, 0, 0, 23]));
}

#[test]
fn encode_uses_the_element_type_of_the_target() {
    let array = PgArray::new(&[2], &[1], vec![1_i32, 2]).unwrap();
    let mut expected = words(&[20, 1, 0, 21, 2, 1]);
    expected.extend_from_slice(&[0, 0, 0, 2, 0, 1, 0, 0, 0, 2, 0, 2]);
    expected[..4].copy_from_slice(&32_i32.to_be_bytes());
    assert_eq!(encoded(&array, oid::INT2_ARRAY), expected);

    let text = PgArray::new(&[2], &[1], vec!["a", "bc"]).unwrap();
    let mut expected_text = words(&[31, 1, 0, 25, 2, 1]);
    expected_text.extend_from_slice(&[0, 0, 0, 1, b'a', 0, 0, 0, 2, b'b', b'c']);
    assert_eq!(encoded(&text, oid::TEXT_ARRAY), expected_text);
}

#[test]
fn encode_failure_leaves_the_buffer_untouched() {
    let mut buf = vec![9];
    let array = PgArray::new(&[2], &[1], vec![1_i32, 70_000]).unwrap();
    array.encode(oid::INT2_ARRAY, &mut buf).unwrap_err();
    array.encode(oid::INT4, &mut buf).unwrap_err();
    array.encode(oid::BOOL_ARRAY, &mut buf).unwrap_err();
    let numeric = PgArray::new(&[1], &[1], vec![1.5_f64]).unwrap();
    numeric.encode(oid::NUMERIC_ARRAY, &mut buf).unwrap_err();
    assert_eq!(buf, vec![9]);
}

#[test]
fn binary_round_trip() {
    let arrays = [
        PgArray::new(&[3], &[1], vec![Some(1_i32), None, Some(3)]).unwrap(),
        PgArray::new(&[2, 2], &[-1, 5], vec![Some(1), Some(2), Some(3), None]).unwrap(),
        PgArray::new(&[], &[], Vec::new()).unwrap(),
    ];
    for array in arrays {
        let buf = encoded(&array, oid::INT4_ARRAY);
        let decoded = PgArray::<Option<i32>>::from_binary(oid::INT4_ARRAY, &buf[4..]).unwrap();
        assert_eq!(decoded, array);
    }

    let text = PgArray::new(&[2], &[1], vec!["a", "bc"]).unwrap();
    let buf = encoded(&text, oid::TEXT_ARRAY);
    let borrowed = PgArray::<&str>::from_binary(oid::TEXT_ARRAY, &buf[4..]).unwrap();
    assert_eq!(borrowed, text);
}

#[test]
fn from_binary_rejects_malformed_arrays() {
    let null_element = words(&[1, 1, 23, 1, 1, -1]);
    PgArray::<i32>::from_binary(oid::INT4_ARRAY, &null_element).unwrap_err();

    let valid = words(&[1, 0, 23, 1, 1, 4, 7]);
    PgArray::<i32>::from_binary(oid::INT4_ARRAY, &valid).unwrap();
    PgArray::<i32>::from_binary(oid::INT4, &valid).unwrap_err();
    PgArray::<i32>::from_binary(oid::INT8_ARRAY, &valid).unwrap_err();
    PgArray::<i32>::from_binary(oid::INT4_ARRAY, &valid[..valid.len() - 1]).unwrap_err();

    let mut trailing = valid.clone();
    trailing.push(0);
    PgArray::<i32>::from_binary(oid::INT4_ARRAY, &trailing).unwrap_err();

    for malformed in [
        words(&[7, 0, 23]),
        words(&[-1, 0, 23]),
        words(&[1, 0, 23, -1, 1]),
        words(&[1, 0, 23, i32::MAX, 1]),
        words(&[2, 0, 23, i32::MAX, 1, i32::MAX, 1]),
        words(&[1, 0, 23, 1, 1, -2]),
        words(&[1, 0, 23, 1, 1, 8, 7]),
    ] {
        PgArray::<i32>::from_binary(oid::INT4_ARRAY, &malformed).unwrap_err();
    }
}

#[test]
fn from_text_decodes_dimensions_and_bounds() {
    let one_dimension = PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{1,2,3}").unwrap();
    assert_eq!(
        one_dimension,
        PgArray::new(&[3], &[1], vec![1, 2, 3]).unwrap()
    );

    let two_dimensions = PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{{1,2,3},{4,5,6}}").unwrap();
    assert_eq!(
        two_dimensions,
        PgArray::new(&[2, 3], &[1, 1], vec![1, 2, 3, 4, 5, 6]).unwrap()
    );

    let with_bounds =
        PgArray::<i32>::from_text(oid::INT4_ARRAY, b"[1:2][-1:1]={{1,2,3},{4,5,6}}").unwrap();
    assert_eq!(
        with_bounds,
        PgArray::new(&[2, 3], &[1, -1], vec![1, 2, 3, 4, 5, 6]).unwrap()
    );

    let three_dimensions =
        PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{{{1},{2}},{{3},{4}}}").unwrap();
    assert_eq!(
        three_dimensions,
        PgArray::new(&[2, 2, 1], &[1, 1, 1], vec![1, 2, 3, 4]).unwrap()
    );

    let empty = PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{}").unwrap();
    assert_eq!(empty, PgArray::new(&[], &[], Vec::new()).unwrap());
}

#[test]
fn from_text_decodes_null_and_quoted_elements() {
    let array = PgArray::<Option<i32>>::from_text(oid::INT4_ARRAY, b"{1,NULL,3}").unwrap();
    assert_eq!(array.elements(), &[Some(1), None, Some(3)]);
    PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{1,NULL,3}").unwrap_err();

    let text =
        PgArray::<Option<&str>>::from_text(oid::TEXT_ARRAY, br#"{"a,b",NULL,"NULL","","{x}",c}"#)
            .unwrap();
    assert_eq!(
        text.elements(),
        &[
            Some("a,b"),
            None,
            Some("NULL"),
            Some(""),
            Some("{x}"),
            Some("c")
        ]
    );

    PgArray::<&str>::from_text(oid::TEXT_ARRAY, br#"{"x\"y"}"#).unwrap_err();
}

#[test]
fn from_text_rejects_malformed_arrays() {
    for malformed in [
        &b""[..],
        b"1,2",
        b"{1,2",
        b"{1,2}}",
        b"{1,2}x",
        b"{{1,2},{3}}",
        b"[1:2]{1,2}",
        b"[1:2][1:1]={1,2}",
        b"[a:2]={1,2}",
        b"{\"1}",
        b"{{{{{{{1}}}}}}}",
    ] {
        PgArray::<i32>::from_text(oid::INT4_ARRAY, malformed).unwrap_err();
    }
    PgArray::<i32>::from_text(oid::INT4, b"{1}").unwrap_err();
}
