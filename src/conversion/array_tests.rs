use super::*;
use crate::conversion::PgRange;
use crate::reported_parameters::ReportedParameters;
use crate::type_registry::TypeRegistry;
use core::ops::{Bound, Range, RangeFrom};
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

const MOOD: Oid = Oid::new(20084);
const MOOD_ARRAY: Oid = Oid::new(20085);

fn mood_context() -> ConnContext {
    let registry: TypeRegistry = [
        (MOOD, "mood", PgTypeKind::Enum),
        (
            MOOD_ARRAY,
            "_mood",
            PgTypeKind::Array {
                element: MOOD,
                delimiter: b',',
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
        (
            EMAIL_ARRAY,
            "_email",
            PgTypeKind::Array {
                element: EMAIL,
                delimiter: b',',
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

// ─── Text Grammar ────────────────────────────────────────────────────────────

const TEXT_ARRAY_WITH_DELIMITER: Oid = Oid::new(20100);
const DELIMITERS: [u8; 3] = *b",;:";
const WHITESPACE: [char; 6] = [' ', '\t', '\n', '\u{b}', '\u{c}', '\r'];

type Elements = Vec<Option<String>>;

fn delimiter_context(delimiter: u8) -> ConnContext {
    let registry: TypeRegistry = [crate::type_registry::PgType {
        oid: TEXT_ARRAY_WITH_DELIMITER,
        schema: "public".into(),
        name: "_text_with_delimiter".into(),
        kind: PgTypeKind::Array {
            element: oid::TEXT,
            delimiter,
        },
        same_wire_format_as: None,
    }]
    .into_iter()
    .collect();
    ConnContext::new(Arc::new(registry), ReportedParameters::default())
}

fn decode<'a, T: FromWireValue<'a>>(
    text: &'a str,
    context: &ConnContext,
) -> Result<PgArray<T>, ValueDecodeError> {
    PgArray::from_borrowed_text(TEXT_ARRAY_WITH_DELIMITER, text.as_bytes(), context)
}

fn server_element_text(element: &Option<String>, delimiter: char) -> String {
    let Some(element) = element else {
        return "NULL".to_owned();
    };
    let needs_quotes = element.is_empty()
        || element.eq_ignore_ascii_case("null")
        || element.contains(['{', '}', '"', '\\', delimiter])
        || element.contains(WHITESPACE);
    if needs_quotes {
        format!("\"{}\"", element.replace('\\', r"\\").replace('"', "\\\""))
    } else {
        element.clone()
    }
}

fn server_sub_array_text(shape: &[usize], elements: &[String], delimiter: &str) -> String {
    match shape {
        [] => elements.concat(),
        [axis_length, inner_shape @ ..] => {
            let items: Vec<String> = elements
                .chunks(elements.len() / axis_length)
                .map(|chunk| server_sub_array_text(inner_shape, chunk, delimiter))
                .collect();
            format!("{{{}}}", items.join(delimiter))
        }
    }
}

fn server_text(array: &PgArray<Option<String>>, delimiter: u8) -> String {
    if array.elements().is_empty() {
        return "{}".to_owned();
    }
    let delimiter = char::from(delimiter);
    let elements: Vec<String> = array
        .elements()
        .iter()
        .map(|element| server_element_text(element, delimiter))
        .collect();
    let items = server_sub_array_text(array.shape(), &elements, &delimiter.to_string());
    if array.start_indices().iter().all(|&start| start == 1) {
        return items;
    }
    let bounds: String = array
        .start_indices()
        .iter()
        .zip(array.shape())
        .map(|(&start, &axis_length)| {
            format!("[{start}:{}]", i64::from(start) + axis_length as i64 - 1)
        })
        .collect();
    format!("{bounds}={items}")
}

fn elements_of_every_form() -> Elements {
    let alphabet = [
        ",", ";", ":", "{", "}", "\"", "\\", " ", "a", "[", "\u{d55c}",
    ];
    let mut elements: Elements = vec![None, Some(String::new())];
    let mut shorter = vec![String::new()];
    for _ in 0..3 {
        shorter = shorter
            .iter()
            .flat_map(|prefix| alphabet.map(|last| format!("{prefix}{last}")))
            .collect();
        elements.extend(shorter.iter().cloned().map(Some));
    }
    for ascii in '\u{1}'..='\u{7f}' {
        elements.extend([
            Some(ascii.to_string()),
            Some(format!("a{ascii}")),
            Some(format!("{ascii}a")),
        ]);
    }
    for length in 0..70 {
        let run = "x".repeat(length);
        elements.extend([
            Some(run.clone()),
            Some(format!("{run} {run}")),
            Some(format!("{run}\"{run}\\{run}")),
            Some("\\".repeat(length)),
        ]);
    }
    for near_null in [
        "NULL", "null", "nULL", "NULl", "nul", "nulls", "xNULL", " NULL", "NULL ", "\"NULL\"",
        "\u{85}", "\u{a0}", "\u{3000}",
    ] {
        elements.push(Some(near_null.to_owned()));
    }
    elements
}

fn shapes(ndim: usize, longest_axis: usize) -> Vec<Vec<usize>> {
    (0..ndim).fold(vec![Vec::new()], |outer_shapes, _| {
        outer_shapes
            .iter()
            .flat_map(|outer| {
                (1..=longest_axis).map(|axis_length| [&outer[..], &[axis_length]].concat())
            })
            .collect()
    })
}

fn array_of_shape(shape: &[usize], start_indices: &[i32]) -> PgArray<Option<String>> {
    let elements = [
        Some("a"),
        None,
        Some("}"),
        Some("b"),
        Some("\""),
        Some(""),
        Some(","),
    ];
    let elements = elements
        .iter()
        .cycle()
        .take(shape.iter().product())
        .map(|element| element.map(str::to_owned))
        .collect();
    PgArray::new(shape, start_indices, elements).unwrap()
}

fn assert_accepts_only_server_text(text: &str, delimiter: u8, context: &ConnContext) {
    match decode::<Option<String>>(text, context) {
        Ok(array) => assert_eq!(server_text(&array, delimiter), text),
        Err(error) => assert!(
            matches!(error.reason, ConversionReason::Malformed(_)),
            "{text}: {error}"
        ),
    }
}

fn for_each_token_sequence(
    text: &mut String,
    tokens: &[&str],
    longest: usize,
    visit: &mut impl FnMut(&str),
) {
    visit(text);
    if longest == 0 {
        return;
    }
    let length = text.len();
    for token in tokens {
        text.push_str(token);
        for_each_token_sequence(text, tokens, longest - 1, visit);
        text.truncate(length);
    }
}

#[test]
fn from_text_reads_every_element_form() {
    let elements = elements_of_every_form();
    for delimiter in DELIMITERS {
        let context = delimiter_context(delimiter);
        let all = PgArray::new(&[elements.len()], &[1], elements.clone()).unwrap();
        assert_eq!(
            decode(&server_text(&all, delimiter), &context).unwrap(),
            all
        );

        for element in &elements {
            let array = PgArray::new(&[1], &[1], vec![element.clone()]).unwrap();
            let text = server_text(&array, delimiter);
            assert_eq!(decode(&text, &context).unwrap(), array, "{text}");

            let borrowed = decode::<Option<&str>>(&text, &context);
            if text.contains('\\') {
                assert!(
                    matches!(
                        borrowed.as_ref().unwrap_err().reason,
                        ConversionReason::TypeMismatch(_)
                    ),
                    "{text}: {borrowed:?}"
                );
            } else {
                let borrowed = borrowed.unwrap().into_elements();
                assert_eq!(borrowed, [element.as_deref()], "{text}");
                if let [Some(value)] = borrowed[..] {
                    assert!(text.as_bytes().as_ptr_range().contains(&value.as_ptr()));
                }
            }
        }
    }
}

#[test]
fn from_text_reads_every_shape_and_bound() {
    for delimiter in DELIMITERS {
        let context = delimiter_context(delimiter);
        let assert_reads = |array: &PgArray<Option<String>>| {
            let text = server_text(array, delimiter);
            assert_eq!(&decode(&text, &context).unwrap(), array, "{text}");
        };
        assert_reads(&PgArray::new(&[], &[], Vec::new()).unwrap());
        for ndim in 1..=MAX_DIMENSIONS {
            for shape in shapes(ndim, 3) {
                assert_reads(&array_of_shape(&shape, &vec![1; ndim]));
            }
            for shape in shapes(ndim, 2) {
                for axis in 0..ndim {
                    for start_index in [i32::MIN, -10, -1, 0, 2, 19, i32::MAX - 1] {
                        let mut start_indices = vec![1; ndim];
                        start_indices[axis] = start_index;
                        assert_reads(&array_of_shape(&shape, &start_indices));
                    }
                }
            }
        }
    }
}

#[test]
fn from_text_rejects_text_the_server_never_sends() {
    for delimiter in *b",;" {
        let context = delimiter_context(delimiter);
        let element_tokens = ["{", "}", ",", ";", "\"", "\\", " ", "a", "NULL", "null"];
        for_each_token_sequence(
            &mut "{".to_owned(),
            &element_tokens,
            5,
            &mut |text: &str| assert_accepts_only_server_text(text, delimiter, &context),
        );
    }

    let context = delimiter_context(b',');
    let bound_tokens = ["0", "1", "2", "-", "+", ":", "]", "[", "=", " "];
    for_each_token_sequence(
        &mut "[".to_owned(),
        &bound_tokens,
        5,
        &mut |bounds: &str| {
            for items in ["]={a}", "]={a,a}", "]={{a,a}}", "{a}"] {
                assert_accepts_only_server_text(&format!("{bounds}{items}"), b',', &context);
            }
        },
    );

    let single_token_edits = element_tokens_and_bound_tokens();
    for text in [
        "",
        "{}",
        r#"{{a,"b c"},{NULL,"\""}}"#,
        r#"{{{a},{"{"}},{{c},{d}}}"#,
        "{{{{{{a}}}}}}",
        "{{{{{{a,b},{c,d}}}}}}",
        r#"[0:1][-3:-2]={{a,b},{"\\","}"}}"#,
        "[-2147483648:-2147483647]={a,b}",
        "[2147483646:2147483647]={a,b}",
        "[2:2][1:1][1:1][1:1][1:1][1:1]={{{{{{a}}}}}}",
    ] {
        assert_accepts_only_server_text(text, b',', &context);
        for position in (0..=text.len()).filter(|&position| text.is_char_boundary(position)) {
            let (before, after) = text.split_at(position);
            assert_accepts_only_server_text(before, b',', &context);
            for token in &single_token_edits {
                assert_accepts_only_server_text(&format!("{before}{token}{after}"), b',', &context);
                if !after.is_empty() {
                    assert_accepts_only_server_text(
                        &format!("{before}{token}{}", &after[1..]),
                        b',',
                        &context,
                    );
                }
            }
            if !after.is_empty() {
                assert_accepts_only_server_text(
                    &format!("{before}{}", &after[1..]),
                    b',',
                    &context,
                );
            }
        }
    }
    for text in [
        "{{{{{{{a}}}}}}}",
        "[2:2][1:1][1:1][1:1][1:1][1:1][1:1]={{{{{{{a}}}}}}}",
        "[-2147483648:2147483647]={a}",
        "[2:99999999999]={a}",
    ] {
        decode::<String>(text, &context).unwrap_err();
    }
}

fn element_tokens_and_bound_tokens() -> Vec<String> {
    [
        "{", "}", "\"", "\\", ",", "a", "NULL", "[", "]", ":", "=", "-", "+", "0", "1", "{a}",
        "{},", "\"\"",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(WHITESPACE.map(String::from))
    .collect()
}

#[test]
fn from_text_reads_arrays_nested_in_elements() {
    let context = ConnContext::new(
        Arc::new(
            [crate::type_registry::PgType {
                oid: TEXT_ARRAY_WITH_DELIMITER,
                schema: "public".into(),
                name: "_text_array_domain".into(),
                kind: PgTypeKind::Array {
                    element: oid::TEXT_ARRAY,
                    delimiter: b',',
                },
                same_wire_format_as: None,
            }]
            .into_iter()
            .collect::<TypeRegistry>(),
        ),
        ReportedParameters::default(),
    );
    let inner_arrays: Vec<PgArray<Option<String>>> = elements_of_every_form()
        .chunks(7)
        .map(|elements| PgArray::new(&[elements.len()], &[1], elements.to_vec()).unwrap())
        .collect();
    let inner_texts = inner_arrays
        .iter()
        .map(|inner| Some(server_text(inner, b',')))
        .collect();
    let outer = PgArray::new(&[inner_arrays.len()], &[1], inner_texts).unwrap();
    assert_eq!(
        decode::<PgArray<Option<String>>>(&server_text(&outer, b','), &context)
            .unwrap()
            .into_elements(),
        inner_arrays
    );
}

#[test]
fn from_text_rejects_null_for_elements_without_null() {
    let error = PgArray::<i32>::from_text(oid::INT4_ARRAY, b"{1,NULL}", &ConnContext::default())
        .unwrap_err();
    assert!(matches!(error.reason, ConversionReason::UnexpectedNull));
}

#[derive(Debug, PartialEq)]
struct Label(String);

impl FromWireValue<'_> for Label {
    fn from_text(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        String::from_text(oid, bytes, context).map(Self)
    }

    fn from_binary(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        String::from_binary(oid, bytes, context).map(Self)
    }
}

#[test]
fn from_text_reads_escaped_elements_as_a_type_with_only_the_required_methods() {
    assert_eq!(
        PgArray::<Label>::from_text(oid::TEXT_ARRAY, br#"{"a\"b",c}"#, &ConnContext::default())
            .unwrap()
            .into_elements(),
        [Label("a\"b".to_owned()), Label("c".to_owned())]
    );
}

#[test]
fn from_text_reads_escaped_bytea_elements() {
    assert_eq!(
        PgArray::<Vec<u8>>::from_text(
            oid::BYTEA_ARRAY,
            br#"{"\\x00ff","\\x","a\"b\\\\c\\001"}"#,
            &ConnContext::default(),
        )
        .unwrap()
        .into_elements(),
        [vec![0x00, 0xff], vec![], b"a\"b\\c\x01".to_vec()]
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
                delimiter: b',',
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
