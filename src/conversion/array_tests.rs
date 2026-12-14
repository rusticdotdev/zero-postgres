use super::*;
use crate::reported_parameters::ReportedParameters;
use crate::type_registry::TypeRegistry;
use std::sync::Arc;

fn encoded<V: ToWireValue>(value: &V, target_oid: Oid) -> Vec<u8> {
    let mut buf = Vec::new();
    value
        .encode(target_oid, &mut buf, &ConnContext::default())
        .unwrap();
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
    assert_eq!(
        PgArray::<i16>::natural_oid(&ConnContext::default()),
        Some(oid::INT2_ARRAY)
    );
    assert_eq!(
        PgArray::<i32>::natural_oid(&ConnContext::default()),
        Some(oid::INT4_ARRAY)
    );
    assert_eq!(
        PgArray::<Option<i64>>::natural_oid(&ConnContext::default()),
        Some(oid::INT8_ARRAY)
    );
    assert_eq!(
        PgArray::<&str>::natural_oid(&ConnContext::default()),
        Some(oid::TEXT_ARRAY)
    );
    assert_eq!(
        PgArray::<Vec<u8>>::natural_oid(&ConnContext::default()),
        Some(oid::BYTEA_ARRAY)
    );
    assert_eq!(
        PgArray::<core::ops::Range<i32>>::natural_oid(&ConnContext::default()),
        Some(oid::INT4RANGE_ARRAY)
    );
    assert_eq!(
        PgArray::<[u8; 6]>::natural_oid(&ConnContext::default()),
        None
    );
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
    array
        .encode(oid::INT2_ARRAY, &mut buf, &ConnContext::default())
        .unwrap_err();
    array
        .encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap_err();
    array
        .encode(oid::BOOL_ARRAY, &mut buf, &ConnContext::default())
        .unwrap_err();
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
        let decoded = PgArray::<Option<i32>>::from_binary(
            oid::INT4_ARRAY,
            &buf[4..],
            &ConnContext::default(),
        )
        .unwrap();
        assert_eq!(decoded, array);
    }

    let text = PgArray::new(&[2], &[1], vec!["a", "bc"]).unwrap();
    let buf = encoded(&text, oid::TEXT_ARRAY);
    let borrowed =
        PgArray::<&str>::from_binary(oid::TEXT_ARRAY, &buf[4..], &ConnContext::default()).unwrap();
    assert_eq!(borrowed, text);
}

#[test]
fn from_binary_rejects_malformed_arrays() {
    let null_element = words(&[1, 1, 23, 1, 1, -1]);
    PgArray::<i32>::from_binary(oid::INT4_ARRAY, &null_element, &ConnContext::default())
        .unwrap_err();

    let valid = words(&[1, 0, 23, 1, 1, 4, 7]);
    PgArray::<i32>::from_binary(oid::INT4_ARRAY, &valid, &ConnContext::default()).unwrap();
    PgArray::<i32>::from_binary(oid::INT4, &valid, &ConnContext::default()).unwrap_err();
    PgArray::<i32>::from_binary(oid::INT8_ARRAY, &valid, &ConnContext::default()).unwrap_err();
    PgArray::<i32>::from_binary(
        oid::INT4_ARRAY,
        &valid[..valid.len() - 1],
        &ConnContext::default(),
    )
    .unwrap_err();

    let mut trailing = valid.clone();
    trailing.push(0);
    PgArray::<i32>::from_binary(oid::INT4_ARRAY, &trailing, &ConnContext::default()).unwrap_err();

    for malformed in [
        words(&[7, 0, 23]),
        words(&[-1, 0, 23]),
        words(&[1, 0, 23, -1, 1]),
        words(&[1, 0, 23, i32::MAX, 1]),
        words(&[2, 0, 23, i32::MAX, 1, i32::MAX, 1]),
        words(&[1, 0, 23, 1, 1, -2]),
        words(&[1, 0, 23, 1, 1, 8, 7]),
    ] {
        PgArray::<i32>::from_binary(oid::INT4_ARRAY, &malformed, &ConnContext::default())
            .unwrap_err();
    }
}

#[test]
fn from_text_decodes_dimensions_and_bounds() {
    let one_dimension =
        PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{1,2,3}", &ConnContext::default()).unwrap();
    assert_eq!(
        one_dimension,
        PgArray::new(&[3], &[1], vec![1, 2, 3]).unwrap()
    );

    let two_dimensions = PgArray::<i32>::from_text(
        oid::INT4_ARRAY,
        b"{{1,2,3},{4,5,6}}",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(
        two_dimensions,
        PgArray::new(&[2, 3], &[1, 1], vec![1, 2, 3, 4, 5, 6]).unwrap()
    );

    let with_bounds = PgArray::<i32>::from_text(
        oid::INT4_ARRAY,
        b"[1:2][-1:1]={{1,2,3},{4,5,6}}",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(
        with_bounds,
        PgArray::new(&[2, 3], &[1, -1], vec![1, 2, 3, 4, 5, 6]).unwrap()
    );

    let three_dimensions = PgArray::<i32>::from_text(
        oid::INT4_ARRAY,
        b"{{{1},{2}},{{3},{4}}}",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(
        three_dimensions,
        PgArray::new(&[2, 2, 1], &[1, 1, 1], vec![1, 2, 3, 4]).unwrap()
    );

    let empty = PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{}", &ConnContext::default()).unwrap();
    assert_eq!(empty, PgArray::new(&[], &[], Vec::new()).unwrap());
}

#[test]
fn from_text_decodes_null_and_quoted_elements() {
    let array =
        PgArray::<Option<i32>>::from_text(oid::INT4_ARRAY, b"{1,NULL,3}", &ConnContext::default())
            .unwrap();
    assert_eq!(array.elements(), &[Some(1), None, Some(3)]);
    PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{1,NULL,3}", &ConnContext::default()).unwrap_err();

    let text = PgArray::<Option<&str>>::from_text(
        oid::TEXT_ARRAY,
        br#"{"a,b",NULL,"NULL","","{x}",c}"#,
        &ConnContext::default(),
    )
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

    PgArray::<&str>::from_text(oid::TEXT_ARRAY, br#"{"x\"y"}"#, &ConnContext::default())
        .unwrap_err();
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
        PgArray::<i32>::from_text(oid::INT4_ARRAY, malformed, &ConnContext::default()).unwrap_err();
    }
    PgArray::<i32>::from_text(oid::INT4, b"{1}", &ConnContext::default()).unwrap_err();
}

const MOOD: Oid = 20084;
const MOOD_ARRAY: Oid = 20085;

fn mood_context() -> ConnContext {
    let registry: TypeRegistry = [
        (MOOD, "mood", PgTypeKind::Enum),
        (MOOD_ARRAY, "_mood", PgTypeKind::Array { element: MOOD }),
    ]
    .into_iter()
    .map(|(oid, name, kind)| crate::type_registry::PgType {
        oid,
        schema: "public".into(),
        name: name.into(),
        kind,
        same_wire_format_as: None,
    })
    .collect();
    ConnContext::new(Arc::new(registry), ReportedParameters::default())
}

fn mood_array_bytes() -> Vec<u8> {
    let mut bytes = words(&[1, 1, MOOD as i32, 3, 1, 3]);
    bytes.extend_from_slice(b"sad");
    bytes.extend_from_slice(&words(&[-1, 5]));
    bytes.extend_from_slice(b"happy");
    bytes
}

#[test]
fn registered_array_of_enum_decodes() {
    let context = mood_context();
    let bytes = mood_array_bytes();
    let array = PgArray::<Option<&str>>::from_binary(MOOD_ARRAY, &bytes, &context).unwrap();
    assert_eq!(array.shape(), &[3]);
    assert_eq!(array.elements(), &[Some("sad"), None, Some("happy")]);

    let from_text = PgArray::<String>::from_text(MOOD_ARRAY, b"{sad,happy}", &context).unwrap();
    assert_eq!(from_text.elements(), &["sad", "happy"]);
}

#[test]
fn registered_array_of_enum_encodes() {
    let context = mood_context();
    let array = PgArray::new(&[3], &[1], vec![Some("sad"), None, Some("happy")]).unwrap();
    let mut buf = Vec::new();
    array.encode(MOOD_ARRAY, &mut buf, &context).unwrap();

    let body = mood_array_bytes();
    let mut expected = words(&[body.len() as i32]);
    expected.extend_from_slice(&body);
    assert_eq!(buf, expected);
}

#[test]
fn unregistered_array_oid_is_rejected() {
    let bytes = mood_array_bytes();
    PgArray::<&str>::from_binary(MOOD_ARRAY, &bytes, &ConnContext::default()).unwrap_err();
    PgArray::<&str>::from_text(MOOD_ARRAY, b"{sad}", &ConnContext::default()).unwrap_err();
    PgArray::<&str>::from_binary(MOOD, &bytes, &mood_context()).unwrap_err();

    let array = PgArray::new(&[1], &[1], vec!["sad"]).unwrap();
    let mut buf = Vec::new();
    array
        .encode(MOOD_ARRAY, &mut buf, &ConnContext::default())
        .unwrap_err();
    assert!(buf.is_empty());
}

#[test]
fn array_without_a_built_in_array_type_has_no_natural_oid() {
    assert_eq!(
        PgArray::<PgArray<i32>>::natural_oid(&ConnContext::default()),
        None
    );
    assert_eq!(PgArray::<()>::natural_oid(&ConnContext::default()), None);
    assert_eq!(
        PgArray::<(Vec<u8>, u32)>::natural_oid(&ConnContext::default()),
        None
    );
}

#[test]
fn registry_entry_that_is_not_an_array_is_rejected() {
    let context = mood_context();
    let array = PgArray::new(&[1], &[1], vec!["sad"]).unwrap();
    let mut buf = Vec::new();
    array.encode(MOOD, &mut buf, &context).unwrap_err();
    assert!(buf.is_empty());
    PgArray::<&str>::from_text(MOOD, b"{sad}", &context).unwrap_err();
}

const EMAIL: Oid = 20090;
const EMAIL_ARRAY: Oid = 20091;

fn email_context() -> ConnContext {
    let registry: TypeRegistry = [
        (EMAIL, "email", PgTypeKind::Domain { base: oid::TEXT }),
        (EMAIL_ARRAY, "_email", PgTypeKind::Array { element: EMAIL }),
    ]
    .into_iter()
    .map(|(oid, name, kind)| crate::type_registry::PgType {
        oid,
        schema: "public".into(),
        name: name.into(),
        kind,
        same_wire_format_as: None,
    })
    .collect();
    ConnContext::new(Arc::new(registry), ReportedParameters::default())
}

#[test]
fn registered_array_of_text_domain_round_trips() {
    let context = email_context();
    let array = PgArray::new(&[2], &[1], vec![Some("a@b"), None]).unwrap();
    let mut buf = Vec::new();
    array.encode(EMAIL_ARRAY, &mut buf, &context).unwrap();
    let mut expected = words(&[31, 1, 1, EMAIL as i32, 2, 1, 3]);
    expected.extend_from_slice(b"a@b");
    expected.extend_from_slice(&words(&[-1]));
    assert_eq!(buf, expected);
    assert_eq!(
        PgArray::<Option<&str>>::from_binary(EMAIL_ARRAY, &buf[4..], &context).unwrap(),
        array
    );
    assert_eq!(
        PgArray::<Option<String>>::from_text(EMAIL_ARRAY, b"{a@b,NULL}", &context)
            .unwrap()
            .into_elements(),
        vec![Some("a@b".to_owned()), None]
    );
    PgArray::<&str>::from_binary(EMAIL_ARRAY, &buf[4..], &ConnContext::default()).unwrap_err();
}

#[test]
fn from_binary_accepts_six_dimensions_and_zero_length_axes() {
    let mut six_dimensions = vec![6, 0, 23];
    six_dimensions.extend([1, 1].repeat(6));
    six_dimensions.extend([4, 7]);
    let array = PgArray::<i32>::from_binary(
        oid::INT4_ARRAY,
        &words(&six_dimensions),
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(array, PgArray::new(&[1; 6], &[1; 6], vec![7]).unwrap());

    let zero_length_axis = PgArray::new(&[2, 0], &[1, 1], Vec::<i32>::new()).unwrap();
    let buf = encoded(&zero_length_axis, oid::INT4_ARRAY);
    assert_eq!(buf, words(&[28, 2, 0, 23, 2, 1, 0, 1]));
    assert_eq!(
        PgArray::<i32>::from_binary(oid::INT4_ARRAY, &buf[4..], &ConnContext::default()).unwrap(),
        zero_length_axis
    );

    PgArray::<i32>::from_binary(
        oid::INT4_ARRAY,
        &words(&[0, 0, 23, 4, 7]),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn from_text_accepts_six_dimensions_and_any_case_null() {
    let array = PgArray::<i32>::from_text(
        oid::INT4_ARRAY,
        b"[0:0][0:0][0:0][0:0][0:0][0:0]={{{{{{7}}}}}}",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(array, PgArray::new(&[1; 6], &[0; 6], vec![7]).unwrap());

    let nulls = PgArray::<Option<i32>>::from_text(
        oid::INT4_ARRAY,
        b"{null,NuLl,1}",
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(nulls.elements(), &[None, None, Some(1)]);
}

#[test]
fn from_text_rejects_malformed_bounds() {
    for malformed in [
        &b"[1:1][1:1][1:1][1:1][1:1][1:1][1:1]={{{{{{{1}}}}}}}"[..],
        b"[1:2={1,2}",
        b"[1]={1}",
        b"[99999999999:99999999999]={1}",
        b"[1:1]",
        b"[1:1]=",
        b"[1:1]x{1}",
    ] {
        PgArray::<i32>::from_text(oid::INT4_ARRAY, malformed, &ConnContext::default()).unwrap_err();
    }
}
