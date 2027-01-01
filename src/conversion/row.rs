//! Row decoding traits and implementations.

use crate::conversion::{ConnContext, FromWireValue};
use crate::error::{RowDecodeError, ValueDecodeError};
use crate::protocol::backend::query::{DataRow, DataRowReader, FieldDescription};

/// Trait for decoding a PostgreSQL row into a Rust type.
pub trait FromRow<'a>: Sized {
    /// Decode a row from text format (simple protocol).
    fn from_row_text(
        cols: &[FieldDescription],
        row: DataRow<'a>,
        context: &ConnContext,
    ) -> Result<Self, RowDecodeError>;

    /// Decode a row from binary format (extended protocol).
    fn from_row_binary(
        cols: &[FieldDescription],
        row: DataRow<'a>,
        context: &ConnContext,
    ) -> Result<Self, RowDecodeError>;
}

/// Decode a single column value as text.
fn decode_column_text<'a, T: FromWireValue<'a>>(
    index: usize,
    field: &FieldDescription,
    reader: &mut DataRowReader<'a>,
    context: &ConnContext,
) -> Result<T, RowDecodeError> {
    match reader.read_value() {
        Ok(None) => T::from_null(field.type_oid()),
        Ok(Some(bytes)) => T::from_borrowed_text(field.type_oid(), bytes, context),
        Err(reason) => Err(ValueDecodeError::new::<T>(field.type_oid(), reason)),
    }
    .map_err(|source| RowDecodeError::Column { index, source })
}

/// Decode a single column value as binary.
fn decode_column_binary<'a, T: FromWireValue<'a>>(
    index: usize,
    field: &FieldDescription,
    reader: &mut DataRowReader<'a>,
    context: &ConnContext,
) -> Result<T, RowDecodeError> {
    match reader.read_value() {
        Ok(None) => T::from_null(field.type_oid()),
        Ok(Some(bytes)) => T::from_binary(field.type_oid(), bytes, context),
        Err(reason) => Err(ValueDecodeError::new::<T>(field.type_oid(), reason)),
    }
    .map_err(|source| RowDecodeError::Column { index, source })
}

// === Tuple implementations ===

/// Implementation for empty tuple - used for statements that don't return rows
impl FromRow<'_> for () {
    fn from_row_text(
        _cols: &[FieldDescription],
        _row: DataRow<'_>,
        _context: &ConnContext,
    ) -> Result<Self, RowDecodeError> {
        Ok(())
    }

    fn from_row_binary(
        _cols: &[FieldDescription],
        _row: DataRow<'_>,
        _context: &ConnContext,
    ) -> Result<Self, RowDecodeError> {
        Ok(())
    }
}

macro_rules! impl_from_row_tuple {
    ($count:literal: $($idx:tt => $T:ident),+) => {
        impl<'a, $($T: FromWireValue<'a>),+> FromRow<'a> for ($($T,)+) {
            fn from_row_text(cols: &[FieldDescription], row: DataRow<'a>, context: &ConnContext) -> Result<Self, RowDecodeError> {
                let cols = cols.first_chunk::<$count>()
                    .ok_or_else(|| RowDecodeError::shape::<Self>("not enough columns for tuple"))?;
                let mut reader = row.reader();
                Ok(($(
                    decode_column_text($idx, &cols[$idx], &mut reader, context)?,
                )+))
            }

            fn from_row_binary(cols: &[FieldDescription], row: DataRow<'a>, context: &ConnContext) -> Result<Self, RowDecodeError> {
                let cols = cols.first_chunk::<$count>()
                    .ok_or_else(|| RowDecodeError::shape::<Self>("not enough columns for tuple"))?;
                let mut reader = row.reader();
                Ok(($(
                    decode_column_binary($idx, &cols[$idx], &mut reader, context)?,
                )+))
            }
        }
    };
}

impl_from_row_tuple!(1: 0 => T1);
impl_from_row_tuple!(2: 0 => T1, 1 => T2);
impl_from_row_tuple!(3: 0 => T1, 1 => T2, 2 => T3);
impl_from_row_tuple!(4: 0 => T1, 1 => T2, 2 => T3, 3 => T4);
impl_from_row_tuple!(5: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5);
impl_from_row_tuple!(6: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6);
impl_from_row_tuple!(7: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6, 6 => T7);
impl_from_row_tuple!(8: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6, 6 => T7, 7 => T8);
impl_from_row_tuple!(9: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6, 6 => T7, 7 => T8, 8 => T9);
impl_from_row_tuple!(10: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6, 6 => T7, 7 => T8, 8 => T9, 9 => T10);
impl_from_row_tuple!(11: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6, 6 => T7, 7 => T8, 8 => T9, 9 => T10, 10 => T11);
impl_from_row_tuple!(12: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6, 6 => T7, 7 => T8, 8 => T9, 9 => T10, 10 => T11, 11 => T12);
impl_from_row_tuple!(13: 0 => T1, 1 => T2, 2 => T3, 3 => T4, 4 => T5, 5 => T6, 6 => T7, 7 => T8, 8 => T9, 9 => T10, 10 => T11, 11 => T12, 12 => T13);

#[cfg(test)]
mod tests {
    use zerocopy::byteorder::big_endian::{I16 as I16BE, I32 as I32BE, U16 as U16BE};

    use super::*;
    use crate::error::{ConversionReason, Error};
    use crate::protocol::backend::query::FieldDescriptionTail;
    use crate::protocol::types::{Oid, oid};

    fn int4_tail() -> FieldDescriptionTail {
        FieldDescriptionTail {
            table_oid: Oid::new(0),
            column_id: I16BE::new(0),
            type_oid: oid::INT4,
            type_size: I16BE::new(4),
            type_modifier: I32BE::new(-1),
            format: U16BE::new(1),
        }
    }

    fn decode_text<'a, T: FromRow<'a>>(payload: &'a [u8]) -> crate::Result<T> {
        let tail = int4_tail();
        let cols = [
            FieldDescription {
                name: "a",
                tail: &tail,
            },
            FieldDescription {
                name: "b",
                tail: &tail,
            },
        ];
        Ok(T::from_row_text(
            &cols,
            DataRow::parse(payload)?,
            &ConnContext::default(),
        )?)
    }

    fn decode_binary<'a, T: FromRow<'a>>(payload: &'a [u8]) -> crate::Result<T> {
        let tail = int4_tail();
        let cols = [
            FieldDescription {
                name: "a",
                tail: &tail,
            },
            FieldDescription {
                name: "b",
                tail: &tail,
            },
        ];
        Ok(T::from_row_binary(
            &cols,
            DataRow::parse(payload)?,
            &ConnContext::default(),
        )?)
    }

    fn assert_malformed_column<T: std::fmt::Debug>(
        result: crate::Result<T>,
        expected_index: usize,
        expected: &str,
    ) {
        assert!(
            matches!(
                &result,
                Err(Error::Decode(RowDecodeError::Column {
                    index,
                    source: ValueDecodeError {
                        oid: oid::INT4,
                        reason: ConversionReason::Malformed(message),
                        ..
                    },
                })) if *index == expected_index && *message == expected
            ),
            "expected column {expected_index} Malformed({expected:?}), got {result:?}"
        );
    }

    const TEXT_ONE_VALUE: &[u8] = &[0, 1, 0, 0, 0, 1, b'7'];
    const BINARY_ONE_VALUE: &[u8] = &[0, 1, 0, 0, 0, 4, 0, 0, 0, 7];

    #[test]
    fn tuple_decodes_value_and_null() {
        let text = [0, 2, 0, 0, 0, 1, b'7', 255, 255, 255, 255];
        assert_eq!(decode_text::<(i32, Option<i32>)>(&text).unwrap(), (7, None));
        let binary = [0, 2, 0, 0, 0, 4, 0, 0, 0, 7, 255, 255, 255, 255];
        assert_eq!(
            decode_binary::<(i32, Option<i32>)>(&binary).unwrap(),
            (7, None)
        );
    }

    #[test]
    fn tuple_rejects_missing_value_for_option_field() {
        assert_malformed_column(
            decode_text::<(i32, Option<i32>)>(TEXT_ONE_VALUE),
            1,
            "DataRow: missing value",
        );
        assert_malformed_column(
            decode_binary::<(i32, Option<i32>)>(BINARY_ONE_VALUE),
            1,
            "DataRow: missing value",
        );
        assert_malformed_column(
            decode_text::<(Option<i32>,)>(&[0, 0]),
            0,
            "DataRow: missing value",
        );
        assert_malformed_column(
            decode_binary::<(Option<i32>,)>(&[0, 0]),
            0,
            "DataRow: missing value",
        );
    }

    #[test]
    fn tuple_rejects_missing_value_for_non_option_field() {
        assert_malformed_column(
            decode_text::<(i32, i32)>(TEXT_ONE_VALUE),
            1,
            "DataRow: missing value",
        );
        assert_malformed_column(
            decode_binary::<(i32, i32)>(BINARY_ONE_VALUE),
            1,
            "DataRow: missing value",
        );
        assert_malformed_column(decode_text::<(i32,)>(&[0, 0]), 0, "DataRow: missing value");
        assert_malformed_column(
            decode_binary::<(i32,)>(&[0, 0]),
            0,
            "DataRow: missing value",
        );
    }

    #[test]
    fn tuple_rejects_negative_value_length_other_than_null() {
        let text = [0, 2, 0, 0, 0, 1, b'7', 255, 255, 255, 254];
        let binary = [0, 2, 0, 0, 0, 4, 0, 0, 0, 7, 255, 255, 255, 254];
        assert_malformed_column(
            decode_text::<(i32, Option<i32>)>(&text),
            1,
            "DataRow: invalid value length",
        );
        assert_malformed_column(
            decode_binary::<(i32, Option<i32>)>(&binary),
            1,
            "DataRow: invalid value length",
        );
        assert_malformed_column(
            decode_text::<(i32, i32)>(&text),
            1,
            "DataRow: invalid value length",
        );
        assert_malformed_column(
            decode_binary::<(i32, i32)>(&binary),
            1,
            "DataRow: invalid value length",
        );
    }

    #[test]
    fn tuple_rejects_truncated_value() {
        let text = [0, 2, 0, 0, 0, 1, b'7', 0, 0, 0, 2, b'8'];
        let binary = [0, 2, 0, 0, 0, 4, 0, 0, 0, 7, 0, 0, 0, 4, 0, 0, 8];
        assert_malformed_column(
            decode_text::<(i32, Option<i32>)>(&text),
            1,
            "DataRow: truncated value",
        );
        assert_malformed_column(
            decode_binary::<(i32, Option<i32>)>(&binary),
            1,
            "DataRow: truncated value",
        );
        assert_malformed_column(
            decode_text::<(i32, i32)>(&text),
            1,
            "DataRow: truncated value",
        );
        assert_malformed_column(
            decode_binary::<(i32, i32)>(&binary),
            1,
            "DataRow: truncated value",
        );
    }
}
