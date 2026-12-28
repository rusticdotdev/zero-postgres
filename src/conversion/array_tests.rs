use super::*;
use crate::conversion::PgRange;
use crate::reported_parameters::ReportedParameters;
use crate::type_registry::TypeRegistry;
use core::ops::{Bound, Range, RangeFrom, RangeInclusive, RangeTo, RangeToInclusive};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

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
        b"{{1,2},3}",
        b"{{1},2}",
        b"{1,{2,3}}",
        b"{1,{2}}",
        b"{1,{}}",
        b"{{},1}",
        b"{",
        b"{1",
        b"{1,",
        b"{1,}",
        b"{,1}",
        b"{,}",
        b"{1,,2}",
        b"{{1}{2}}",
        b"{{1},}",
        b"{,{1}}",
        b"{{1},,{2}}",
        b"{{},{{}}}",
        b"{{{1}},{2}}",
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

const MOOD: Oid = Oid::new(20084);
const MOOD_ARRAY: Oid = Oid::new(20085);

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
    let mut bytes = words(&[1, 1, MOOD.get() as i32, 3, 1, 3]);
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

const EMAIL: Oid = Oid::new(20090);
const EMAIL_ARRAY: Oid = Oid::new(20091);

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
    let mut expected = words(&[31, 1, 1, EMAIL.get() as i32, 2, 1, 3]);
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
        b"[1:3]={1,2}",
        b"[1:2]={}",
        b"[1:0]={}",
        b"[2:1:2]={1}",
        b"[1:]={1}",
        b"[2:0]={1}",
        b"[-2147483648:2147483647]={1}",
        b"[1:2][1:1]={{1,2}}",
    ] {
        PgArray::<i32>::from_text(oid::INT4_ARRAY, malformed, &ConnContext::default()).unwrap_err();
    }
}

const TEXT_WITH_ESCAPES_UNSUPPORTED: &str =
    "array element with an escaped character is not supported";
const NO_CLOSING_QUOTE: &str = "array element has no closing quote";

fn text_array<'a, T: FromWireValue<'a>>(text: &'a [u8]) -> PgArray<T> {
    PgArray::from_text(oid::TEXT_ARRAY, text, &ConnContext::default()).unwrap()
}

fn assert_malformed<T: core::fmt::Debug>(result: Result<T, ValueDecodeError>, message: &str) {
    assert!(
        matches!(
            &result,
            Err(ValueDecodeError { reason: ConversionReason::Malformed(reason), .. }) if *reason == message
        ),
        "{result:?}"
    );
}

#[test]
fn from_text_unescapes_quoted_elements() {
    for (text, expected) in [
        (&br#"{"a\"b"}"#[..], r#"a"b"#),
        (br#"{"a\\b"}"#, r"a\b"),
        (br#"{"\""}"#, "\""),
        (br#"{"\\"}"#, r"\"),
        (br#"{"\\\\"}"#, r"\\"),
        (br#"{"\\\\\\"}"#, r"\\\"),
        (br#"{"\\\""}"#, r#"\""#),
        (br#"{"\"\\"}"#, r#""\"#),
        (br#"{"\"ab"}"#, r#""ab"#),
        (br#"{"ab\""}"#, r#"ab""#),
        (br#"{"\"ab\""}"#, r#""ab""#),
        (br#"{"ab\\"}"#, r"ab\"),
        (br#"{"\\ab"}"#, r"\ab"),
        (br#"{"a\"b\\c\"d"}"#, r#"a"b\c"d"#),
        (
            br#"{"{\"a\": [1, 2], \"b\": {}}"}"#,
            r#"{"a": [1, 2], "b": {}}"#,
        ),
        (br#"{"\",{},\\"}"#, r#"",{},\"#),
        (br#"{"NULL\""}"#, r#"NULL""#),
    ] {
        assert_eq!(
            text_array::<String>(text),
            PgArray::new(&[1], &[1], vec![expected.to_owned()]).unwrap()
        );
    }
}

#[test]
fn from_text_unescapes_runs_of_any_length() {
    for run_length in 0..100 {
        let run = "x".repeat(run_length);
        let text = format!(r#"{{"{run}\"{run}\\{run}"}}"#);
        assert_eq!(
            text_array::<String>(text.as_bytes()).elements(),
            &[format!(r#"{run}"{run}\{run}"#)]
        );

        let backslashes = format!(r#"{{"{}"}}"#, r"\\".repeat(run_length));
        assert_eq!(
            text_array::<String>(backslashes.as_bytes()).elements(),
            &[r"\".repeat(run_length)]
        );
    }
}

#[test]
fn from_text_unescapes_multi_byte_characters() {
    let text = "{\"\u{d55c}\\\"\u{ae00}\",\"\\\\\u{1f600}\\\\\",\"\u{e9}\\\"\",\u{e9}}";
    assert_eq!(
        text_array::<String>(text.as_bytes()).elements(),
        &["\u{d55c}\"\u{ae00}", "\\\u{1f600}\\", "\u{e9}\"", "\u{e9}"]
    );
}

#[test]
fn from_text_decodes_escaped_elements_among_plain_elements() {
    assert_eq!(
        text_array::<Option<String>>(
            br#"{"a long element with \" in it",plain,"\"","quoted, plain","\\x",NULL,"NULL","","y\\"}"#
        )
        .elements(),
        &[
            Some(r#"a long element with " in it"#.to_owned()),
            Some("plain".to_owned()),
            Some("\"".to_owned()),
            Some("quoted, plain".to_owned()),
            Some(r"\x".to_owned()),
            None,
            Some("NULL".to_owned()),
            Some(String::new()),
            Some(r"y\".to_owned()),
        ]
    );
}

#[test]
fn from_text_unescapes_elements_of_any_dimensions() {
    assert_eq!(
        text_array::<String>(br#"{{"\"",b},{"c,\\","{d}"}}"#),
        PgArray::new(
            &[2, 2],
            &[1, 1],
            vec![
                "\"".to_owned(),
                "b".to_owned(),
                r"c,\".to_owned(),
                "{d}".to_owned()
            ]
        )
        .unwrap()
    );
    assert_eq!(
        text_array::<String>(br#"[0:1][-2:-2]={{"}\""},{"\\{"}}"#),
        PgArray::new(
            &[2, 1],
            &[0, -2],
            vec![r#"}""#.to_owned(), r"\{".to_owned()]
        )
        .unwrap()
    );
}

#[test]
fn from_text_rejects_unterminated_quoted_elements() {
    for text in [
        &br#"{""#[..],
        br#"{"a"#,
        br#"{"a}"#,
        br#"{"\"#,
        br#"{"a\"#,
        br#"{"\\"#,
        br#"{"\\\"#,
        br#"{"\""#,
        br#"{"a\"}"#,
        br#"{"a\"b"#,
        br#"{"a\"b\"#,
        br#"{"a\\b\"}"#,
        br#"{"a\"b","c"#,
        br#"{"a\"b","c\"#,
    ] {
        assert_malformed(
            PgArray::<String>::from_text(oid::TEXT_ARRAY, text, &ConnContext::default()),
            NO_CLOSING_QUOTE,
        );
    }
    assert_malformed(
        PgArray::<String>::from_text(oid::TEXT_ARRAY, br#"{"a\"b""#, &ConnContext::default()),
        "array has no closing }",
    );
}

#[test]
fn from_text_rejects_malformed_text_elements() {
    for text in [
        &b"{a,,b}"[..],
        b"{a,}",
        b"{,a}",
        br#"{"a"b}"#,
        br#"{"a""b"}"#,
        br#"{"a"{b}}"#,
        br#"{a"b"}"#,
        br"{a\b}",
        b"{a{b}",
        b"{a,{b}",
        br#"{{"a"},"b"}"#,
        br#"{"a",{"b"}}"#,
        br#"{{"a"}{"b"}}"#,
    ] {
        PgArray::<String>::from_text(oid::TEXT_ARRAY, text, &ConnContext::default()).unwrap_err();
    }
}

#[test]
fn from_text_unescapes_bytea_elements() {
    let array = PgArray::<Vec<u8>>::from_text(
        oid::BYTEA_ARRAY,
        br#"{"\\x00ff","\\x","a\"b\\\\c\\001"}"#,
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(
        array.elements(),
        &[vec![0x00, 0xff], vec![], b"a\"b\\c\x01".to_vec()]
    );
}

#[test]
fn from_text_borrows_elements_without_escapes_only() {
    let text = br#"{"a b",c}"#;
    let array = text_array::<&str>(text);
    assert_eq!(array.elements(), &["a b", "c"]);
    assert_eq!(array.elements()[0].as_ptr(), text[2..].as_ptr());

    assert_malformed(
        PgArray::<&str>::from_text(oid::TEXT_ARRAY, br#"{"a\"b"}"#, &ConnContext::default()),
        TEXT_WITH_ESCAPES_UNSUPPORTED,
    );
    assert_malformed(
        PgArray::<Option<&str>>::from_text(
            oid::TEXT_ARRAY,
            br#"{a,"a\\b"}"#,
            &ConnContext::default(),
        ),
        TEXT_WITH_ESCAPES_UNSUPPORTED,
    );
    assert_malformed(
        PgArray::<&[u8]>::from_text(oid::BYTEA_ARRAY, br#"{"\\x00"}"#, &ConnContext::default()),
        TEXT_WITH_ESCAPES_UNSUPPORTED,
    );
}

fn unix_time(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

#[test]
fn from_text_unescapes_range_elements() {
    let text = br#"{"[\"2024-01-01 00:00:00+00\",\"2024-01-02 00:00:00+00\")",empty,NULL,"(,\"2024-01-02 00:00:00+00\"]","(,)"}"#;
    let january_1 = unix_time(1_704_067_200);
    let january_2 = unix_time(1_704_153_600);
    let array = PgArray::<Option<PgRange<SystemTime>>>::from_text(
        oid::TSTZRANGE_ARRAY,
        text,
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(
        array.elements(),
        &[
            Some(PgRange::NonEmpty {
                lower: Bound::Included(january_1),
                upper: Bound::Excluded(january_2),
            }),
            Some(PgRange::Empty),
            None,
            Some(PgRange::NonEmpty {
                lower: Bound::Unbounded,
                upper: Bound::Included(january_2),
            }),
            Some(PgRange::full()),
        ]
    );

    let ranges = PgArray::<Range<SystemTime>>::from_text(
        oid::TSTZRANGE_ARRAY,
        br#"{"[\"2024-01-01 00:00:00+00\",\"2024-01-02 00:00:00+00\")"}"#,
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(ranges.elements(), &[january_1..january_2]);

    let ranges_from = PgArray::<RangeFrom<SystemTime>>::from_text(
        oid::TSTZRANGE_ARRAY,
        br#"{"[\"2024-01-01 00:00:00+00\",)"}"#,
        &ConnContext::default(),
    )
    .unwrap();
    assert_eq!(ranges_from.elements().first(), Some(&(january_1..)));
}

const INT4_ARRAY_RANGE: Oid = Oid::new(20092);
const INT4_ARRAY_RANGE_ARRAY: Oid = Oid::new(20093);

#[test]
fn from_text_unescapes_ranges_of_arrays() {
    let registry: TypeRegistry = [
        (
            INT4_ARRAY_RANGE,
            "int4arrayrange",
            PgTypeKind::Range {
                subtype: oid::INT4_ARRAY,
            },
        ),
        (
            INT4_ARRAY_RANGE_ARRAY,
            "_int4arrayrange",
            PgTypeKind::Array {
                element: INT4_ARRAY_RANGE,
            },
        ),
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
    let context = ConnContext::new(Arc::new(registry), ReportedParameters::default());
    let array = PgArray::<PgRange<PgArray<i32>>>::from_text(
        INT4_ARRAY_RANGE_ARRAY,
        br#"{"[\"{1,2}\",\"{3,4}\")"}"#,
        &context,
    )
    .unwrap();
    assert_eq!(
        array.elements(),
        &[PgRange::NonEmpty {
            lower: Bound::Included(PgArray::new(&[2], &[1], vec![1, 2]).unwrap()),
            upper: Bound::Excluded(PgArray::new(&[2], &[1], vec![3, 4]).unwrap()),
        }]
    );
}

fn assert_unescaped_text_decodes_like_text<T>(oid: Oid, text: &[u8])
where
    T: core::fmt::Debug + PartialEq + for<'a> FromWireValue<'a>,
{
    let context = ConnContext::default();
    assert_eq!(
        T::from_unescaped_text(oid, text, &context).unwrap(),
        T::from_text(oid, text, &context).unwrap(),
    );
}

fn assert_unescaped_interval_text_is_unsupported<T>()
where
    T: core::fmt::Debug + for<'a> FromWireValue<'a>,
{
    let err = T::from_unescaped_text(oid::INTERVAL, b"1 day", &ConnContext::default()).unwrap_err();
    assert!(
        matches!(err.reason, ConversionReason::TypeMismatch(_)),
        "{err}"
    );
}

#[test]
fn interval_types_reject_unescaped_text() {
    assert_unescaped_interval_text_is_unsupported::<crate::conversion::Interval>();
    assert_unescaped_interval_text_is_unsupported::<Duration>();
    #[cfg(feature = "with-jiff")]
    assert_unescaped_interval_text_is_unsupported::<jiff::Span>();
    #[cfg(feature = "with-jiff")]
    assert_unescaped_interval_text_is_unsupported::<jiff::SignedDuration>();
    #[cfg(feature = "with-time")]
    assert_unescaped_interval_text_is_unsupported::<time::SignedDuration>();
}

#[test]
fn types_that_do_not_borrow_decode_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<bool>(oid::BOOL, b"t");
    assert_unescaped_text_decodes_like_text::<i8>(oid::CHAR, b"a");
    assert_unescaped_text_decodes_like_text::<i16>(oid::INT2, b"1");
    assert_unescaped_text_decodes_like_text::<i32>(oid::INT4, b"1");
    assert_unescaped_text_decodes_like_text::<i64>(oid::INT8, b"1");
    assert_unescaped_text_decodes_like_text::<u8>(oid::CHAR, b"\\");
    assert_unescaped_text_decodes_like_text::<u16>(oid::INT4, b"1");
    assert_unescaped_text_decodes_like_text::<u32>(oid::OID, b"1");
    assert_unescaped_text_decodes_like_text::<u64>(oid::INT8, b"1");
    assert_unescaped_text_decodes_like_text::<f32>(oid::FLOAT4, b"1.5");
    assert_unescaped_text_decodes_like_text::<f64>(oid::FLOAT8, b"1.5");
    assert_unescaped_text_decodes_like_text::<String>(oid::TEXT, b"a");
    assert_unescaped_text_decodes_like_text::<Vec<u8>>(oid::BYTEA, b"\\x00");
    assert_unescaped_text_decodes_like_text::<(Vec<u8>, u32)>(oid::BIT, b"101");
    assert_unescaped_text_decodes_like_text::<[u8; 6]>(oid::MACADDR, b"08:00:2b:01:02:03");
    assert_unescaped_text_decodes_like_text::<[u8; 8]>(oid::MACADDR8, b"08:00:2b:01:02:03:04:05");
    assert_unescaped_text_decodes_like_text::<(IpAddr, u8)>(oid::INET, b"10.0.0.1/8");
    assert_unescaped_text_decodes_like_text::<SystemTime>(
        oid::TIMESTAMPTZ,
        b"2024-01-01 00:00:00+00",
    );
    assert_unescaped_text_decodes_like_text::<()>(oid::VOID, b"");
    assert_unescaped_text_decodes_like_text::<Option<i32>>(oid::INT4, b"1");
    assert_unescaped_text_decodes_like_text::<PgArray<i32>>(oid::INT4_ARRAY, b"{1,2}");
    assert_unescaped_text_decodes_like_text::<PgRange<i32>>(oid::INT4RANGE, b"[1,2)");
    assert_unescaped_text_decodes_like_text::<Range<i32>>(oid::INT4RANGE, b"[1,2)");
    assert_unescaped_text_decodes_like_text::<RangeInclusive<i32>>(oid::INT4RANGE, b"[1,2]");
    assert_unescaped_text_decodes_like_text::<RangeFrom<i32>>(oid::INT4RANGE, b"[1,)");
    assert_unescaped_text_decodes_like_text::<RangeTo<i32>>(oid::INT4RANGE, b"(,2)");
    assert_unescaped_text_decodes_like_text::<RangeToInclusive<i32>>(oid::INT4RANGE, b"(,2]");
}

#[cfg(feature = "with-jiff")]
#[test]
fn jiff_types_decode_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<jiff::civil::Date>(oid::DATE, b"2024-01-01");
    assert_unescaped_text_decodes_like_text::<jiff::civil::Time>(oid::TIME, b"01:02:03");
    assert_unescaped_text_decodes_like_text::<jiff::civil::DateTime>(
        oid::TIMESTAMP,
        b"2024-01-01 01:02:03",
    );
    assert_unescaped_text_decodes_like_text::<jiff::Timestamp>(
        oid::TIMESTAMPTZ,
        b"2024-01-01 01:02:03+00",
    );
    assert_unescaped_text_decodes_like_text::<jiff::ZonedDateTime>(
        oid::TIMESTAMPTZ,
        b"2024-01-01 01:02:03+00",
    );
}

#[cfg(feature = "with-time")]
#[test]
fn time_types_decode_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<time::Date>(oid::DATE, b"2024-01-01");
    assert_unescaped_text_decodes_like_text::<time::Time>(oid::TIME, b"01:02:03");
    assert_unescaped_text_decodes_like_text::<time::PrimitiveDateTime>(
        oid::TIMESTAMP,
        b"2024-01-01 01:02:03",
    );
    assert_unescaped_text_decodes_like_text::<time::OffsetDateTime>(
        oid::TIMESTAMPTZ,
        b"2024-01-01 01:02:03+00",
    );
}

#[cfg(feature = "with-uuid")]
#[test]
fn uuid_decodes_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<uuid::Uuid>(
        oid::UUID,
        b"67e55044-10b1-426f-9247-bb680e5fe0c8",
    );
}

#[cfg(feature = "with-rust-decimal")]
#[test]
fn rust_decimal_decodes_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<rust_decimal::Decimal>(oid::NUMERIC, b"1.50");
}

#[cfg(feature = "with-bigdecimal")]
#[test]
fn bigdecimal_decodes_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<bigdecimal::BigDecimal>(oid::NUMERIC, b"1.50");
}

#[cfg(feature = "with-fraction")]
#[test]
fn fraction_decodes_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<fraction::Fraction>(oid::NUMERIC, b"1.50");
}

#[cfg(feature = "with-bitvec")]
#[test]
fn bitvec_decodes_unescaped_text() {
    assert_unescaped_text_decodes_like_text::<bitvec::vec::BitVec<u8, bitvec::order::Msb0>>(
        oid::BIT,
        b"101",
    );
}
