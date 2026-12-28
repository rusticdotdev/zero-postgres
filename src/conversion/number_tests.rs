use super::*;
use crate::conversion::numeric_util::numeric_to_string;

#[test]
fn i32_text() {
    assert_eq!(
        i32::from_text(oid::INT4, b"12345", &ConnContext::default()).unwrap(),
        12345
    );
    assert_eq!(
        i32::from_text(oid::INT4, b"-12345", &ConnContext::default()).unwrap(),
        -12345
    );
}

#[test]
fn i32_binary() {
    assert_eq!(
        i32::from_binary(oid::INT4, &[0, 0, 0x30, 0x39], &ConnContext::default()).unwrap(),
        12345
    );
}

#[test]
fn f64_text() {
    assert_eq!(
        f64::from_text(oid::FLOAT8, b"3.15", &ConnContext::default()).unwrap(),
        3.15
    );
}

#[test]
fn widening() {
    // i32 can decode INT2
    assert_eq!(
        i32::from_binary(oid::INT2, &[0, 42], &ConnContext::default()).unwrap(),
        42
    );
    // i64 can decode INT4
    assert_eq!(
        i64::from_binary(oid::INT4, &[0, 0, 0, 42], &ConnContext::default()).unwrap(),
        42
    );
    // f64 can decode FLOAT4
    let f32_bytes = 3.15_f32.to_be_bytes();
    assert!(
        (f64::from_binary(oid::FLOAT4, &f32_bytes, &ConnContext::default()).unwrap() - 3.15).abs()
            < 0.001
    );
}

#[test]
fn type_mismatch() {
    // Trying to decode TEXT as i32 should fail
    i32::from_text(oid::TEXT, b"123", &ConnContext::default()).unwrap_err();
}

#[test]
fn i8_encoding() {
    let mut buf = Vec::new();
    42i8.encode(oid::INT2, &mut buf, &ConnContext::default())
        .unwrap();
    // Length prefix (4 bytes) + i16 value (2 bytes)
    assert_eq!(buf.len(), 6);
    assert_eq!(&buf[0..4], &2_i32.to_be_bytes()); // length = 2
    assert_eq!(&buf[4..6], &42_i16.to_be_bytes());
}

#[test]
fn i8_decoding() {
    assert_eq!(
        i8::from_binary(
            oid::INT2,
            &(-128_i16).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        -128
    );
    assert_eq!(
        i8::from_binary(oid::INT4, &127_i32.to_be_bytes(), &ConnContext::default()).unwrap(),
        127
    );
    assert_eq!(
        i8::from_binary(oid::INT8, &42_i64.to_be_bytes(), &ConnContext::default()).unwrap(),
        42
    );
    assert_eq!(
        i8::from_text(oid::INT4, b"-128", &ConnContext::default()).unwrap(),
        -128
    );

    i8::from_binary(oid::INT2, &128_i16.to_be_bytes(), &ConnContext::default()).unwrap_err();
    i8::from_binary(
        oid::INT4,
        &(-129_i32).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    i8::from_binary(oid::INT8, &i64::MAX.to_be_bytes(), &ConnContext::default()).unwrap_err();
    i8::from_text(oid::INT8, b"128", &ConnContext::default()).unwrap_err();
    i8::from_binary(oid::TEXT, &[1], &ConnContext::default()).unwrap_err();
}

#[test]
fn u8_encoding() {
    let mut buf = Vec::new();
    200u8
        .encode(oid::INT2, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf.len(), 6);
    assert_eq!(&buf[0..4], &2_i32.to_be_bytes());
    assert_eq!(&buf[4..6], &200_i16.to_be_bytes());
}

#[test]
fn u16_encoding() {
    let mut buf = Vec::new();
    50000u16
        .encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap();
    // u16 encodes as INT4
    assert_eq!(buf.len(), 8);
    assert_eq!(&buf[0..4], &4_i32.to_be_bytes());
    assert_eq!(&buf[4..8], &50000_i32.to_be_bytes());
}

#[test]
fn u16_overflow_to_int2() {
    // 50000 > i16::MAX, should fail when encoding to INT2
    let result = 50000u16.encode(oid::INT2, &mut Vec::new(), &ConnContext::default());
    assert!(result.is_err());

    // But 1000 should work
    let mut buf = Vec::new();
    1000u16
        .encode(oid::INT2, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..6], &1000_i16.to_be_bytes());
}

#[test]
fn u32_encoding() {
    let mut buf = Vec::new();
    3_000_000_000u32
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap();
    // u32 encodes as INT8
    assert_eq!(buf.len(), 12);
    assert_eq!(&buf[0..4], &8_i32.to_be_bytes());
    assert_eq!(&buf[4..12], &3_000_000_000_i64.to_be_bytes());
}

#[test]
fn u32_overflow_to_int4() {
    // 3 billion > i32::MAX, should fail when encoding to INT4
    let result = 3_000_000_000u32.encode(oid::INT4, &mut Vec::new(), &ConnContext::default());
    assert!(result.is_err());

    // But 1 million should work
    let mut buf = Vec::new();
    1_000_000u32
        .encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..8], &1_000_000_i32.to_be_bytes());
}

#[test]
fn u64_encoding() {
    let mut buf = Vec::new();
    1000u64
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf.len(), 12);
    assert_eq!(&buf[0..4], &8_i32.to_be_bytes());
    assert_eq!(&buf[4..12], &1000_i64.to_be_bytes());
}

#[test]
fn f64_overflow_to_float4() {
    1e300_f64
        .encode(oid::FLOAT4, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();
    (-1e300_f64)
        .encode(oid::FLOAT4, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();

    let mut buf = Vec::new();
    1.5_f64
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..8], &1.5_f32.to_be_bytes());

    buf.clear();
    f64::INFINITY
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..8], &f32::INFINITY.to_be_bytes());

    buf.clear();
    f64::NAN
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert!(f32::from_be_bytes(buf[4..8].try_into().unwrap()).is_nan());
}

#[test]
fn u64_overflow() {
    // u64::MAX > i64::MAX, should fail
    let result = u64::MAX.encode(oid::INT8, &mut Vec::new(), &ConnContext::default());
    assert!(result.is_err());

    // But i64::MAX as u64 should work
    let mut buf = Vec::new();
    (i64::MAX as u64)
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..12], &i64::MAX.to_be_bytes());
}

#[test]
fn i16_narrowing() {
    assert_eq!(
        i16::from_binary(
            oid::INT4,
            &i32::from(i16::MAX).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        i16::MAX
    );
    assert_eq!(
        i16::from_binary(
            oid::INT4,
            &i32::from(i16::MIN).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        i16::MIN
    );
    i16::from_binary(
        oid::INT4,
        &(i32::from(i16::MAX) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    i16::from_binary(
        oid::INT4,
        &(i32::from(i16::MIN) - 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();

    assert_eq!(
        i16::from_binary(
            oid::INT8,
            &i64::from(i16::MAX).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        i16::MAX
    );
    assert_eq!(
        i16::from_binary(
            oid::INT8,
            &i64::from(i16::MIN).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        i16::MIN
    );
    i16::from_binary(
        oid::INT8,
        &(i64::from(i16::MAX) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    i16::from_binary(
        oid::INT8,
        &(i64::from(i16::MIN) - 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    i16::from_binary(oid::INT8, &i64::MAX.to_be_bytes(), &ConnContext::default()).unwrap_err();
    i16::from_binary(oid::INT8, &i64::MIN.to_be_bytes(), &ConnContext::default()).unwrap_err();
}

#[test]
fn i32_narrowing() {
    assert_eq!(
        i32::from_binary(
            oid::INT8,
            &i64::from(i32::MAX).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        i32::MAX
    );
    assert_eq!(
        i32::from_binary(
            oid::INT8,
            &i64::from(i32::MIN).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        i32::MIN
    );
    i32::from_binary(
        oid::INT8,
        &(i64::from(i32::MAX) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    i32::from_binary(
        oid::INT8,
        &(i64::from(i32::MIN) - 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
}

#[test]
fn u8_decoding() {
    assert_eq!(
        u8::from_binary(oid::INT2, &0_i16.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u8::from_binary(oid::INT2, &255_i16.to_be_bytes(), &ConnContext::default()).unwrap(),
        u8::MAX
    );
    u8::from_binary(oid::INT2, &256_i16.to_be_bytes(), &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::INT2, &(-1_i16).to_be_bytes(), &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::INT2, &i16::MIN.to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u8::from_binary(oid::INT4, &0_i32.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u8::from_binary(oid::INT4, &255_i32.to_be_bytes(), &ConnContext::default()).unwrap(),
        u8::MAX
    );
    u8::from_binary(oid::INT4, &256_i32.to_be_bytes(), &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::INT4, &(-1_i32).to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u8::from_binary(oid::INT8, &0_i64.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u8::from_binary(oid::INT8, &255_i64.to_be_bytes(), &ConnContext::default()).unwrap(),
        u8::MAX
    );
    u8::from_binary(oid::INT8, &256_i64.to_be_bytes(), &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::INT8, &(-1_i64).to_be_bytes(), &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::INT8, &i64::MIN.to_be_bytes(), &ConnContext::default()).unwrap_err();
}

#[test]
fn u16_decoding() {
    assert_eq!(
        u16::from_binary(oid::INT2, &0_i16.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u16::from_binary(oid::INT2, &i16::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        i16::MAX.cast_unsigned()
    );
    u16::from_binary(oid::INT2, &(-1_i16).to_be_bytes(), &ConnContext::default()).unwrap_err();
    u16::from_binary(oid::INT2, &i16::MIN.to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u16::from_binary(oid::INT4, &0_i32.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u16::from_binary(
            oid::INT4,
            &i32::from(u16::MAX).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        u16::MAX
    );
    u16::from_binary(
        oid::INT4,
        &(i32::from(u16::MAX) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    u16::from_binary(oid::INT4, &(-1_i32).to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u16::from_binary(oid::INT8, &0_i64.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u16::from_binary(
            oid::INT8,
            &i64::from(u16::MAX).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        u16::MAX
    );
    u16::from_binary(
        oid::INT8,
        &(i64::from(u16::MAX) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    u16::from_binary(oid::INT8, &(-1_i64).to_be_bytes(), &ConnContext::default()).unwrap_err();
}

#[test]
fn u32_decoding() {
    assert_eq!(
        u32::from_binary(oid::INT2, &0_i16.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u32::from_binary(oid::INT2, &i16::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        u32::from(i16::MAX.cast_unsigned())
    );
    u32::from_binary(oid::INT2, &(-1_i16).to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u32::from_binary(oid::INT4, &0_i32.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u32::from_binary(oid::INT4, &i32::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        i32::MAX.cast_unsigned()
    );
    u32::from_binary(oid::INT4, &(-1_i32).to_be_bytes(), &ConnContext::default()).unwrap_err();
    u32::from_binary(oid::INT4, &i32::MIN.to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u32::from_binary(oid::INT8, &0_i64.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u32::from_binary(
            oid::INT8,
            &i64::from(u32::MAX).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        u32::MAX
    );
    u32::from_binary(
        oid::INT8,
        &(i64::from(u32::MAX) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    u32::from_binary(oid::INT8, &(-1_i64).to_be_bytes(), &ConnContext::default()).unwrap_err();
}

#[test]
fn u64_decoding() {
    assert_eq!(
        u64::from_binary(oid::INT2, &0_i16.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u64::from_binary(oid::INT2, &i16::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        u64::from(i16::MAX.cast_unsigned())
    );
    u64::from_binary(oid::INT2, &(-1_i16).to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u64::from_binary(oid::INT4, &0_i32.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u64::from_binary(oid::INT4, &i32::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        u64::from(i32::MAX.cast_unsigned())
    );
    u64::from_binary(oid::INT4, &(-1_i32).to_be_bytes(), &ConnContext::default()).unwrap_err();

    assert_eq!(
        u64::from_binary(oid::INT8, &0_i64.to_be_bytes(), &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u64::from_binary(oid::INT8, &i64::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        i64::MAX.cast_unsigned()
    );
    u64::from_binary(oid::INT8, &(-1_i64).to_be_bytes(), &ConnContext::default()).unwrap_err();
    u64::from_binary(oid::INT8, &i64::MIN.to_be_bytes(), &ConnContext::default()).unwrap_err();
}

#[test]
fn narrowing_text() {
    assert_eq!(
        i16::from_text(oid::INT4, b"-32768", &ConnContext::default()).unwrap(),
        i16::MIN
    );
    i16::from_text(oid::INT4, b"32768", &ConnContext::default()).unwrap_err();
    assert_eq!(
        i32::from_text(oid::INT8, b"2147483647", &ConnContext::default()).unwrap(),
        i32::MAX
    );
    i32::from_text(oid::INT8, b"-2147483649", &ConnContext::default()).unwrap_err();

    assert_eq!(
        u8::from_text(oid::INT2, b"255", &ConnContext::default()).unwrap(),
        u8::MAX
    );
    u8::from_text(oid::INT2, b"256", &ConnContext::default()).unwrap_err();
    u8::from_text(oid::INT2, b"-1", &ConnContext::default()).unwrap_err();

    assert_eq!(
        u16::from_text(oid::INT4, b"65535", &ConnContext::default()).unwrap(),
        u16::MAX
    );
    u16::from_text(oid::INT4, b"65536", &ConnContext::default()).unwrap_err();
    u16::from_text(oid::INT2, b"-1", &ConnContext::default()).unwrap_err();

    assert_eq!(
        u32::from_text(oid::INT8, b"4294967295", &ConnContext::default()).unwrap(),
        u32::MAX
    );
    u32::from_text(oid::INT8, b"4294967296", &ConnContext::default()).unwrap_err();
    u32::from_text(oid::INT4, b"-1", &ConnContext::default()).unwrap_err();

    assert_eq!(
        u64::from_text(oid::INT8, b"9223372036854775807", &ConnContext::default()).unwrap(),
        i64::MAX.cast_unsigned()
    );
    u64::from_text(oid::INT8, b"-1", &ConnContext::default()).unwrap_err();
    u64::from_text(oid::INT8, b"", &ConnContext::default()).unwrap_err();
    u64::from_text(oid::INT8, b"1.5", &ConnContext::default()).unwrap_err();
}

#[test]
fn non_integer_oid() {
    let mut buf = Vec::new();
    i16::from_binary(oid::TEXT, &[0, 1], &ConnContext::default()).unwrap_err();
    i16::from_binary(oid::FLOAT8, &1.0_f64.to_be_bytes(), &ConnContext::default()).unwrap_err();
    i16::from_text(oid::FLOAT8, b"1", &ConnContext::default()).unwrap_err();
    1_i16
        .encode(oid::TEXT, &mut buf, &ConnContext::default())
        .unwrap_err();
    1_i16
        .encode(oid::UUID, &mut buf, &ConnContext::default())
        .unwrap_err();
    1_i64
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap_err();

    u32::from_binary(oid::TEXT, &[0, 0, 0, 1], &ConnContext::default()).unwrap_err();
    u32::from_binary(oid::FLOAT4, &1.0_f32.to_be_bytes(), &ConnContext::default()).unwrap_err();
    u32::from_text(oid::TEXT, b"1", &ConnContext::default()).unwrap_err();
    1_u32
        .encode(oid::TEXT, &mut buf, &ConnContext::default())
        .unwrap_err();
    1_u32
        .encode(oid::NUMERIC, &mut buf, &ConnContext::default())
        .unwrap_err();
    1_u8.encode(oid::BOOL, &mut buf, &ConnContext::default())
        .unwrap_err();
    assert!(buf.is_empty());

    1_u32
        .encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 4, 0, 0, 0, 1]);
}

#[test]
fn integer_to_float_encoding() {
    let mut buf = Vec::new();
    5_i32
        .encode(oid::FLOAT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[0..4], &8_i32.to_be_bytes());
    assert_eq!(&buf[4..12], &5.0_f64.to_be_bytes());

    buf.clear();
    u16::MAX
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[0..4], &4_i32.to_be_bytes());
    assert_eq!(&buf[4..8], &65535.0_f32.to_be_bytes());

    buf.clear();
    (-3_i64)
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..8], &(-3.0_f32).to_be_bytes());

    buf.clear();
    0_u64
        .encode(oid::FLOAT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..12], &0.0_f64.to_be_bytes());

    buf.clear();
    (1_i32 << 24)
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..8], &16777216.0_f32.to_be_bytes());
    ((1_i32 << 24) + 1)
        .encode(oid::FLOAT4, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();
    ((1_u32 << 24) + 1)
        .encode(oid::FLOAT4, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();

    buf.clear();
    (1_i64 << 53)
        .encode(oid::FLOAT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..12], &9007199254740992.0_f64.to_be_bytes());
    ((1_i64 << 53) + 1)
        .encode(oid::FLOAT8, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();
    (-(1_i64 << 53) - 1)
        .encode(oid::FLOAT8, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();

    buf.clear();
    i64::MIN
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..8], &(i64::MIN as f32).to_be_bytes());
    i64::MAX
        .encode(oid::FLOAT8, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();
    u64::MAX
        .encode(oid::FLOAT8, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();
    u64::MAX
        .encode(oid::FLOAT4, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();

    buf.clear();
    (1_u64 << 63)
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..8], &((1_u64 << 63) as f32).to_be_bytes());
}

#[test]
fn float_from_integer() {
    assert_eq!(
        f32::from_binary(oid::INT2, &i16::MIN.to_be_bytes(), &ConnContext::default()).unwrap(),
        -32768.0
    );
    assert_eq!(
        f64::from_binary(oid::INT2, &i16::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        32767.0
    );
    assert_eq!(
        f64::from_binary(oid::INT4, &i32::MIN.to_be_bytes(), &ConnContext::default()).unwrap(),
        -2147483648.0
    );
    assert_eq!(
        f64::from_binary(
            oid::INT8,
            &(1_i64 << 53).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        9007199254740992.0
    );
    assert_eq!(
        f64::from_binary(oid::INT8, &i64::MIN.to_be_bytes(), &ConnContext::default()).unwrap(),
        i64::MIN as f64
    );
    assert_eq!(
        f32::from_binary(
            oid::INT4,
            &(1_i32 << 24).to_be_bytes(),
            &ConnContext::default()
        )
        .unwrap(),
        16777216.0
    );
    assert_eq!(
        f32::from_binary(oid::INT8, &(-5_i64).to_be_bytes(), &ConnContext::default()).unwrap(),
        -5.0
    );

    f32::from_binary(
        oid::INT4,
        &((1_i32 << 24) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    f32::from_binary(oid::INT8, &i64::MAX.to_be_bytes(), &ConnContext::default()).unwrap_err();
    f64::from_binary(
        oid::INT8,
        &((1_i64 << 53) + 1).to_be_bytes(),
        &ConnContext::default(),
    )
    .unwrap_err();
    f64::from_binary(oid::INT8, &i64::MAX.to_be_bytes(), &ConnContext::default()).unwrap_err();
    f64::from_binary(oid::INT4, &[0, 0, 1], &ConnContext::default()).unwrap_err();

    assert_eq!(
        f64::from_text(oid::INT4, b"-42", &ConnContext::default()).unwrap(),
        -42.0
    );
    assert_eq!(
        f32::from_text(oid::INT2, b"7", &ConnContext::default()).unwrap(),
        7.0
    );
    f32::from_text(oid::INT8, b"16777217", &ConnContext::default()).unwrap_err();
    f64::from_text(oid::INT8, b"9007199254740993", &ConnContext::default()).unwrap_err();
    f64::from_text(oid::INT4, b"1.5", &ConnContext::default()).unwrap_err();
}

#[test]
fn invalid_length() {
    i32::from_binary(oid::INT4, &[0, 0, 1], &ConnContext::default()).unwrap_err();
    i32::from_binary(oid::INT4, &[0, 0, 0, 0, 1], &ConnContext::default()).unwrap_err();
    i32::from_binary(oid::INT2, &[0, 0, 0, 1], &ConnContext::default()).unwrap_err();
    i64::from_binary(oid::INT8, &[0, 0, 0, 1], &ConnContext::default()).unwrap_err();
    i16::from_binary(oid::INT2, &[], &ConnContext::default()).unwrap_err();
    u16::from_binary(oid::INT2, &[1], &ConnContext::default()).unwrap_err();
    u32::from_binary(oid::INT4, &[0, 0, 1], &ConnContext::default()).unwrap_err();
    u64::from_binary(oid::INT8, &[0, 0, 0, 0, 0, 0, 1], &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::INT2, &[0, 0, 1], &ConnContext::default()).unwrap_err();
}

#[test]
fn i16_round_trip() {
    let mut buf = Vec::new();
    for target in [oid::INT2, oid::INT4, oid::INT8] {
        for value in [i16::MIN, -1234, 0, 1234, i16::MAX] {
            buf.clear();
            value
                .encode(target, &mut buf, &ConnContext::default())
                .unwrap();
            let len = usize::try_from(i32::from_be_bytes(buf[0..4].try_into().unwrap())).unwrap();
            assert_eq!(buf.len(), 4 + len);
            assert_eq!(
                i16::from_binary(target, &buf[4..], &ConnContext::default()).unwrap(),
                value
            );
        }
    }
}

#[test]
fn u32_round_trip() {
    let mut buf = Vec::new();
    for target in [oid::INT2, oid::INT4, oid::INT8] {
        for value in [0_u32, 1234, u32::from(i16::MAX.cast_unsigned())] {
            buf.clear();
            value
                .encode(target, &mut buf, &ConnContext::default())
                .unwrap();
            let len = usize::try_from(i32::from_be_bytes(buf[0..4].try_into().unwrap())).unwrap();
            assert_eq!(buf.len(), 4 + len);
            assert_eq!(
                u32::from_binary(target, &buf[4..], &ConnContext::default()).unwrap(),
                value
            );
        }
    }
    buf.clear();
    u32::MAX
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(
        u32::from_binary(oid::INT8, &buf[4..], &ConnContext::default()).unwrap(),
        u32::MAX
    );
}

// Helper to build NUMERIC binary representation
fn make_numeric(ndigits: i16, weight: i16, sign: u16, dscale: u16, digits: &[i16]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&ndigits.to_be_bytes());
    buf.extend_from_slice(&weight.to_be_bytes());
    buf.extend_from_slice(&sign.to_be_bytes());
    buf.extend_from_slice(&dscale.to_be_bytes());
    for &d in digits {
        buf.extend_from_slice(&d.to_be_bytes());
    }
    buf
}

#[test]
fn numeric_to_f64_basic() {
    // 123.45
    let bytes = make_numeric(2, 0, 0x0000, 2, &[123, 4500]);
    let result = f64::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(result, 123.45);
}

#[test]
fn numeric_to_f64_negative() {
    // -123.45
    let bytes = make_numeric(2, 0, 0x4000, 2, &[123, 4500]);
    let result = f64::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(result, -123.45);
}

#[test]
fn numeric_to_f64_special() {
    // NaN
    let bytes1 = make_numeric(0, 0, 0xC000, 0, &[]);
    assert!(
        f64::from_binary(oid::NUMERIC, &bytes1, &ConnContext::default())
            .unwrap()
            .is_nan()
    );

    // +Infinity
    let bytes2 = make_numeric(0, 0, 0xD000, 0, &[]);
    assert_eq!(
        f64::from_binary(oid::NUMERIC, &bytes2, &ConnContext::default()).unwrap(),
        f64::INFINITY
    );

    // -Infinity
    let bytes3 = make_numeric(0, 0, 0xF000, 0, &[]);
    assert_eq!(
        f64::from_binary(oid::NUMERIC, &bytes3, &ConnContext::default()).unwrap(),
        f64::NEG_INFINITY
    );
}

#[test]
fn numeric_to_f32_basic() {
    // 123.45
    let bytes = make_numeric(2, 0, 0x0000, 2, &[123, 4500]);
    let result = f32::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap();
    assert_eq!(result, 123.45);
}

#[test]
fn numeric_to_f32_special() {
    // NaN
    let bytes1 = make_numeric(0, 0, 0xC000, 0, &[]);
    assert!(
        f32::from_binary(oid::NUMERIC, &bytes1, &ConnContext::default())
            .unwrap()
            .is_nan()
    );

    // +Infinity
    let bytes2 = make_numeric(0, 0, 0xD000, 0, &[]);
    assert_eq!(
        f32::from_binary(oid::NUMERIC, &bytes2, &ConnContext::default()).unwrap(),
        f32::INFINITY
    );

    // -Infinity
    let bytes3 = make_numeric(0, 0, 0xF000, 0, &[]);
    assert_eq!(
        f32::from_binary(oid::NUMERIC, &bytes3, &ConnContext::default()).unwrap(),
        f32::NEG_INFINITY
    );
}

#[test]
fn numeric_binary_matches_text() {
    let cases: [(i16, u16, &[i16], &str); 6] = [
        (-1, 0x0000, &[7000], "0.7"),
        (-1, 0x4000, &[7000], "-0.7"),
        (-1, 0x0000, &[3], "0.0003"),
        (0, 0x0000, &[4, 3500], "4.35"),
        (5, 0x0000, &[1000], "1e23"),
        (3, 0x0000, &[9007, 1992, 5474, 993], "9007199254740993"),
    ];
    for (weight, sign, digits, text) in cases {
        let bytes = make_numeric(digits.len() as i16, weight, sign, 0, digits);
        assert_eq!(
            f64::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap(),
            text.parse::<f64>().unwrap()
        );
        assert_eq!(
            f32::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap(),
            text.parse::<f32>().unwrap()
        );
    }
}

#[test]
fn numeric_binary_overflow() {
    let bytes = make_numeric(3, 100, 0x0000, 0, &[1, 0, 1]);
    f64::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap_err();
    f32::from_binary(oid::NUMERIC, &bytes, &ConnContext::default()).unwrap_err();
}

#[test]
fn f64_from_text_special() {
    assert!(
        f64::from_text(oid::NUMERIC, b"NaN", &ConnContext::default())
            .unwrap()
            .is_nan()
    );
    assert_eq!(
        f64::from_text(oid::NUMERIC, b"Infinity", &ConnContext::default()).unwrap(),
        f64::INFINITY
    );
    assert_eq!(
        f64::from_text(oid::NUMERIC, b"-Infinity", &ConnContext::default()).unwrap(),
        f64::NEG_INFINITY
    );
}

#[test]
fn f32_from_text_special() {
    assert!(
        f32::from_text(oid::NUMERIC, b"NaN", &ConnContext::default())
            .unwrap()
            .is_nan()
    );
    assert_eq!(
        f32::from_text(oid::NUMERIC, b"Infinity", &ConnContext::default()).unwrap(),
        f32::INFINITY
    );
    assert_eq!(
        f32::from_text(oid::NUMERIC, b"-Infinity", &ConnContext::default()).unwrap(),
        f32::NEG_INFINITY
    );
}

fn char_server_text(byte: u8) -> Vec<u8> {
    match byte {
        0 => Vec::new(),
        0x01..=0x7F => vec![byte],
        _ => format!("\\{:03o}", byte).into_bytes(),
    }
}

#[test]
fn char_binary_decode() {
    assert_eq!(
        i8::from_binary(oid::CHAR, &[0x00], &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        i8::from_binary(oid::CHAR, &[0x41], &ConnContext::default()).unwrap(),
        65
    );
    assert_eq!(
        i8::from_binary(oid::CHAR, &[0x7F], &ConnContext::default()).unwrap(),
        127
    );
    assert_eq!(
        i8::from_binary(oid::CHAR, &[0x80], &ConnContext::default()).unwrap(),
        -128
    );
    assert_eq!(
        i8::from_binary(oid::CHAR, &[0xFF], &ConnContext::default()).unwrap(),
        -1
    );

    assert_eq!(
        u8::from_binary(oid::CHAR, &[0x00], &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u8::from_binary(oid::CHAR, &[0x41], &ConnContext::default()).unwrap(),
        65
    );
    assert_eq!(
        u8::from_binary(oid::CHAR, &[0x7F], &ConnContext::default()).unwrap(),
        127
    );
    assert_eq!(
        u8::from_binary(oid::CHAR, &[0x80], &ConnContext::default()).unwrap(),
        128
    );
    assert_eq!(
        u8::from_binary(oid::CHAR, &[0xFF], &ConnContext::default()).unwrap(),
        255
    );
}

#[test]
fn char_binary_invalid_length() {
    i8::from_binary(oid::CHAR, &[], &ConnContext::default()).unwrap_err();
    i8::from_binary(oid::CHAR, &[0, 1], &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::CHAR, &[], &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::CHAR, &[0, 1], &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::CHAR, &[0, 0, 0, 1], &ConnContext::default()).unwrap_err();
}

#[test]
fn char_text_decode() {
    assert_eq!(
        i8::from_text(oid::CHAR, b"", &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        i8::from_text(oid::CHAR, b"A", &ConnContext::default()).unwrap(),
        65
    );
    assert_eq!(
        i8::from_text(oid::CHAR, b"\x7F", &ConnContext::default()).unwrap(),
        127
    );
    assert_eq!(
        i8::from_text(oid::CHAR, b"\\200", &ConnContext::default()).unwrap(),
        -128
    );
    assert_eq!(
        i8::from_text(oid::CHAR, b"\\377", &ConnContext::default()).unwrap(),
        -1
    );

    assert_eq!(
        u8::from_text(oid::CHAR, b"", &ConnContext::default()).unwrap(),
        0
    );
    assert_eq!(
        u8::from_text(oid::CHAR, b"A", &ConnContext::default()).unwrap(),
        65
    );
    assert_eq!(
        u8::from_text(oid::CHAR, b"\\", &ConnContext::default()).unwrap(),
        b'\\'
    );
    assert_eq!(
        u8::from_text(oid::CHAR, b"6", &ConnContext::default()).unwrap(),
        b'6'
    );
    assert_eq!(
        u8::from_text(oid::CHAR, b"\\200", &ConnContext::default()).unwrap(),
        128
    );
    assert_eq!(
        u8::from_text(oid::CHAR, b"\\377", &ConnContext::default()).unwrap(),
        255
    );
}

#[test]
fn char_text_decode_malformed() {
    for bytes in [
        &b"AB"[..],
        b"65",
        b"\\400",
        b"\\777",
        b"\\800",
        b"\\899",
        b"\\280",
        b"\\208",
        b"\\20",
        b"\\3777",
        b"\\x41",
        b"200",
        b"\\\\",
    ] {
        assert!(
            i8::from_text(oid::CHAR, bytes, &ConnContext::default()).is_err(),
            "i8 accepted {:?}",
            bytes
        );
        assert!(
            u8::from_text(oid::CHAR, bytes, &ConnContext::default()).is_err(),
            "u8 accepted {:?}",
            bytes
        );
    }
}

#[test]
fn char_text_decode_rejects_forms_charout_never_produces() {
    let accepted: Vec<_> = [&b"\x00"[..], b"\x80", b"\xFF", b"\\000", b"\\101", b"\\177"]
        .into_iter()
        .filter_map(|bytes| {
            let unsigned = u8::from_text(oid::CHAR, bytes, &ConnContext::default()).ok()?;
            Some((
                bytes,
                unsigned,
                i8::from_text(oid::CHAR, bytes, &ConnContext::default()).ok(),
            ))
        })
        .collect();
    assert_eq!(accepted, []);
}

#[test]
fn char_encode() {
    let mut buf = Vec::new();
    65i8.encode(oid::CHAR, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 1, 0x41]);

    buf.clear();
    (-1i8)
        .encode(oid::CHAR, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 1, 0xFF]);

    buf.clear();
    i8::MIN
        .encode(oid::CHAR, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 1, 0x80]);

    buf.clear();
    0i8.encode(oid::CHAR, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 1, 0x00]);

    buf.clear();
    255u8
        .encode(oid::CHAR, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 1, 0xFF]);

    buf.clear();
    128u8
        .encode(oid::CHAR, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 1, 0x80]);

    buf.clear();
    0u8.encode(oid::CHAR, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 1, 0x00]);

    let mut appended = vec![0xAA];
    7u8.encode(oid::CHAR, &mut appended, &ConnContext::default())
        .unwrap();
    7i8.encode(oid::CHAR, &mut appended, &ConnContext::default())
        .unwrap();
    assert_eq!(appended, [0xAA, 0, 0, 0, 1, 7, 0, 0, 0, 1, 7]);
}

#[test]
fn char_round_trip_all_bytes() {
    for byte in 0..=u8::MAX {
        let mut buf = Vec::new();
        byte.encode(oid::CHAR, &mut buf, &ConnContext::default())
            .unwrap();
        assert_eq!(buf, [0, 0, 0, 1, byte]);
        assert_eq!(
            u8::from_binary(oid::CHAR, &buf[4..], &ConnContext::default()).unwrap(),
            byte
        );
        assert_eq!(
            u8::from_text(oid::CHAR, &char_server_text(byte), &ConnContext::default()).unwrap(),
            byte,
            "u8 text {:?}",
            char_server_text(byte)
        );

        let signed = byte as i8;
        let mut signed_buf = Vec::new();
        signed
            .encode(oid::CHAR, &mut signed_buf, &ConnContext::default())
            .unwrap();
        assert_eq!(signed_buf, [0, 0, 0, 1, byte]);
        assert_eq!(
            i8::from_binary(oid::CHAR, &signed_buf[4..], &ConnContext::default()).unwrap(),
            signed
        );
        assert_eq!(
            i8::from_text(oid::CHAR, &char_server_text(byte), &ConnContext::default()).unwrap(),
            signed,
            "i8 text {:?}",
            char_server_text(byte)
        );
    }
}

#[test]
fn char_natural_oid_unchanged() {
    assert_eq!(
        <i8 as ToWireValue>::natural_oid(&ConnContext::default()),
        Some(oid::INT2)
    );
    assert_eq!(
        <u8 as ToWireValue>::natural_oid(&ConnContext::default()),
        Some(oid::INT2)
    );
}

#[test]
fn char_does_not_change_integer_paths() {
    assert_eq!(
        i8::from_text(oid::INT2, b"65", &ConnContext::default()).unwrap(),
        65
    );
    assert_eq!(
        u8::from_text(oid::INT2, b"65", &ConnContext::default()).unwrap(),
        65
    );
    i8::from_text(oid::INT2, b"A", &ConnContext::default()).unwrap_err();
    u8::from_text(oid::INT4, b"", &ConnContext::default()).unwrap_err();
    i8::from_binary(oid::INT2, &[0x41], &ConnContext::default()).unwrap_err();
    assert_eq!(
        u8::from_binary(oid::INT2, &[0, 0xFF], &ConnContext::default()).unwrap(),
        255
    );
    u8::from_binary(oid::INT2, &[0xFF, 0xFF], &ConnContext::default()).unwrap_err();
    assert_eq!(
        i8::from_binary(oid::INT2, &[0xFF, 0xFF], &ConnContext::default()).unwrap(),
        -1
    );

    let mut buf = Vec::new();
    (-1i8)
        .encode(oid::INT2, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 2, 0xFF, 0xFF]);
    buf.clear();
    255u8
        .encode(oid::INT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(buf, [0, 0, 0, 4, 0, 0, 0, 0xFF]);
    buf.clear();
    (-1i8)
        .encode(oid::INT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(
        buf,
        [0, 0, 0, 8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
    );
    buf.clear();
    255u8
        .encode(oid::FLOAT4, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..], &255_f32.to_be_bytes());
    buf.clear();
    (-128i8)
        .encode(oid::FLOAT8, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[4..], &(-128_f64).to_be_bytes());

    i8::from_text(oid::BPCHAR, b"A", &ConnContext::default()).unwrap_err();
    u8::from_binary(oid::BPCHAR, &[0x41], &ConnContext::default()).unwrap_err();
    65u8.encode(oid::BPCHAR, &mut Vec::new(), &ConnContext::default())
        .unwrap_err();
}

#[test]
fn char_rejected_by_other_numeric_context() {
    fn assert_rejects_char<T>(value: T, name: &str)
    where
        T: for<'a> FromWireValue<'a> + ToWireValue + std::fmt::Debug,
    {
        let mut buf = Vec::new();
        assert!(
            value
                .encode(oid::CHAR, &mut buf, &ConnContext::default())
                .is_err(),
            "{} encode",
            name
        );
        assert!(buf.is_empty(), "{} wrote {:?}", name, buf);
        for bytes in [&b""[..], b"A", b"\\377", b"1"] {
            assert!(
                T::from_text(oid::CHAR, bytes, &ConnContext::default()).is_err(),
                "{} text {:?}",
                name,
                bytes
            );
        }
        for bytes in [&[][..], &[0x41][..], &[0, 0x41][..]] {
            assert!(
                T::from_binary(oid::CHAR, bytes, &ConnContext::default()).is_err(),
                "{} binary {:?}",
                name,
                bytes
            );
        }
    }

    assert_rejects_char(1i16, "i16");
    assert_rejects_char(1i32, "i32");
    assert_rejects_char(1i64, "i64");
    assert_rejects_char(1u16, "u16");
    assert_rejects_char(1u32, "u32");
    assert_rejects_char(1u64, "u64");
    assert_rejects_char(1f32, "f32");
    assert_rejects_char(1f64, "f64");
}

#[test]
fn i64_money_binary() {
    assert_eq!(
        i64::from_binary(oid::MONEY, &1234_i64.to_be_bytes(), &ConnContext::default()).unwrap(),
        1234
    );
    assert_eq!(
        i64::from_binary(oid::MONEY, &(-1_i64).to_be_bytes(), &ConnContext::default()).unwrap(),
        -1
    );
    i64::from_binary(oid::MONEY, &[0, 0, 4, 0xD2], &ConnContext::default()).unwrap_err();
}

#[test]
fn i64_money_encoding() {
    let mut buf = Vec::new();
    (-1234_i64)
        .encode(oid::MONEY, &mut buf, &ConnContext::default())
        .unwrap();
    assert_eq!(&buf[0..4], &8_i32.to_be_bytes());
    assert_eq!(&buf[4..12], &(-1234_i64).to_be_bytes());
}

#[test]
fn i64_money_text_is_rejected() {
    i64::from_text(oid::MONEY, b"$12.34", &ConnContext::default()).unwrap_err();
    i64::from_text(oid::MONEY, b"1234", &ConnContext::default()).unwrap_err();
}

#[test]
fn money_rejects_other_integers() {
    i32::from_binary(oid::MONEY, &1234_i64.to_be_bytes(), &ConnContext::default()).unwrap_err();
    u64::from_binary(oid::MONEY, &1234_i64.to_be_bytes(), &ConnContext::default()).unwrap_err();
    let mut buf = Vec::new();
    1234_i32
        .encode(oid::MONEY, &mut buf, &ConnContext::default())
        .unwrap_err();
}

const REG_OIDS: [Oid; 12] = [
    oid::REGPROC,
    oid::REGPROCEDURE,
    oid::REGOPER,
    oid::REGOPERATOR,
    oid::REGCLASS,
    oid::REGTYPE,
    oid::REGROLE,
    oid::REGNAMESPACE,
    oid::REGCONFIG,
    oid::REGDICTIONARY,
    oid::REGCOLLATION,
    oid::REGDATABASE,
];

#[test]
fn u32_oid_binary_and_text() {
    assert_eq!(
        u32::from_binary(oid::OID, &u32::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
        u32::MAX
    );
    assert_eq!(
        u32::from_text(oid::OID, b"4294967295", &ConnContext::default()).unwrap(),
        u32::MAX
    );
    u32::from_binary(oid::OID, &[0, 0, 1], &ConnContext::default()).unwrap_err();
    u32::from_text(oid::OID, b"-1", &ConnContext::default()).unwrap_err();
}

#[test]
fn u32_reg_binary() {
    for reg_oid in REG_OIDS {
        assert_eq!(
            u32::from_binary(reg_oid, &u32::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
            u32::MAX
        );
        u32::from_binary(reg_oid, &1_u64.to_be_bytes(), &ConnContext::default()).unwrap_err();
    }
}

#[test]
fn u32_reg_text_is_rejected() {
    for reg_oid in REG_OIDS {
        u32::from_text(reg_oid, b"users", &ConnContext::default()).unwrap_err();
        u32::from_text(reg_oid, b"16384", &ConnContext::default()).unwrap_err();
    }
}

#[test]
fn u32_oid_and_reg_encoding() {
    for target_oid in REG_OIDS.into_iter().chain([oid::OID]) {
        let mut buf = Vec::new();
        u32::MAX
            .encode(target_oid, &mut buf, &ConnContext::default())
            .unwrap();
        assert_eq!(&buf[0..4], &4_i32.to_be_bytes());
        assert_eq!(&buf[4..8], &u32::MAX.to_be_bytes());
    }
}

#[test]
fn oid_and_reg_reject_other_integers() {
    for target_oid in REG_OIDS.into_iter().chain([oid::OID]) {
        i32::from_binary(target_oid, &1_u32.to_be_bytes(), &ConnContext::default()).unwrap_err();
        u64::from_binary(target_oid, &1_u32.to_be_bytes(), &ConnContext::default()).unwrap_err();
        let mut buf = Vec::new();
        1_i64
            .encode(target_oid, &mut buf, &ConnContext::default())
            .unwrap_err();
    }
}

#[test]
fn u32_xid_and_cid() {
    for target_oid in [oid::XID, oid::CID] {
        assert_eq!(
            u32::from_binary(target_oid, &u32::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
            u32::MAX
        );
        assert_eq!(
            u32::from_text(target_oid, b"4294967295", &ConnContext::default()).unwrap(),
            u32::MAX
        );
        u32::from_binary(target_oid, &1_u64.to_be_bytes(), &ConnContext::default()).unwrap_err();
        i32::from_binary(target_oid, &1_u32.to_be_bytes(), &ConnContext::default()).unwrap_err();
        u64::from_binary(target_oid, &1_u32.to_be_bytes(), &ConnContext::default()).unwrap_err();

        let mut buf = Vec::new();
        u32::MAX
            .encode(target_oid, &mut buf, &ConnContext::default())
            .unwrap();
        assert_eq!(&buf[0..4], &4_i32.to_be_bytes());
        assert_eq!(&buf[4..8], &u32::MAX.to_be_bytes());
    }
}

#[test]
fn u64_xid8_oid8_and_pg_lsn() {
    for target_oid in [oid::XID8, oid::OID8, oid::PG_LSN] {
        assert_eq!(
            u64::from_binary(target_oid, &u64::MAX.to_be_bytes(), &ConnContext::default()).unwrap(),
            u64::MAX
        );
        u64::from_binary(target_oid, &1_u32.to_be_bytes(), &ConnContext::default()).unwrap_err();
        i64::from_binary(target_oid, &1_u64.to_be_bytes(), &ConnContext::default()).unwrap_err();
        u32::from_binary(target_oid, &1_u64.to_be_bytes(), &ConnContext::default()).unwrap_err();

        let mut buf = Vec::new();
        u64::MAX
            .encode(target_oid, &mut buf, &ConnContext::default())
            .unwrap();
        assert_eq!(&buf[0..4], &8_i32.to_be_bytes());
        assert_eq!(&buf[4..12], &u64::MAX.to_be_bytes());
    }
    for target_oid in [oid::XID8, oid::OID8] {
        assert_eq!(
            u64::from_text(target_oid, b"18446744073709551615", &ConnContext::default()).unwrap(),
            u64::MAX
        );
    }
    u64::from_text(oid::PG_LSN, b"16/B374D848", &ConnContext::default()).unwrap_err();
    u64::from_text(oid::PG_LSN, b"16", &ConnContext::default()).unwrap_err();
}

fn encoded<T: ToWireValue>(value: T, target_oid: Oid) -> Result<Vec<u8>, ValueEncodeError> {
    let mut buf = Vec::new();
    value.encode(target_oid, &mut buf, &ConnContext::default())?;
    Ok(buf)
}

#[test]
fn natural_oids() {
    let context = ConnContext::default();
    assert_eq!(<i16 as ToWireValue>::natural_oid(&context), Some(oid::INT2));
    assert_eq!(<i32 as ToWireValue>::natural_oid(&context), Some(oid::INT4));
    assert_eq!(<i64 as ToWireValue>::natural_oid(&context), Some(oid::INT8));
    assert_eq!(<u16 as ToWireValue>::natural_oid(&context), Some(oid::INT4));
    assert_eq!(<u32 as ToWireValue>::natural_oid(&context), Some(oid::INT8));
    assert_eq!(<u64 as ToWireValue>::natural_oid(&context), Some(oid::INT8));
    assert_eq!(
        <f32 as ToWireValue>::natural_oid(&context),
        Some(oid::FLOAT4)
    );
    assert_eq!(
        <f64 as ToWireValue>::natural_oid(&context),
        Some(oid::FLOAT8)
    );
}

#[test]
fn integer_text_boundaries() {
    let context = ConnContext::default();
    assert_eq!(
        i16::from_text(oid::INT2, b"32767", &context).unwrap(),
        i16::MAX
    );
    assert_eq!(
        i16::from_text(oid::INT2, b"-32768", &context).unwrap(),
        i16::MIN
    );
    i16::from_text(oid::INT2, b"32768", &context).unwrap_err();
    i16::from_text(oid::INT2, b"-32769", &context).unwrap_err();
    assert_eq!(
        i32::from_text(oid::INT4, b"-2147483648", &context).unwrap(),
        i32::MIN
    );
    i32::from_text(oid::INT4, b"2147483648", &context).unwrap_err();
    assert_eq!(
        i64::from_text(oid::INT8, b"9223372036854775807", &context).unwrap(),
        i64::MAX
    );
    assert_eq!(
        i64::from_text(oid::INT8, b"-9223372036854775808", &context).unwrap(),
        i64::MIN
    );
    i64::from_text(oid::INT8, b"9223372036854775808", &context).unwrap_err();
    i64::from_text(oid::INT8, b"-9223372036854775809", &context).unwrap_err();
    assert_eq!(
        i64::from_text(oid::INT2, b"-32768", &context).unwrap(),
        i64::from(i16::MIN)
    );
    u64::from_text(oid::INT8, b"18446744073709551616", &context).unwrap_err();
}

#[test]
fn integer_text_malformed() {
    let context = ConnContext::default();
    for bytes in [
        &b""[..],
        b"-",
        b" 1",
        b"1 ",
        b"--1",
        b"0x10",
        b"1.0",
        b"1e3",
        b"1_000",
        b"\xFF",
        b"1\x002",
        b"99999999999999999999999999999999999999999",
        b"-99999999999999999999999999999999999999999",
    ] {
        for target_oid in [oid::INT2, oid::INT4, oid::INT8] {
            assert!(
                i8::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                i16::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                i32::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                i64::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                u8::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                u16::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                u32::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                u64::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                f32::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                f64::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
        }
    }
}

#[test]
fn widening_binary_sign_extension() {
    let context = ConnContext::default();
    assert_eq!(
        i32::from_binary(oid::INT2, &i16::MIN.to_be_bytes(), &context).unwrap(),
        i32::from(i16::MIN)
    );
    assert_eq!(
        i64::from_binary(oid::INT2, &(-1_i16).to_be_bytes(), &context).unwrap(),
        -1
    );
    assert_eq!(
        i64::from_binary(oid::INT4, &i32::MIN.to_be_bytes(), &context).unwrap(),
        i64::from(i32::MIN)
    );
    assert_eq!(
        i64::from_binary(oid::INT8, &i64::MIN.to_be_bytes(), &context).unwrap(),
        i64::MIN
    );
    assert_eq!(
        i64::from_binary(oid::INT8, &i64::MAX.to_be_bytes(), &context).unwrap(),
        i64::MAX
    );
    assert_eq!(
        f32::from_binary(oid::INT2, &(-1_i16).to_be_bytes(), &context).unwrap(),
        -1.0
    );
}

#[test]
fn widening_encode_sign_extension() {
    assert_eq!(
        encoded(-1_i16, oid::INT4).unwrap(),
        [0, 0, 0, 4, 0xFF, 0xFF, 0xFF, 0xFF]
    );
    assert_eq!(
        encoded(i16::MIN, oid::INT8).unwrap()[4..],
        i64::from(i16::MIN).to_be_bytes()
    );
    assert_eq!(
        encoded(i32::MIN, oid::INT8).unwrap()[4..],
        i64::from(i32::MIN).to_be_bytes()
    );
    assert_eq!(
        encoded(u16::MAX, oid::INT8).unwrap()[4..],
        i64::from(u16::MAX).to_be_bytes()
    );
    assert_eq!(
        encoded(i16::MIN, oid::FLOAT4).unwrap()[4..],
        (-32768_f32).to_be_bytes()
    );
    assert_eq!(
        encoded(u32::MAX, oid::FLOAT8).unwrap()[4..],
        f64::from(u32::MAX).to_be_bytes()
    );
}

#[test]
fn narrowing_encode_boundaries() {
    assert_eq!(
        encoded(i32::from(i16::MAX), oid::INT2).unwrap()[4..],
        i16::MAX.to_be_bytes()
    );
    assert_eq!(
        encoded(i32::from(i16::MIN), oid::INT2).unwrap()[4..],
        i16::MIN.to_be_bytes()
    );
    encoded(i32::from(i16::MAX) + 1, oid::INT2).unwrap_err();
    encoded(i32::from(i16::MIN) - 1, oid::INT2).unwrap_err();
    encoded(i32::MAX, oid::INT2).unwrap_err();

    assert_eq!(
        encoded(i64::from(i32::MIN), oid::INT4).unwrap()[4..],
        i32::MIN.to_be_bytes()
    );
    encoded(i64::from(i32::MAX) + 1, oid::INT4).unwrap_err();
    encoded(i64::from(i32::MIN) - 1, oid::INT4).unwrap_err();
    encoded(i64::from(i16::MAX) + 1, oid::INT2).unwrap_err();
    encoded(i64::MIN, oid::INT2).unwrap_err();
    encoded(i64::MAX, oid::INT4).unwrap_err();

    assert_eq!(
        encoded(i16::MAX.cast_unsigned(), oid::INT2).unwrap()[4..],
        i16::MAX.to_be_bytes()
    );
    encoded(i16::MAX.cast_unsigned() + 1, oid::INT2).unwrap_err();
    assert_eq!(
        encoded(i32::MAX.cast_unsigned(), oid::INT4).unwrap()[4..],
        i32::MAX.to_be_bytes()
    );
    encoded(i32::MAX.cast_unsigned() + 1, oid::INT4).unwrap_err();
    encoded(u32::from(i16::MAX.cast_unsigned()) + 1, oid::INT2).unwrap_err();
    assert_eq!(
        encoded(u64::from(i16::MAX.cast_unsigned()), oid::INT2).unwrap()[4..],
        i16::MAX.to_be_bytes()
    );
    encoded(u64::from(i16::MAX.cast_unsigned()) + 1, oid::INT2).unwrap_err();
    assert_eq!(
        encoded(u64::from(i32::MAX.cast_unsigned()), oid::INT4).unwrap()[4..],
        i32::MAX.to_be_bytes()
    );
    encoded(u64::from(i32::MAX.cast_unsigned()) + 1, oid::INT4).unwrap_err();
    encoded(i64::MAX.cast_unsigned() + 1, oid::INT8).unwrap_err();
}

#[test]
fn failed_encode_leaves_buffer_untouched() {
    let context = ConnContext::default();
    let mut buf = vec![0xAA];
    i32::MAX.encode(oid::INT2, &mut buf, &context).unwrap_err();
    u64::MAX.encode(oid::INT8, &mut buf, &context).unwrap_err();
    i64::MAX
        .encode(oid::FLOAT8, &mut buf, &context)
        .unwrap_err();
    ((1_i32 << 24) + 1)
        .encode(oid::FLOAT4, &mut buf, &context)
        .unwrap_err();
    f64::MAX
        .encode(oid::FLOAT4, &mut buf, &context)
        .unwrap_err();
    1_i64.encode(oid::OID, &mut buf, &context).unwrap_err();
    1_f32.encode(oid::INT4, &mut buf, &context).unwrap_err();
    assert_eq!(buf, [0xAA]);

    1_i16.encode(oid::INT2, &mut buf, &context).unwrap();
    1_i16.encode(oid::INT4, &mut buf, &context).unwrap();
    assert_eq!(buf, [0xAA, 0, 0, 0, 2, 0, 1, 0, 0, 0, 4, 0, 0, 0, 1]);
}

#[test]
fn integer_to_float_encoding_boundaries() {
    assert_eq!(
        encoded(i32::MIN, oid::FLOAT4).unwrap()[4..],
        (i32::MIN as f32).to_be_bytes()
    );
    encoded(i32::MAX, oid::FLOAT4).unwrap_err();
    encoded((1_i32 << 25) + 2, oid::FLOAT4).unwrap_err();
    assert_eq!(
        encoded((1_i32 << 25) + 4, oid::FLOAT4).unwrap()[4..],
        33554436_f32.to_be_bytes()
    );
    assert_eq!(
        encoded(-(1_i32 << 24), oid::FLOAT4).unwrap()[4..],
        (-16777216_f32).to_be_bytes()
    );
    encoded(-(1_i32 << 24) - 1, oid::FLOAT4).unwrap_err();
    assert_eq!(
        encoded(i64::MIN, oid::FLOAT8).unwrap()[4..],
        (i64::MIN as f64).to_be_bytes()
    );
    assert_eq!(
        encoded(-(1_i64 << 53), oid::FLOAT8).unwrap()[4..],
        (-9007199254740992_f64).to_be_bytes()
    );
    assert_eq!(
        encoded(1_u64 << 63, oid::FLOAT8).unwrap()[4..],
        ((1_u64 << 63) as f64).to_be_bytes()
    );
    encoded((1_u64 << 53) + 1, oid::FLOAT8).unwrap_err();
    assert_eq!(
        encoded(u32::MAX, oid::FLOAT8).unwrap()[..4],
        8_i32.to_be_bytes()
    );
    encoded(u32::MAX, oid::FLOAT4).unwrap_err();
    assert_eq!(
        encoded(u32::MAX - u32::MAX % 256, oid::FLOAT4).unwrap()[4..],
        ((u32::MAX - u32::MAX % 256) as f32).to_be_bytes()
    );
}

#[test]
fn wrong_oid_rejected() {
    let context = ConnContext::default();
    encoded(1_i16, oid::OID).unwrap_err();
    encoded(1_i32, oid::XID).unwrap_err();
    encoded(1_i64, oid::XID8).unwrap_err();
    encoded(1_u16, oid::OID).unwrap_err();
    encoded(1_u32, oid::XID8).unwrap_err();
    encoded(1_u64, oid::OID).unwrap_err();
    encoded(1_u64, oid::MONEY).unwrap_err();
    encoded(1_f32, oid::INT4).unwrap_err();
    encoded(1_f32, oid::TEXT).unwrap_err();
    encoded(1_f64, oid::INT8).unwrap_err();
    encoded(1_f64, oid::MONEY).unwrap_err();

    f32::from_binary(oid::FLOAT8, &1_f64.to_be_bytes(), &context).unwrap_err();
    f32::from_text(oid::FLOAT8, b"1", &context).unwrap_err();
    f32::from_binary(oid::MONEY, &1_i64.to_be_bytes(), &context).unwrap_err();
    f64::from_binary(oid::MONEY, &1_i64.to_be_bytes(), &context).unwrap_err();
    f64::from_text(oid::TEXT, b"1", &context).unwrap_err();
    f64::from_binary(oid::OID, &1_u32.to_be_bytes(), &context).unwrap_err();
    i64::from_binary(oid::FLOAT8, &1_f64.to_be_bytes(), &context).unwrap_err();
    u32::from_binary(oid::XID8, &1_u64.to_be_bytes(), &context).unwrap_err();
    u64::from_binary(oid::XID, &1_u32.to_be_bytes(), &context).unwrap_err();
    i16::from_binary(oid::NUMERIC, &[0; 8], &context).unwrap_err();
}

#[test]
fn float_binary_invalid_length() {
    let context = ConnContext::default();
    f32::from_binary(oid::FLOAT4, &[], &context).unwrap_err();
    f32::from_binary(oid::FLOAT4, &[0; 3], &context).unwrap_err();
    f32::from_binary(oid::FLOAT4, &[0; 5], &context).unwrap_err();
    f32::from_binary(oid::INT2, &[0], &context).unwrap_err();
    f32::from_binary(oid::INT4, &[0; 2], &context).unwrap_err();
    f32::from_binary(oid::INT8, &[0; 4], &context).unwrap_err();
    f32::from_binary(oid::NUMERIC, &[0; 7], &context).unwrap_err();
    f64::from_binary(oid::FLOAT8, &[0; 4], &context).unwrap_err();
    f64::from_binary(oid::FLOAT8, &[0; 9], &context).unwrap_err();
    f64::from_binary(oid::FLOAT4, &[0; 8], &context).unwrap_err();
    f64::from_binary(oid::INT2, &[0; 3], &context).unwrap_err();
    f64::from_binary(oid::INT8, &[0; 7], &context).unwrap_err();
    f64::from_binary(oid::NUMERIC, &[], &context).unwrap_err();
}

#[test]
fn float_binary_special_values() {
    let context = ConnContext::default();
    for value in [
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        f32::from_bits(1),
        f32::INFINITY,
        f32::NEG_INFINITY,
        -0.0,
    ] {
        let as_f32 = f32::from_binary(oid::FLOAT4, &value.to_be_bytes(), &context).unwrap();
        assert_eq!(as_f32.to_bits(), value.to_bits());
        let as_f64 = f64::from_binary(oid::FLOAT4, &value.to_be_bytes(), &context).unwrap();
        assert_eq!(as_f64.to_bits(), f64::from(value).to_bits());
    }
    assert!(
        f32::from_binary(oid::FLOAT4, &f32::NAN.to_be_bytes(), &context)
            .unwrap()
            .is_nan()
    );
    assert!(
        f64::from_binary(oid::FLOAT4, &f32::NAN.to_be_bytes(), &context)
            .unwrap()
            .is_nan()
    );
    for value in [f64::MAX, f64::MIN_POSITIVE, f64::from_bits(1), -0.0] {
        assert_eq!(
            f64::from_binary(oid::FLOAT8, &value.to_be_bytes(), &context)
                .unwrap()
                .to_bits(),
            value.to_bits()
        );
    }
}

#[test]
fn float_text_decode() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT4, oid::NUMERIC] {
        assert!(
            f32::from_text(target_oid, b"NaN", &context)
                .unwrap()
                .is_nan()
        );
        assert_eq!(
            f32::from_text(target_oid, b"-Infinity", &context).unwrap(),
            f32::NEG_INFINITY
        );
        assert_eq!(
            f32::from_text(target_oid, b"0.1", &context).unwrap(),
            0.1_f32
        );
    }
    f32::from_text(oid::NUMERIC, b"1e39", &context).unwrap_err();
    f32::from_text(oid::NUMERIC, b"-1e39", &context).unwrap_err();
    for target_oid in [oid::FLOAT4, oid::FLOAT8, oid::NUMERIC] {
        assert_eq!(
            f64::from_text(target_oid, b"Infinity", &context).unwrap(),
            f64::INFINITY
        );
        assert_eq!(
            f64::from_text(target_oid, b"-0", &context)
                .unwrap()
                .to_bits(),
            (-0.0_f64).to_bits()
        );
    }
    for target_oid in [oid::FLOAT8, oid::NUMERIC] {
        assert_eq!(
            f64::from_text(target_oid, b"1.7976931348623157e308", &context).unwrap(),
            f64::MAX
        );
    }
    for bytes in [&b""[..], b"abc", b" 1", b"1 ", b"1.2.3", b"\xFF", b"1\x002"] {
        for target_oid in [oid::FLOAT4, oid::NUMERIC] {
            assert!(
                f32::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
            assert!(
                f64::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
        }
        assert!(
            f64::from_text(oid::FLOAT8, bytes, &context).is_err(),
            "{:?}",
            bytes
        );
    }
}

#[test]
fn float_numeric_text_overflow() {
    let context = ConnContext::default();
    let huge = format!("1{}", "0".repeat(400));
    f32::from_text(oid::NUMERIC, huge.as_bytes(), &context).unwrap_err();
}

#[test]
fn f64_text_overflow() {
    let context = ConnContext::default();
    let huge = format!("1{}", "0".repeat(400));
    let negative_huge = format!("-{}", huge);
    for text in [
        huge.as_str(),
        negative_huge.as_str(),
        "1e309",
        "-1e309",
        "1.8e308",
        "-1.8e308",
    ] {
        let err = f64::from_text(oid::NUMERIC, text.as_bytes(), &context).unwrap_err();
        assert!(
            matches!(
                &err,
                ValueDecodeError {
                    oid: oid::NUMERIC,
                    rust_type: "f64",
                    reason: ConversionReason::OutOfRange("NUMERIC value overflows f64")
                }
            ),
            "{} {:?}",
            text,
            err
        );
    }
}

#[test]
fn f64_text_boundaries() {
    let context = ConnContext::default();
    for target_oid in [oid::NUMERIC, oid::FLOAT8] {
        assert_eq!(
            f64::from_text(target_oid, b"1.7976931348623157e308", &context)
                .unwrap()
                .to_bits(),
            f64::MAX.to_bits()
        );
        assert_eq!(
            f64::from_text(target_oid, b"-1.7976931348623157e308", &context)
                .unwrap()
                .to_bits(),
            f64::MIN.to_bits()
        );
        assert_eq!(
            f64::from_text(target_oid, b"1.7976931348623157e+308", &context)
                .unwrap()
                .to_bits(),
            f64::MAX.to_bits()
        );
        assert_eq!(
            f64::from_text(target_oid, b"-1.7976931348623157e+308", &context)
                .unwrap()
                .to_bits(),
            f64::MIN.to_bits()
        );
        assert!(
            f64::from_text(target_oid, b"NaN", &context)
                .unwrap()
                .is_nan()
        );
        assert_eq!(
            f64::from_text(target_oid, b"Infinity", &context).unwrap(),
            f64::INFINITY
        );
        assert_eq!(
            f64::from_text(target_oid, b"-Infinity", &context).unwrap(),
            f64::NEG_INFINITY
        );
        assert_eq!(
            f64::from_text(target_oid, b"1e-400", &context)
                .unwrap()
                .to_bits(),
            0.0_f64.to_bits()
        );
    }
}

#[test]
fn float_integer_text_overflow() {
    let context = ConnContext::default();
    let huge = format!("1{}", "0".repeat(400));
    for target_oid in [oid::INT2, oid::INT4, oid::INT8] {
        for text in [huge.as_str(), "1e309", "Infinity", "inf"] {
            f64::from_text(target_oid, text.as_bytes(), &context).unwrap_err();
            f32::from_text(target_oid, text.as_bytes(), &context).unwrap_err();
        }
    }
    for text in [huge.as_str(), "1e309", "-1e309"] {
        f32::from_text(oid::NUMERIC, text.as_bytes(), &context).unwrap_err();
        f64::from_text(oid::NUMERIC, text.as_bytes(), &context).unwrap_err();
    }
}

#[test]
fn f32_text_max() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT4, oid::NUMERIC] {
        assert_eq!(
            f32::from_text(target_oid, b"3.4028235e+38", &context).unwrap(),
            f32::MAX
        );
        assert_eq!(
            f32::from_text(target_oid, b"-3.4028235e+38", &context).unwrap(),
            f32::MIN
        );
    }
    assert_eq!(
        f32::from_text(
            oid::NUMERIC,
            b"340282350000000000000000000000000000000",
            &context
        )
        .unwrap(),
        f32::MAX
    );
}

#[test]
fn f32_numeric_text_rounding_boundary() {
    let context = ConnContext::default();
    assert_eq!(
        f32::from_text(
            oid::NUMERIC,
            b"340282356779733661637539395458142568447",
            &context
        )
        .unwrap(),
        f32::MAX
    );
    assert_eq!(
        f32::from_text(
            oid::NUMERIC,
            b"-340282356779733661637539395458142568447",
            &context
        )
        .unwrap(),
        f32::MIN
    );
    for text in [
        "340282356779733661637539395458142568448",
        "-340282356779733661637539395458142568448",
        "1e100",
        "-1e100",
    ] {
        assert!(
            f32::from_text(oid::NUMERIC, text.as_bytes(), &context).is_err(),
            "{}",
            text
        );
    }
}

#[test]
fn f32_text_special_values() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT4, oid::NUMERIC] {
        assert!(
            f32::from_text(target_oid, b"NaN", &context)
                .unwrap()
                .is_nan()
        );
        assert_eq!(
            f32::from_text(target_oid, b"Infinity", &context).unwrap(),
            f32::INFINITY
        );
        assert_eq!(
            f32::from_text(target_oid, b"-Infinity", &context).unwrap(),
            f32::NEG_INFINITY
        );
    }
}

#[test]
fn f32_text_float4_output_forms() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT4, oid::NUMERIC] {
        assert_eq!(
            f32::from_text(target_oid, b"1e-05", &context).unwrap(),
            1e-5_f32
        );
        assert_eq!(
            f32::from_text(target_oid, b"1e+20", &context).unwrap(),
            1e20_f32
        );
        assert_eq!(
            f32::from_text(target_oid, b"-0", &context)
                .unwrap()
                .to_bits(),
            (-0.0_f32).to_bits()
        );
    }
}

#[test]
fn f32_text_rejects_invalid_input() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT4, oid::NUMERIC] {
        for bytes in [&b"\xFF"[..], b"1\xFF", b"abc", b"", b"1.2.3"] {
            assert!(
                f32::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
        }
    }
    for target_oid in [oid::FLOAT8, oid::TEXT, oid::BOOL] {
        f32::from_text(target_oid, b"1", &context).unwrap_err();
    }
}

#[test]
fn f64_text_max() {
    let context = ConnContext::default();
    assert_eq!(
        f64::from_text(
            oid::NUMERIC,
            b"179769313486231570814527423731704356798070567525844996598917476803157260780028538760589558632766878171540458953514382464234321326889464182768467546703537516986049910576551282076245490090389328944075868508455133942304583236903222948165808559332123348274797826204144723168738177180919299881250404026184124858368",
            &context
        )
        .unwrap(),
        f64::MAX
    );
}

#[test]
fn f64_numeric_text_rounding_boundary() {
    let context = ConnContext::default();
    assert_eq!(
        f64::from_text(
            oid::NUMERIC,
            b"179769313486231580793728971405303415079934132710037826936173778980444968292764750946649017977587207096330286416692887910946555547851940402630657488671505820681908902000708383676273854845817711531764475730270069855571366959622842914819860834936475292719074168444365510704342711559699508093042880177904174497791",
            &context
        )
        .unwrap(),
        f64::MAX
    );
    assert_eq!(
        f64::from_text(
            oid::NUMERIC,
            b"-179769313486231580793728971405303415079934132710037826936173778980444968292764750946649017977587207096330286416692887910946555547851940402630657488671505820681908902000708383676273854845817711531764475730270069855571366959622842914819860834936475292719074168444365510704342711559699508093042880177904174497791",
            &context
        )
        .unwrap(),
        f64::MIN
    );
    for text in [
        "179769313486231580793728971405303415079934132710037826936173778980444968292764750946649017977587207096330286416692887910946555547851940402630657488671505820681908902000708383676273854845817711531764475730270069855571366959622842914819860834936475292719074168444365510704342711559699508093042880177904174497792",
        "-179769313486231580793728971405303415079934132710037826936173778980444968292764750946649017977587207096330286416692887910946555547851940402630657488671505820681908902000708383676273854845817711531764475730270069855571366959622842914819860834936475292719074168444365510704342711559699508093042880177904174497792",
        "1e309",
        "-1e309",
    ] {
        assert!(
            f64::from_text(oid::NUMERIC, text.as_bytes(), &context).is_err(),
            "{}",
            text
        );
    }
}

#[test]
fn f64_text_special_values() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT4, oid::FLOAT8, oid::NUMERIC] {
        assert!(
            f64::from_text(target_oid, b"NaN", &context)
                .unwrap()
                .is_nan()
        );
        assert_eq!(
            f64::from_text(target_oid, b"Infinity", &context).unwrap(),
            f64::INFINITY
        );
        assert_eq!(
            f64::from_text(target_oid, b"-Infinity", &context).unwrap(),
            f64::NEG_INFINITY
        );
    }
}

#[test]
fn float_numeric_text_infinity_spellings() {
    let context = ConnContext::default();
    for (bytes, negative) in [
        (&b"inf"[..], false),
        (b"-inf", true),
        (b"+Infinity", false),
        (b"infinity", false),
    ] {
        assert_eq!(
            f32::from_text(oid::NUMERIC, bytes, &context).unwrap(),
            if negative {
                f32::NEG_INFINITY
            } else {
                f32::INFINITY
            },
            "{:?}",
            bytes
        );
        assert_eq!(
            f64::from_text(oid::NUMERIC, bytes, &context).unwrap(),
            if negative {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            },
            "{:?}",
            bytes
        );
    }
}

#[test]
fn f64_text_float4_matches_binary() {
    let context = ConnContext::default();
    for (text, value) in [
        (&b"0.1"[..], 0.1_f32),
        (b"-0.1", -0.1),
        (b"123.456", 123.456),
        (b"1e-05", 1e-5),
        (b"1e+20", 1e20),
        (b"9.244445e+08", 924_444_500.0),
        (b"1e-45", f32::from_bits(1)),
        (b"3.4028235e+38", f32::MAX),
        (b"-3.4028235e+38", f32::MIN),
        (b"-0", -0.0),
        (b"Infinity", f32::INFINITY),
        (b"-Infinity", f32::NEG_INFINITY),
    ] {
        let decoded = f64::from_text(oid::FLOAT4, text, &context).unwrap();
        assert_eq!(decoded.to_bits(), f64::from(value).to_bits(), "{:?}", text);
        assert_eq!(
            decoded.to_bits(),
            f64::from_binary(oid::FLOAT4, &value.to_be_bytes(), &context)
                .unwrap()
                .to_bits(),
            "{:?}",
            text
        );
    }
    assert!(
        f64::from_text(oid::FLOAT4, b"NaN", &context)
            .unwrap()
            .is_nan()
    );
}

#[test]
fn f64_text_float8_output_forms() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT8, oid::NUMERIC] {
        assert_eq!(
            f64::from_text(target_oid, b"1e-05", &context).unwrap(),
            1e-5_f64
        );
        assert_eq!(
            f64::from_text(target_oid, b"1e+20", &context).unwrap(),
            1e20_f64
        );
        assert_eq!(
            f64::from_text(target_oid, b"-0", &context)
                .unwrap()
                .to_bits(),
            (-0.0_f64).to_bits()
        );
    }
}

#[test]
fn f64_text_rejects_invalid_input() {
    let context = ConnContext::default();
    for target_oid in [oid::FLOAT4, oid::FLOAT8, oid::NUMERIC] {
        for bytes in [&b"\xFF"[..], b"1\xFF", b"abc", b"", b"1.2.3"] {
            assert!(
                f64::from_text(target_oid, bytes, &context).is_err(),
                "{:?}",
                bytes
            );
        }
    }
    for target_oid in [oid::TEXT, oid::BOOL] {
        f64::from_text(target_oid, b"1", &context).unwrap_err();
    }
}

#[test]
fn float_encode_float() {
    for value in [
        0.1_f32,
        f32::MAX,
        f32::from_bits(1),
        -0.0,
        f32::NEG_INFINITY,
    ] {
        assert_eq!(
            encoded(value, oid::FLOAT4).unwrap(),
            [&4_i32.to_be_bytes()[..], &value.to_be_bytes()].concat()
        );
        assert_eq!(
            encoded(value, oid::FLOAT8).unwrap(),
            [&8_i32.to_be_bytes()[..], &f64::from(value).to_be_bytes()].concat()
        );
    }
    let nan = encoded(f32::NAN, oid::FLOAT8).unwrap();
    assert!(f64::from_be_bytes(nan[4..].try_into().unwrap()).is_nan());
    assert_eq!(
        encoded(-0.0_f64, oid::FLOAT4).unwrap()[4..],
        (-0.0_f32).to_be_bytes()
    );
    assert_eq!(
        encoded(f64::from(f32::MAX), oid::FLOAT4).unwrap()[4..],
        f32::MAX.to_be_bytes()
    );
    encoded(f64::MAX, oid::FLOAT4).unwrap_err();
    encoded(f64::MIN, oid::FLOAT4).unwrap_err();
}

fn numeric_payload(bytes: &[u8]) -> &[u8] {
    let (length, payload) = bytes.split_first_chunk::<4>().unwrap();
    assert_eq!(
        usize::try_from(i32::from_be_bytes(*length)).unwrap(),
        payload.len()
    );
    payload
}

fn numeric_bytes(weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(8 + 2 * digits.len() as i32).to_be_bytes());
    bytes.extend_from_slice(&(digits.len() as u16).to_be_bytes());
    bytes.extend_from_slice(&weight.to_be_bytes());
    bytes.extend_from_slice(&sign.to_be_bytes());
    bytes.extend_from_slice(&dscale.to_be_bytes());
    for digit in digits {
        bytes.extend_from_slice(&digit.to_be_bytes());
    }
    bytes
}

#[test]
fn float_numeric_round_trip() {
    let context = ConnContext::default();
    for value in [
        0.1_f64,
        -123.45,
        1e21,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        -f64::MIN_POSITIVE,
        f64::from_bits(1),
        -f64::from_bits(1),
        f64::EPSILON,
        1.0,
        -1.0,
        0.5,
        1e-7,
        123_456_789.125,
        2_f64.powi(53) + 2.0,
        0.0,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        let buf = encoded(value, oid::NUMERIC).unwrap();
        assert_eq!(
            f64::from_binary(oid::NUMERIC, numeric_payload(&buf), &context)
                .unwrap()
                .to_bits(),
            value.to_bits(),
            "{value:?}"
        );
    }
    for value in [
        0.1_f32,
        -123.45,
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        f32::from_bits(1),
        -f32::from_bits(1),
        f32::EPSILON,
        2_f32.powi(24) + 2.0,
        0.0,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let buf = encoded(value, oid::NUMERIC).unwrap();
        assert_eq!(
            f32::from_binary(oid::NUMERIC, numeric_payload(&buf), &context)
                .unwrap()
                .to_bits(),
            value.to_bits(),
            "{value:?}"
        );
    }
    let nan = encoded(f64::NAN, oid::NUMERIC).unwrap();
    assert_eq!(nan, numeric_bytes(0, 0xC000, 0, &[]));
    assert!(
        f64::from_binary(oid::NUMERIC, numeric_payload(&nan), &context)
            .unwrap()
            .is_nan()
    );
    assert_eq!(
        encoded(f32::NAN, oid::NUMERIC).unwrap(),
        numeric_bytes(0, 0xC000, 0, &[])
    );
    assert_eq!(
        encoded(1e21_f64, oid::NUMERIC).unwrap(),
        numeric_bytes(5, 0, 0, &[10])
    );
}

#[test]
fn float_numeric_negative_zero_encodes_as_zero() {
    let context = ConnContext::default();
    let f64_zero = encoded(-0.0_f64, oid::NUMERIC).unwrap();
    assert_eq!(f64_zero, numeric_bytes(0, 0, 0, &[]));
    assert_eq!(
        f64::from_binary(oid::NUMERIC, numeric_payload(&f64_zero), &context)
            .unwrap()
            .to_bits(),
        0.0_f64.to_bits()
    );
    let f32_zero = encoded(-0.0_f32, oid::NUMERIC).unwrap();
    assert_eq!(f32_zero, numeric_bytes(0, 0, 0, &[]));
    assert_eq!(
        f32::from_binary(oid::NUMERIC, numeric_payload(&f32_zero), &context)
            .unwrap()
            .to_bits(),
        0.0_f32.to_bits()
    );
}

#[test]
fn float_numeric_exact_bytes() {
    let f64_cases: [(f64, i16, u16, u16, &[u16]); 10] = [
        (0.0, 0, 0x0000, 0, &[]),
        (1.0, 0, 0x0000, 0, &[1]),
        (-1.0, 0, 0x4000, 0, &[1]),
        (0.1, -1, 0x0000, 1, &[1000]),
        (-0.5, -1, 0x4000, 1, &[5000]),
        (10000.0, 1, 0x0000, 0, &[1]),
        (12345.678, 1, 0x0000, 3, &[1, 2345, 6780]),
        (1e-5, -2, 0x0000, 5, &[1000]),
        (f64::INFINITY, 0, 0xD000, 0, &[]),
        (f64::NEG_INFINITY, 0, 0xF000, 0, &[]),
    ];
    for (value, weight, sign, dscale, digits) in f64_cases {
        assert_eq!(
            encoded(value, oid::NUMERIC).unwrap(),
            numeric_bytes(weight, sign, dscale, digits),
            "{value:?}"
        );
    }
    let f32_cases: [(f32, i16, u16, u16, &[u16]); 6] = [
        (0.1, -1, 0x0000, 1, &[1000]),
        (-123.45, 0, 0x4000, 2, &[123, 4500]),
        (1.0, 0, 0x0000, 0, &[1]),
        (16_777_216.0, 1, 0x0000, 0, &[1677, 7216]),
        (f32::INFINITY, 0, 0xD000, 0, &[]),
        (f32::NEG_INFINITY, 0, 0xF000, 0, &[]),
    ];
    for (value, weight, sign, dscale, digits) in f32_cases {
        assert_eq!(
            encoded(value, oid::NUMERIC).unwrap(),
            numeric_bytes(weight, sign, dscale, digits),
            "{value:?}"
        );
    }
}

#[test]
fn float_numeric_extremes_match_display() {
    let context = ConnContext::default();
    let f64_values = [
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        f64::from_bits(1),
        -f64::from_bits(1),
    ];
    for value in f64_values {
        let buf = encoded(value, oid::NUMERIC).unwrap();
        let text = numeric_to_string(numeric_payload(&buf)).unwrap();
        assert_eq!(text, value.to_string());
        assert_eq!(text.parse::<f64>().unwrap().to_bits(), value.to_bits());
        let decoded = f64::from_binary(oid::NUMERIC, numeric_payload(&buf), &context).unwrap();
        assert_eq!(decoded.to_bits(), value.to_bits());
    }
    let f32_values = [
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        f32::from_bits(1),
        0.1,
    ];
    for value in f32_values {
        let buf = encoded(value, oid::NUMERIC).unwrap();
        let text = numeric_to_string(numeric_payload(&buf)).unwrap();
        assert_eq!(text, value.to_string());
        let decoded = f32::from_binary(oid::NUMERIC, numeric_payload(&buf), &context).unwrap();
        assert_eq!(decoded.to_bits(), value.to_bits());
    }
    let smallest_subnormal = encoded(5e-324_f64, oid::NUMERIC).unwrap();
    assert_eq!(
        numeric_payload(&smallest_subnormal)[6..8],
        324_u16.to_be_bytes()
    );
    let f32_tenth = encoded(0.1_f32, oid::NUMERIC).unwrap();
    assert_eq!(
        numeric_to_string(numeric_payload(&f32_tenth)).unwrap(),
        "0.1"
    );
}

#[test]
fn float_numeric_appends_and_wrong_oid_leaves_buffer_untouched() {
    let context = ConnContext::default();
    let mut buf = vec![0xAA];
    1.5_f64.encode(oid::UUID, &mut buf, &context).unwrap_err();
    1.5_f32.encode(oid::UUID, &mut buf, &context).unwrap_err();
    assert_eq!(buf, [0xAA]);
    1.5_f64.encode(oid::NUMERIC, &mut buf, &context).unwrap();
    (-2.25_f32)
        .encode(oid::NUMERIC, &mut buf, &context)
        .unwrap();
    f64::NAN.encode(oid::NUMERIC, &mut buf, &context).unwrap();
    let mut expected = vec![0xAA];
    expected.extend(numeric_bytes(0, 0x0000, 1, &[1, 5000]));
    expected.extend(numeric_bytes(0, 0x4000, 2, &[2, 2500]));
    expected.extend(numeric_bytes(0, 0xC000, 0, &[]));
    assert_eq!(buf, expected);
}

#[test]
fn money_boundaries() {
    let context = ConnContext::default();
    for value in [i64::MIN, -1, 0, i64::MAX] {
        let buf = encoded(value, oid::MONEY).unwrap();
        assert_eq!(buf[..4], 8_i32.to_be_bytes());
        assert_eq!(
            i64::from_binary(oid::MONEY, &buf[4..], &context).unwrap(),
            value
        );
    }
    i64::from_binary(oid::MONEY, &[], &context).unwrap_err();
    i64::from_binary(oid::MONEY, &[0; 9], &context).unwrap_err();
}

#[test]
fn oid_family_invalid_input() {
    let context = ConnContext::default();
    for target_oid in REG_OIDS.into_iter().chain([oid::OID, oid::XID, oid::CID]) {
        u32::from_binary(target_oid, &[], &context).unwrap_err();
        u32::from_binary(target_oid, &[0; 3], &context).unwrap_err();
        u32::from_binary(target_oid, &[0; 5], &context).unwrap_err();
    }
    for target_oid in [oid::OID, oid::XID, oid::CID] {
        u32::from_text(target_oid, b"4294967296", &context).unwrap_err();
        u32::from_text(target_oid, b"", &context).unwrap_err();
        u32::from_text(target_oid, b"abc", &context).unwrap_err();
        assert_eq!(u32::from_text(target_oid, b"0", &context).unwrap(), 0);
    }
    for target_oid in [oid::XID8, oid::OID8, oid::PG_LSN] {
        u64::from_binary(target_oid, &[], &context).unwrap_err();
        u64::from_binary(target_oid, &[0; 9], &context).unwrap_err();
    }
    for target_oid in [oid::XID8, oid::OID8] {
        u64::from_text(target_oid, b"18446744073709551616", &context).unwrap_err();
        u64::from_text(target_oid, b"-1", &context).unwrap_err();
        assert_eq!(u64::from_text(target_oid, b"0", &context).unwrap(), 0);
    }
}

#[test]
fn oid_family_round_trip() {
    let context = ConnContext::default();
    for target_oid in REG_OIDS.into_iter().chain([oid::OID, oid::XID, oid::CID]) {
        for value in [0_u32, 1, i32::MAX.cast_unsigned() + 1, u32::MAX] {
            let buf = encoded(value, target_oid).unwrap();
            assert_eq!(
                u32::from_binary(target_oid, &buf[4..], &context).unwrap(),
                value
            );
        }
    }
    for target_oid in [oid::XID8, oid::OID8, oid::PG_LSN] {
        for value in [0_u64, 1, i64::MAX.cast_unsigned() + 1, u64::MAX] {
            let buf = encoded(value, target_oid).unwrap();
            assert_eq!(
                u64::from_binary(target_oid, &buf[4..], &context).unwrap(),
                value
            );
        }
    }
}
