#![allow(dead_code, clippy::panic_in_result_fn, clippy::shadow_unrelated)]

use core::fmt::Debug;
use std::sync::Arc;
use zero_postgres::conversion::{FromWireValue, PgArray, ToParams, ToWireValue};
use zero_postgres::r#macro::PgEnum;
use zero_postgres::protocol::types::{Oid, oid};
use zero_postgres::{
    ConnContext, ConversionReason, ParamsEncodeError, PgType, PgTypeKind, ReportedParameters,
    ValueDecodeError, ValueEncodeError,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const MOOD_OID: Oid = Oid::new(40001);
const MOOD_ARRAY_OID: Oid = Oid::new(40002);
const OTHER_ENUM_OID: Oid = Oid::new(40003);
const OTHER_SCHEMA_MOOD_OID: Oid = Oid::new(40004);
const BASE_MOOD_OID: Oid = Oid::new(40005);
const CASED_OID: Oid = Oid::new(40100);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "mood")]
enum Mood {
    Sad,
    Ok,
    Happy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
enum OrderStatus {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "lowercase")]
enum LowerLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "UPPERCASE")]
enum UpperLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "PascalCase")]
enum PascalLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "camelCase")]
enum CamelLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "snake_case")]
enum SnakeLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "SCREAMING_SNAKE_CASE")]
enum ScreamingSnakeLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "kebab-case")]
enum KebabLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "SCREAMING-KEBAB-CASE")]
enum ScreamingKebabLabels {
    Pending,
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(case = "snake_case")]
enum InferredNameWithCase {
    FirstOne,
    SecondOne,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "keyword_labels")]
#[expect(non_camel_case_types)]
enum RawIdentLabels {
    r#Final,
    r#type,
    r#match,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(case = "snake_case")]
enum r#Struct {
    r#Final,
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "one_label")]
enum Single {
    Only,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "mood", strict = false)]
enum NonStrictMood {
    Sad,
    Happy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "cased", case = "kebab-case", strict = false)]
enum NonStrictKebab {
    InProgress,
    AllDoneV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(strict = false)]
enum NonStrictInferred {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "mood", strict = true)]
enum StrictMood {
    Sad,
    Ok,
    Happy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(name = "split")]
#[pg_enum(case = "kebab-case")]
#[pg_enum(strict = false)]
enum SplitAttributes {
    InProgress,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PgEnum)]
#[pg_enum(case = "snake_case")]
#[repr(u8)]
enum HTTPStatus {
    NotFound = 44,
    IOError = 5,
    A = 1,
}

fn enum_type(oid: Oid, schema: &str, name: &str) -> PgType {
    PgType {
        oid,
        schema: schema.into(),
        name: name.into(),
        kind: PgTypeKind::Enum,
        same_wire_format_as: None,
    }
}

fn context_of(types: impl IntoIterator<Item = PgType>) -> ConnContext {
    ConnContext::new(
        Arc::new(types.into_iter().collect()),
        ReportedParameters::default(),
    )
}

fn enum_context(enums: &[(Oid, &str)]) -> ConnContext {
    context_of(
        enums
            .iter()
            .map(|(oid, name)| enum_type(*oid, "public", name)),
    )
}

fn mood_context() -> ConnContext {
    context_of([
        enum_type(MOOD_OID, "public", "mood"),
        PgType {
            oid: MOOD_ARRAY_OID,
            schema: "public".into(),
            name: "_mood".into(),
            kind: PgTypeKind::Array {
                element: MOOD_OID,
                delimiter: b',',
            },
            same_wire_format_as: None,
        },
        enum_type(OTHER_ENUM_OID, "public", "weather"),
    ])
}

fn length_prefixed(label: &[u8]) -> Vec<u8> {
    let mut bytes = i32::try_from(label.len())
        .unwrap_or(i32::MAX)
        .to_be_bytes()
        .to_vec();
    bytes.extend_from_slice(label);
    bytes
}

fn encoded<T: ToWireValue>(
    value: &T,
    target_oid: Oid,
    context: &ConnContext,
) -> Result<Vec<u8>, ValueEncodeError> {
    let mut buf = Vec::new();
    value.encode(target_oid, &mut buf, context)?;
    Ok(buf)
}

fn natural_oids<P: ToParams>(
    params: &P,
    context: &ConnContext,
) -> Result<Vec<Oid>, ParamsEncodeError> {
    let mut natural_oids = vec![Oid::new(0); params.param_count()];
    params.write_natural_oids(&mut natural_oids, context)?;
    Ok(natural_oids)
}

fn registry_mismatch_description(pg_type_name: &str) -> String {
    format!("the TypeRegistry does not have this oid as PostgreSQL type \"{pg_type_name}\"")
}

fn assert_decode_type_mismatch<T: Debug + for<'a> FromWireValue<'a>>(
    oid: Oid,
    bytes: &[u8],
    context: &ConnContext,
    pg_type_name: &str,
) {
    let expected = registry_mismatch_description(pg_type_name);
    let text = T::from_text(oid, bytes, context);
    assert!(
        matches!(text, Err(ValueDecodeError { oid: error_oid, reason: ConversionReason::TypeMismatch(description), .. }) if error_oid == oid && description == expected),
        "from_text({oid}, {bytes:?}) = {text:?}"
    );
    let binary = T::from_binary(oid, bytes, context);
    assert!(
        matches!(binary, Err(ValueDecodeError { oid: error_oid, reason: ConversionReason::TypeMismatch(description), .. }) if error_oid == oid && description == expected),
        "from_binary({oid}, {bytes:?}) = {binary:?}"
    );
}

fn assert_decode_unknown_label<T: Debug + for<'a> FromWireValue<'a>>(
    oid: Oid,
    bytes: &[u8],
    context: &ConnContext,
) {
    let text = T::from_text(oid, bytes, context);
    assert!(
        matches!(&text, Err(ValueDecodeError { oid: error_oid, reason: ConversionReason::Malformed(message), .. }) if *error_oid == oid && message.starts_with("unknown label")),
        "from_text({oid}, {bytes:?}) = {text:?}"
    );
    let binary = T::from_binary(oid, bytes, context);
    assert!(
        matches!(&binary, Err(ValueDecodeError { oid: error_oid, reason: ConversionReason::Malformed(message), .. }) if *error_oid == oid && message.starts_with("unknown label")),
        "from_binary({oid}, {bytes:?}) = {binary:?}"
    );
}

fn assert_encode_error<T: Debug + ToWireValue>(
    value: &T,
    target_oid: Oid,
    context: &ConnContext,
    pg_type_name: &str,
) {
    let expected = registry_mismatch_description(pg_type_name);
    let mut buf = b"prefix".to_vec();
    let result = value.encode(target_oid, &mut buf, context);
    assert!(
        matches!(result, Err(ValueEncodeError { target_oid: error_oid, reason: ConversionReason::TypeMismatch(description), .. }) if error_oid == target_oid && description == expected),
        "encode({value:?}, {target_oid}) = {result:?}"
    );
    assert_eq!(buf, b"prefix");
}

fn assert_labels<T>(name: &str, labels: &[(T, &[u8])]) -> TestResult
where
    T: Debug + PartialEq + ToWireValue + for<'a> FromWireValue<'a>,
{
    let context = enum_context(&[(CASED_OID, name)]);
    assert_eq!(T::natural_oid(&context), Some(CASED_OID));
    for (variant, label) in labels {
        assert_eq!(
            &encoded(variant, CASED_OID, &context)?,
            &length_prefixed(label)
        );
        assert_eq!(&T::from_text(CASED_OID, label, &context)?, variant);
        assert_eq!(&T::from_binary(CASED_OID, label, &context)?, variant);
    }
    Ok(())
}

#[test]
fn explicit_name_round_trip() -> TestResult {
    let context = mood_context();
    assert_eq!(Mood::natural_oid(&context), Some(MOOD_OID));
    assert_eq!(Mood::from_text(MOOD_OID, b"Happy", &context)?, Mood::Happy);
    assert_eq!(Mood::from_binary(MOOD_OID, b"Sad", &context)?, Mood::Sad);
    assert_eq!(Mood::from_text(MOOD_OID, b"Ok", &context)?, Mood::Ok);
    assert_eq!(
        encoded(&Mood::Happy, MOOD_OID, &context)?,
        b"\x00\x00\x00\x05Happy"
    );
    assert_eq!(
        encoded(&Mood::Ok, MOOD_OID, &context)?,
        b"\x00\x00\x00\x02Ok"
    );
    assert_eq!(
        encoded(&Mood::Sad, MOOD_OID, &context)?,
        b"\x00\x00\x00\x03Sad"
    );
    Ok(())
}

#[test]
fn encode_appends_to_existing_buffer() -> TestResult {
    let context = mood_context();
    let mut buf = b"xy".to_vec();
    Mood::Happy.encode(MOOD_OID, &mut buf, &context)?;
    Mood::Sad.encode(MOOD_OID, &mut buf, &context)?;
    assert_eq!(buf, b"xy\x00\x00\x00\x05Happy\x00\x00\x00\x03Sad");
    Ok(())
}

#[test]
fn inferred_name_is_snake_case_of_ident() -> TestResult {
    let context = enum_context(&[(CASED_OID, "order_status")]);
    assert_eq!(OrderStatus::natural_oid(&context), Some(CASED_OID));
    assert_eq!(
        OrderStatus::from_text(CASED_OID, b"InProgress", &context)?,
        OrderStatus::InProgress
    );
    assert_eq!(
        encoded(&OrderStatus::AllDoneV2, CASED_OID, &context)?,
        length_prefixed(b"AllDoneV2")
    );

    let wrong_cases = enum_context(&[
        (CASED_OID, "OrderStatus"),
        (Oid::new(CASED_OID.get() + 1), "orderstatus"),
    ]);
    assert_eq!(OrderStatus::natural_oid(&wrong_cases), None);
    assert_decode_type_mismatch::<OrderStatus>(CASED_OID, b"Pending", &wrong_cases, "order_status");
    assert_decode_type_mismatch::<OrderStatus>(
        Oid::new(CASED_OID.get() + 1),
        b"Pending",
        &wrong_cases,
        "order_status",
    );
    assert_encode_error(
        &OrderStatus::Pending,
        CASED_OID,
        &wrong_cases,
        "order_status",
    );
    Ok(())
}

#[test]
fn default_case_keeps_variant_ident() -> TestResult {
    assert_labels(
        "order_status",
        &[
            (OrderStatus::Pending, b"Pending".as_slice()),
            (OrderStatus::InProgress, b"InProgress"),
            (OrderStatus::AllDoneV2, b"AllDoneV2"),
        ],
    )?;
    let context = enum_context(&[(CASED_OID, "order_status")]);
    assert_decode_unknown_label::<OrderStatus>(CASED_OID, b"pending", &context);
    assert_decode_unknown_label::<OrderStatus>(CASED_OID, b"in_progress", &context);
    Ok(())
}

#[test]
fn every_case_value() -> TestResult {
    assert_labels(
        "cased",
        &[
            (LowerLabels::Pending, b"pending".as_slice()),
            (LowerLabels::InProgress, b"inprogress"),
            (LowerLabels::AllDoneV2, b"alldonev2"),
        ],
    )?;
    assert_labels(
        "cased",
        &[
            (UpperLabels::Pending, b"PENDING".as_slice()),
            (UpperLabels::InProgress, b"INPROGRESS"),
            (UpperLabels::AllDoneV2, b"ALLDONEV2"),
        ],
    )?;
    assert_labels(
        "cased",
        &[
            (PascalLabels::Pending, b"Pending".as_slice()),
            (PascalLabels::InProgress, b"InProgress"),
            (PascalLabels::AllDoneV2, b"AllDoneV2"),
        ],
    )?;
    assert_labels(
        "cased",
        &[
            (CamelLabels::Pending, b"pending".as_slice()),
            (CamelLabels::InProgress, b"inProgress"),
            (CamelLabels::AllDoneV2, b"allDoneV2"),
        ],
    )?;
    assert_labels(
        "cased",
        &[
            (SnakeLabels::Pending, b"pending".as_slice()),
            (SnakeLabels::InProgress, b"in_progress"),
            (SnakeLabels::AllDoneV2, b"all_done_v2"),
        ],
    )?;
    assert_labels(
        "cased",
        &[
            (ScreamingSnakeLabels::Pending, b"PENDING".as_slice()),
            (ScreamingSnakeLabels::InProgress, b"IN_PROGRESS"),
            (ScreamingSnakeLabels::AllDoneV2, b"ALL_DONE_V2"),
        ],
    )?;
    assert_labels(
        "cased",
        &[
            (KebabLabels::Pending, b"pending".as_slice()),
            (KebabLabels::InProgress, b"in-progress"),
            (KebabLabels::AllDoneV2, b"all-done-v2"),
        ],
    )?;
    assert_labels(
        "cased",
        &[
            (ScreamingKebabLabels::Pending, b"PENDING".as_slice()),
            (ScreamingKebabLabels::InProgress, b"IN-PROGRESS"),
            (ScreamingKebabLabels::AllDoneV2, b"ALL-DONE-V2"),
        ],
    )?;
    Ok(())
}

#[test]
fn case_labels_reject_other_spellings() {
    let context = enum_context(&[(CASED_OID, "cased")]);
    assert_decode_unknown_label::<SnakeLabels>(CASED_OID, b"InProgress", &context);
    assert_decode_unknown_label::<SnakeLabels>(CASED_OID, b"in-progress", &context);
    assert_decode_unknown_label::<SnakeLabels>(CASED_OID, b"IN_PROGRESS", &context);
    assert_decode_unknown_label::<KebabLabels>(CASED_OID, b"in_progress", &context);
    assert_decode_unknown_label::<CamelLabels>(CASED_OID, b"InProgress", &context);
    assert_decode_unknown_label::<UpperLabels>(CASED_OID, b"inprogress", &context);
    assert_decode_unknown_label::<LowerLabels>(CASED_OID, b"INPROGRESS", &context);
}

#[test]
fn name_and_case_in_one_attribute() -> TestResult {
    let context = enum_context(&[(CASED_OID, "cased")]);
    assert_eq!(KebabLabels::natural_oid(&context), Some(CASED_OID));
    assert_eq!(
        KebabLabels::from_binary(CASED_OID, b"all-done-v2", &context)?,
        KebabLabels::AllDoneV2
    );

    assert_labels(
        "inferred_name_with_case",
        &[
            (InferredNameWithCase::FirstOne, b"first_one".as_slice()),
            (InferredNameWithCase::SecondOne, b"second_one"),
        ],
    )
}

#[test]
fn raw_ident_variants_and_enum_name() -> TestResult {
    assert_labels(
        "keyword_labels",
        &[
            (RawIdentLabels::r#Final, b"Final".as_slice()),
            (RawIdentLabels::r#type, b"type"),
            (RawIdentLabels::r#match, b"match"),
        ],
    )?;
    assert_labels(
        "struct",
        &[
            (r#Struct::r#Final, b"final".as_slice()),
            (r#Struct::Plain, b"plain"),
        ],
    )?;
    let context = enum_context(&[(CASED_OID, "keyword_labels")]);
    assert_decode_unknown_label::<RawIdentLabels>(CASED_OID, b"r#type", &context);
    Ok(())
}

#[test]
fn single_variant() -> TestResult {
    assert_labels("one_label", &[(Single::Only, b"Only".as_slice())])?;
    let context = enum_context(&[(CASED_OID, "one_label")]);
    assert_decode_unknown_label::<Single>(CASED_OID, b"", &context);
    Ok(())
}

#[test]
fn unknown_label_is_decode_error() {
    let context = mood_context();
    for label in [
        b"".as_slice(),
        b"happy",
        b"HAPPY",
        b"Happy ",
        b" Happy",
        b"Hap",
        b"Happyy",
        b"Hap\0py",
        b"Happy\0",
        b"\xff\xfe",
        b"\x00\x00\x00\x05Happy",
        b"Sad,Happy",
    ] {
        assert_decode_unknown_label::<Mood>(MOOD_OID, label, &context);
    }
}

#[test]
fn decode_rejects_oid_not_named_like_the_enum() {
    let context = mood_context();
    assert_decode_type_mismatch::<Mood>(OTHER_ENUM_OID, b"Happy", &context, "mood");
    assert_decode_type_mismatch::<Mood>(MOOD_ARRAY_OID, b"Happy", &context, "mood");
    assert_decode_type_mismatch::<Mood>(oid::TEXT, b"Happy", &context, "mood");
    assert_decode_type_mismatch::<Mood>(oid::VARCHAR, b"Happy", &context, "mood");
    assert_decode_type_mismatch::<Mood>(Oid::new(0), b"Happy", &context, "mood");
    assert_decode_type_mismatch::<Mood>(Oid::new(u32::MAX), b"Happy", &context, "mood");
    assert_decode_type_mismatch::<Mood>(
        Oid::new(MOOD_OID.get() + 1000),
        b"Happy",
        &context,
        "mood",
    );

    let empty = ConnContext::default();
    assert_decode_type_mismatch::<Mood>(MOOD_OID, b"Happy", &empty, "mood");
    assert_decode_type_mismatch::<Mood>(oid::TEXT, b"Happy", &empty, "mood");
}

#[test]
fn natural_oid_known_unknown_and_ambiguous() {
    assert_eq!(Mood::natural_oid(&mood_context()), Some(MOOD_OID));
    assert_eq!(Mood::natural_oid(&ConnContext::default()), None);
    assert_eq!(
        Mood::natural_oid(&enum_context(&[(OTHER_ENUM_OID, "weather")])),
        None
    );
    assert_eq!(
        Mood::natural_oid(&enum_context(&[
            (MOOD_OID, "moods"),
            (Oid::new(MOOD_OID.get() + 1), "moo")
        ])),
        None
    );

    let two_schemas = context_of([
        enum_type(MOOD_OID, "public", "mood"),
        enum_type(OTHER_SCHEMA_MOOD_OID, "other", "mood"),
        enum_type(OTHER_ENUM_OID, "public", "weather"),
    ]);
    assert_eq!(Mood::natural_oid(&two_schemas), None);
    assert_eq!(<Option<Mood>>::natural_oid(&two_schemas), None);
    assert_eq!(<Option<Mood>>::natural_oid(&mood_context()), Some(MOOD_OID));
}

#[test]
fn same_name_in_two_schemas_still_decodes_and_encodes_by_oid() -> TestResult {
    let two_schemas = context_of([
        enum_type(MOOD_OID, "public", "mood"),
        enum_type(OTHER_SCHEMA_MOOD_OID, "other", "mood"),
    ]);
    for oid in [MOOD_OID, OTHER_SCHEMA_MOOD_OID] {
        assert_eq!(Mood::from_text(oid, b"Ok", &two_schemas)?, Mood::Ok);
        assert_eq!(
            encoded(&Mood::Ok, oid, &two_schemas)?,
            b"\x00\x00\x00\x02Ok"
        );
    }
    Ok(())
}

#[test]
fn encode_rejects_target_oid_not_named_like_the_enum() {
    let context = mood_context();
    for target_oid in [
        OTHER_ENUM_OID,
        MOOD_ARRAY_OID,
        oid::TEXT,
        oid::VARCHAR,
        oid::INT4,
        Oid::new(0),
        Oid::new(u32::MAX),
    ] {
        assert_encode_error(&Mood::Happy, target_oid, &context, "mood");
        assert_encode_error(&Some(Mood::Happy), target_oid, &context, "mood");
    }
    assert_encode_error(&Mood::Happy, MOOD_OID, &ConnContext::default(), "mood");
}

#[test]
fn option_round_trip() -> TestResult {
    let context = mood_context();
    assert_eq!(
        <Option<Mood>>::from_text(MOOD_OID, b"Sad", &context)?,
        Some(Mood::Sad)
    );
    assert_eq!(
        <Option<Mood>>::from_binary(MOOD_OID, b"Happy", &context)?,
        Some(Mood::Happy)
    );
    assert_eq!(<Option<Mood>>::from_null(MOOD_OID)?, None);
    assert!(matches!(
        Mood::from_null(MOOD_OID),
        Err(ValueDecodeError {
            oid: MOOD_OID,
            reason: ConversionReason::UnexpectedNull,
            ..
        })
    ));
    assert_decode_unknown_label::<Option<Mood>>(MOOD_OID, b"sad", &context);
    assert_decode_type_mismatch::<Option<Mood>>(oid::TEXT, b"Sad", &context, "mood");

    assert_eq!(
        encoded(&Some(Mood::Sad), MOOD_OID, &context)?,
        encoded(&Mood::Sad, MOOD_OID, &context)?
    );
    assert_eq!(
        encoded(&None::<Mood>, MOOD_OID, &context)?,
        b"\xff\xff\xff\xff"
    );
    assert_eq!(
        encoded(&&Mood::Ok, MOOD_OID, &context)?,
        b"\x00\x00\x00\x02Ok"
    );
    Ok(())
}

#[test]
fn params_mixing_enum_and_builtin_types() -> TestResult {
    let context = mood_context();
    let params = (Mood::Happy, Some(Mood::Sad), None::<Mood>, 7_i32, "x");
    assert_eq!(params.param_count(), 5);
    assert_eq!(
        natural_oids(&params, &context)?,
        vec![MOOD_OID, MOOD_OID, MOOD_OID, oid::INT4, oid::TEXT]
    );
    let mut buf = Vec::new();
    params.encode(
        &[MOOD_OID, MOOD_OID, MOOD_OID, oid::INT4, oid::TEXT],
        &mut buf,
        &context,
    )?;
    let mut expected = length_prefixed(b"Happy");
    expected.extend_from_slice(&length_prefixed(b"Sad"));
    expected.extend_from_slice(b"\xff\xff\xff\xff");
    expected.extend_from_slice(&length_prefixed(&7_i32.to_be_bytes()));
    expected.extend_from_slice(&length_prefixed(b"x"));
    assert_eq!(buf, expected);

    let params = (Mood::Happy, 7_i32);
    assert!(matches!(
        natural_oids(&params, &ConnContext::default()),
        Err(ParamsEncodeError::NoNaturalOid { index: 0, .. })
    ));
    let mut buf = Vec::new();
    let result = params.encode(&[oid::TEXT, oid::INT4], &mut buf, &context);
    assert!(
        matches!(
            result,
            Err(ParamsEncodeError::Parameter {
                index: 0,
                source: ValueEncodeError {
                    target_oid: oid::TEXT,
                    reason: ConversionReason::TypeMismatch(_),
                    ..
                }
            })
        ),
        "{result:?}"
    );

    let list = vec![Mood::Sad, Mood::Ok];
    assert_eq!(natural_oids(&list, &context)?, vec![MOOD_OID, MOOD_OID]);
    let mut buf = Vec::new();
    list.encode(&[MOOD_OID, MOOD_OID], &mut buf, &context)?;
    assert_eq!(buf, b"\x00\x00\x00\x03Sad\x00\x00\x00\x02Ok");
    Ok(())
}

#[test]
fn array_of_enum_round_trip() -> TestResult {
    let context = mood_context();
    let array = PgArray::new(&[3], &[1], vec![Mood::Sad, Mood::Happy, Mood::Ok])?;
    let bytes = encoded(&array, MOOD_ARRAY_OID, &context)?;
    let (length, body) = bytes.split_at(4);
    assert_eq!(
        length,
        &i32::try_from(body.len()).unwrap_or(-1).to_be_bytes()
    );
    let decoded = <PgArray<Mood>>::from_binary(MOOD_ARRAY_OID, body, &context)?;
    assert_eq!(decoded.elements(), &[Mood::Sad, Mood::Happy, Mood::Ok]);
    assert_eq!(decoded.shape(), &[3]);

    let with_null = PgArray::new(&[2], &[1], vec![Some(Mood::Ok), None])?;
    let bytes = encoded(&with_null, MOOD_ARRAY_OID, &context)?;
    let decoded = <PgArray<Option<Mood>>>::from_binary(
        MOOD_ARRAY_OID,
        bytes.get(4..).unwrap_or_default(),
        &context,
    )?;
    assert_eq!(decoded.elements(), &[Some(Mood::Ok), None]);

    let wrong_element = context_of([
        enum_type(MOOD_OID, "public", "mood"),
        PgType {
            oid: MOOD_ARRAY_OID,
            schema: "public".into(),
            name: "_weather".into(),
            kind: PgTypeKind::Array {
                element: OTHER_ENUM_OID,
                delimiter: b',',
            },
            same_wire_format_as: None,
        },
        enum_type(OTHER_ENUM_OID, "public", "weather"),
    ]);
    let mut buf = b"prefix".to_vec();
    let result = array.encode(MOOD_ARRAY_OID, &mut buf, &wrong_element);
    assert!(
        matches!(
            result,
            Err(ValueEncodeError {
                target_oid: OTHER_ENUM_OID,
                reason: ConversionReason::TypeMismatch(_),
                ..
            })
        ),
        "{result:?}"
    );
    assert_eq!(buf, b"prefix");

    assert_eq!(<PgArray<Mood>>::natural_oid(&context), None);
    Ok(())
}

#[test]
fn array_of_enum_decodes_text() -> TestResult {
    let context = mood_context();
    let array =
        <PgArray<Option<Mood>>>::from_text(MOOD_ARRAY_OID, b"{Happy,Sad,NULL,Ok}", &context)?;
    assert_eq!(
        array.elements(),
        &[Some(Mood::Happy), Some(Mood::Sad), None, Some(Mood::Ok)]
    );

    let result = <PgArray<Mood>>::from_text(MOOD_ARRAY_OID, br#"{"Ha\"ppy"}"#, &context);
    assert!(
        matches!(&result, Err(ValueDecodeError { oid: MOOD_OID, reason: ConversionReason::Malformed(message), .. }) if message.starts_with("unknown label")),
        "{result:?}"
    );
    Ok(())
}

#[test]
fn non_strict_decodes_any_oid_with_any_registry() -> TestResult {
    let empty = ConnContext::default();
    let mood = mood_context();
    for context in [&empty, &mood] {
        for oid in [
            MOOD_OID,
            OTHER_ENUM_OID,
            MOOD_ARRAY_OID,
            oid::TEXT,
            oid::INT4,
            Oid::new(0),
            Oid::new(u32::MAX),
        ] {
            assert_eq!(
                NonStrictMood::from_text(oid, b"Happy", context)?,
                NonStrictMood::Happy
            );
            assert_eq!(
                NonStrictMood::from_binary(oid, b"Sad", context)?,
                NonStrictMood::Sad
            );
            assert_eq!(
                NonStrictKebab::from_text(oid, b"all-done-v2", context)?,
                NonStrictKebab::AllDoneV2
            );
            assert_eq!(
                NonStrictInferred::from_binary(oid, b"Down", context)?,
                NonStrictInferred::Down
            );
            assert_eq!(
                <Option<NonStrictMood>>::from_text(oid, b"Sad", context)?,
                Some(NonStrictMood::Sad)
            );
        }
    }
    Ok(())
}

#[test]
fn non_strict_unknown_label_is_decode_error() {
    let empty = ConnContext::default();
    let mood = mood_context();
    for context in [&empty, &mood] {
        for label in [
            b"".as_slice(),
            b"happy",
            b"Happy ",
            b"Hap\0py",
            b"\xff",
            b"Ok",
        ] {
            assert_decode_unknown_label::<NonStrictMood>(MOOD_OID, label, context);
            assert_decode_unknown_label::<NonStrictMood>(oid::TEXT, label, context);
        }
        assert_decode_unknown_label::<NonStrictKebab>(oid::TEXT, b"InProgress", context);
        assert_decode_unknown_label::<NonStrictKebab>(oid::TEXT, b"in_progress", context);
    }
}

#[test]
fn non_strict_encodes_to_any_oid() -> TestResult {
    let empty = ConnContext::default();
    let mood = mood_context();
    for context in [&empty, &mood] {
        for target_oid in [
            MOOD_OID,
            OTHER_ENUM_OID,
            oid::TEXT,
            oid::INT4,
            Oid::new(0),
            Oid::new(u32::MAX),
        ] {
            assert_eq!(
                encoded(&NonStrictMood::Happy, target_oid, context)?,
                b"\x00\x00\x00\x05Happy"
            );
            assert_eq!(
                encoded(&NonStrictKebab::InProgress, target_oid, context)?,
                b"\x00\x00\x00\x0bin-progress"
            );
            assert_eq!(
                encoded(&Some(NonStrictInferred::Up), target_oid, context)?,
                b"\x00\x00\x00\x02Up"
            );
            assert_eq!(
                encoded(&None::<NonStrictMood>, target_oid, context)?,
                b"\xff\xff\xff\xff"
            );
        }
    }
    let mut buf = b"xy".to_vec();
    NonStrictMood::Sad.encode(oid::TEXT, &mut buf, &empty)?;
    NonStrictMood::Happy.encode(Oid::new(0), &mut buf, &empty)?;
    assert_eq!(buf, b"xy\x00\x00\x00\x03Sad\x00\x00\x00\x05Happy");
    Ok(())
}

#[test]
fn non_strict_natural_oid_still_uses_registry() -> TestResult {
    let empty = ConnContext::default();
    assert_eq!(NonStrictMood::natural_oid(&empty), None);
    assert_eq!(NonStrictKebab::natural_oid(&empty), None);
    assert_eq!(NonStrictInferred::natural_oid(&empty), None);
    assert!(matches!(
        natural_oids(&(NonStrictMood::Happy,), &empty),
        Err(ParamsEncodeError::NoNaturalOid { index: 0, .. })
    ));

    assert_eq!(NonStrictMood::natural_oid(&mood_context()), Some(MOOD_OID));
    assert_eq!(
        NonStrictKebab::natural_oid(&enum_context(&[(CASED_OID, "cased")])),
        Some(CASED_OID)
    );
    assert_eq!(
        NonStrictInferred::natural_oid(&enum_context(&[(CASED_OID, "non_strict_inferred")])),
        Some(CASED_OID)
    );
    let two_schemas = context_of([
        enum_type(MOOD_OID, "public", "mood"),
        enum_type(OTHER_SCHEMA_MOOD_OID, "other", "mood"),
    ]);
    assert_eq!(NonStrictMood::natural_oid(&two_schemas), None);

    let array = PgArray::new(&[2], &[1], vec![NonStrictMood::Happy, NonStrictMood::Sad])?;
    let context = mood_context();
    let bytes = encoded(&array, MOOD_ARRAY_OID, &context)?;
    let decoded = <PgArray<NonStrictMood>>::from_binary(
        MOOD_ARRAY_OID,
        bytes.get(4..).unwrap_or_default(),
        &context,
    )?;
    assert_eq!(
        decoded.elements(),
        &[NonStrictMood::Happy, NonStrictMood::Sad]
    );
    Ok(())
}

#[test]
fn strict_default_is_unaffected_by_non_strict_sibling_with_same_name() {
    let empty = ConnContext::default();
    assert_decode_type_mismatch::<Mood>(oid::TEXT, b"Happy", &empty, "mood");
    assert_encode_error(&Mood::Happy, oid::TEXT, &empty, "mood");
}

#[test]
fn enum_name_on_non_enum_type_kind() -> TestResult {
    let context = context_of([PgType {
        oid: BASE_MOOD_OID,
        schema: "public".into(),
        name: "mood".into(),
        kind: PgTypeKind::Base,
        same_wire_format_as: None,
    }]);
    assert_eq!(Mood::natural_oid(&context), Some(BASE_MOOD_OID));
    assert_eq!(Mood::from_text(BASE_MOOD_OID, b"Ok", &context)?, Mood::Ok);
    assert_eq!(
        encoded(&Mood::Ok, BASE_MOOD_OID, &context)?,
        b"\x00\x00\x00\x02Ok"
    );
    Ok(())
}

#[test]
fn strict_true_behaves_like_default() -> TestResult {
    let context = mood_context();
    assert_eq!(
        StrictMood::natural_oid(&context),
        Mood::natural_oid(&context)
    );
    assert_eq!(
        StrictMood::from_text(MOOD_OID, b"Happy", &context)?,
        StrictMood::Happy
    );
    assert_eq!(
        StrictMood::from_binary(MOOD_OID, b"Ok", &context)?,
        StrictMood::Ok
    );
    assert_eq!(
        encoded(&StrictMood::Sad, MOOD_OID, &context)?,
        encoded(&Mood::Sad, MOOD_OID, &context)?
    );
    assert_decode_unknown_label::<StrictMood>(MOOD_OID, b"happy", &context);
    let empty = ConnContext::default();
    for oid in [OTHER_ENUM_OID, MOOD_ARRAY_OID, oid::TEXT, Oid::new(0)] {
        assert_decode_type_mismatch::<StrictMood>(oid, b"Happy", &context, "mood");
        assert_encode_error(&StrictMood::Happy, oid, &context, "mood");
        assert_decode_type_mismatch::<StrictMood>(oid, b"Happy", &empty, "mood");
        assert_encode_error(&StrictMood::Happy, oid, &empty, "mood");
    }
    assert_decode_type_mismatch::<StrictMood>(MOOD_OID, b"Happy", &empty, "mood");
    assert_encode_error(&StrictMood::Happy, MOOD_OID, &empty, "mood");
    assert_eq!(StrictMood::natural_oid(&empty), None);
    Ok(())
}

#[test]
fn attributes_split_over_several_pg_enum_attributes() -> TestResult {
    assert_labels(
        "split",
        &[
            (SplitAttributes::InProgress, b"in-progress".as_slice()),
            (SplitAttributes::Done, b"done"),
        ],
    )?;
    let empty = ConnContext::default();
    assert_eq!(
        SplitAttributes::from_binary(oid::TEXT, b"done", &empty)?,
        SplitAttributes::Done
    );
    assert_eq!(
        encoded(&SplitAttributes::InProgress, oid::TEXT, &empty)?,
        length_prefixed(b"in-progress")
    );
    Ok(())
}

#[test]
fn acronyms_split_before_every_uppercase_letter() -> TestResult {
    assert_labels(
        "h_t_t_p_status",
        &[
            (HTTPStatus::NotFound, b"not_found".as_slice()),
            (HTTPStatus::IOError, b"i_o_error"),
            (HTTPStatus::A, b"a"),
        ],
    )?;
    let context = enum_context(&[(CASED_OID, "http_status")]);
    assert_eq!(HTTPStatus::natural_oid(&context), None);
    assert_decode_type_mismatch::<HTTPStatus>(CASED_OID, b"not_found", &context, "h_t_t_p_status");

    let context = enum_context(&[(CASED_OID, "h_t_t_p_status")]);
    assert_decode_unknown_label::<HTTPStatus>(CASED_OID, b"io_error", &context);
    assert_decode_unknown_label::<HTTPStatus>(CASED_OID, b"44", &context);
    assert_decode_unknown_label::<HTTPStatus>(CASED_OID, &[44], &context);
    Ok(())
}
