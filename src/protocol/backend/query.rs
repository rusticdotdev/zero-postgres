//! Query-related backend messages.

use std::borrow::Cow;

use zerocopy::byteorder::big_endian::{I16 as I16BE, I32 as I32BE, U16 as U16BE};
use zerocopy::{FromBytes, Immutable, KnownLayout};

use crate::error::{ConversionReason, Result};
use crate::protocol::backend::protocol_bug;
use crate::protocol::codec::read_cstr;
use crate::protocol::types::{FormatCode, Oid};

/// Fixed-size tail of a field description (18 bytes).
#[derive(Debug, Clone, Copy, FromBytes, KnownLayout, Immutable)]
#[repr(C, packed)]
pub struct FieldDescriptionTail {
    /// Table OID (0 if not a table column)
    pub table_oid: Oid,
    /// Column attribute number (0 if not a table column)
    pub column_id: I16BE,
    /// Data type OID
    pub type_oid: Oid,
    /// Type size (-1 for variable, -2 for null-terminated)
    pub type_size: I16BE,
    /// Type modifier (type-specific)
    pub type_modifier: I32BE,
    /// Format code (0=text, 1=binary)
    pub format: U16BE,
}

/// Field description within a RowDescription.
#[derive(Debug, Clone, Copy)]
pub struct FieldDescription<'a> {
    /// Field name
    pub name: &'a str,
    /// Fixed-size metadata
    pub tail: &'a FieldDescriptionTail,
}

impl FieldDescription<'_> {
    /// Table OID (0 if not a table column)
    pub fn table_oid(&self) -> Oid {
        self.tail.table_oid
    }

    /// Column attribute number (0 if not a table column)
    pub fn column_id(&self) -> i16 {
        self.tail.column_id.get()
    }

    /// Data type OID
    pub fn type_oid(&self) -> Oid {
        self.tail.type_oid
    }

    /// Type size (-1 for variable, -2 for null-terminated)
    pub fn type_size(&self) -> i16 {
        self.tail.type_size.get()
    }

    /// Type modifier (type-specific)
    pub fn type_modifier(&self) -> i32 {
        self.tail.type_modifier.get()
    }

    /// Format code (0=text, 1=binary)
    pub fn format(&self) -> FormatCode {
        FormatCode::from_u16(self.tail.format.get())
    }
}

/// RowDescription message - describes the columns in a result set.
#[derive(Debug, Clone)]
pub struct RowDescription<'a> {
    pub(crate) fields: Cow<'a, [FieldDescription<'a>]>,
}

impl<'a> RowDescription<'a> {
    /// Parse a RowDescription message from payload bytes.
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let mut fields = Vec::new();
        Self::parse_fields(payload, &mut fields)?;
        Ok(Self {
            fields: Cow::Owned(fields),
        })
    }

    pub(crate) fn parse_fields(
        payload: &'a [u8],
        fields: &mut Vec<FieldDescription<'a>>,
    ) -> Result<()> {
        let Ok((num_fields, mut data)) = U16BE::ref_from_prefix(payload) else {
            return protocol_bug("RowDescription: missing field count");
        };
        fields.reserve(usize::from(num_fields.get()));

        for _ in 0..num_fields.get() {
            let (name, rest) = read_cstr(data)?;
            let Ok((tail, rest)) = FieldDescriptionTail::ref_from_prefix(rest) else {
                return protocol_bug("RowDescription: truncated field description");
            };

            fields.push(FieldDescription { name, tail });

            data = rest;
        }

        // TODO(strict): make sure there is no remaining bytes
        Ok(())
    }

    /// Get the number of fields.
    pub fn len(&self) -> usize {
        self.fields.len()
    }

    /// Check if there are no fields.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// Get field descriptions.
    pub fn fields(&self) -> &[FieldDescription<'a>] {
        &self.fields
    }

    /// Iterate over field descriptions.
    pub fn iter(&self) -> impl Iterator<Item = &FieldDescription<'a>> {
        self.fields.iter()
    }
}

/// DataRow message header.
#[derive(Debug, Clone, Copy, FromBytes, KnownLayout, Immutable)]
#[repr(C, packed)]
pub struct DataRowHead {
    /// Number of columns
    pub num_columns: U16BE,
}

/// DataRow message - contains a single row of data.
#[derive(Debug, Clone, Copy)]
pub struct DataRow<'a> {
    /// Number of columns
    num_columns: u16,
    /// Column data (after the column count)
    columns_data: &'a [u8],
}

impl<'a> DataRow<'a> {
    /// Parse a DataRow message from payload bytes.
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let Ok((head, columns_data)) = DataRowHead::ref_from_prefix(payload) else {
            return protocol_bug("DataRow: missing column count");
        };

        Ok(Self {
            num_columns: head.num_columns.get(),
            columns_data,
        })
    }

    /// Get the number of columns.
    pub fn len(&self) -> usize {
        self.num_columns as usize
    }

    /// Check if there are no columns.
    pub fn is_empty(&self) -> bool {
        self.num_columns == 0
    }

    pub fn reader(&self) -> DataRowReader<'a> {
        DataRowReader {
            remaining: self.columns_data,
        }
    }

    /// Get a column value by index.
    ///
    /// Returns `None` if the column is NULL, `Some(bytes)` otherwise.
    pub fn get(&self, index: usize) -> core::result::Result<Option<&'a [u8]>, ConversionReason> {
        let mut reader = self.reader();
        for _ in 0..index {
            reader.read_value()?;
        }
        reader.read_value()
    }

    /// Get raw column data including length prefixes.
    ///
    /// Format: `[len1: i32][data1][len2: i32][data2]...`
    /// where `len == -1` indicates NULL.
    pub fn raw_data(&self) -> &'a [u8] {
        self.columns_data
    }
}

#[derive(Debug, Clone)]
pub struct DataRowReader<'a> {
    remaining: &'a [u8],
}

impl<'a> DataRowReader<'a> {
    pub fn read_value(&mut self) -> core::result::Result<Option<&'a [u8]>, ConversionReason> {
        let (len, rest) = self
            .remaining
            .split_first_chunk::<4>()
            .ok_or(ConversionReason::Malformed("DataRow: missing value"))?;
        match i32::from_be_bytes(*len) {
            -1 => {
                self.remaining = rest;
                Ok(None)
            }
            len => {
                let len = usize::try_from(len).map_err(|_error| {
                    ConversionReason::Malformed("DataRow: invalid value length")
                })?;
                let (value, rest) = rest
                    .split_at_checked(len)
                    .ok_or(ConversionReason::Malformed("DataRow: truncated value"))?;
                self.remaining = rest;
                Ok(Some(value))
            }
        }
    }
}

/// CommandComplete message - indicates successful completion of a command.
#[derive(Debug, Clone, Copy)]
pub struct CommandComplete<'a> {
    /// Command tag (e.g., "SELECT 5", "INSERT 0 1", "UPDATE 10")
    pub tag: &'a str,
}

impl<'a> CommandComplete<'a> {
    /// Parse a CommandComplete message from payload bytes.
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let (tag, _) = read_cstr(payload)?;
        Ok(Self { tag })
    }

    /// Parse the number of rows affected from the command tag.
    ///
    /// Returns `Some(count)` for commands like SELECT, INSERT, UPDATE, DELETE, MERGE.
    /// Returns `None` for other commands or parse failures.
    pub fn rows_affected(&self) -> Option<u64> {
        // Command tags are like:
        // - "SELECT 5"
        // - "INSERT 0 1" (oid, rows)
        // - "UPDATE 10"
        // - "DELETE 3"
        // - "MERGE 4"
        // - "COPY 5"
        let mut fields = self.tag.split_whitespace();
        let count_index = match fields.next()? {
            // "INSERT oid rows"; the OID is always 0 since PostgreSQL 12.
            "INSERT" => 1,
            "SELECT" | "UPDATE" | "DELETE" | "MERGE" | "COPY" | "MOVE" | "FETCH" => 0,
            _ => return None,
        };
        fields.nth(count_index)?.parse().ok()
    }

    /// Get the command name from the tag.
    pub fn command(&self) -> Option<&str> {
        self.tag.split_whitespace().next()
    }
}

/// EmptyQueryResponse message - response to an empty query string.
#[derive(Debug, Clone, Copy)]
pub struct EmptyQueryResponse;

impl EmptyQueryResponse {
    /// Parse an EmptyQueryResponse message from payload bytes.
    pub fn parse(_payload: &[u8]) -> Result<Self> {
        Ok(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::protocol::types::oid;

    fn rows_affected(tag: &str) -> Option<u64> {
        CommandComplete { tag }.rows_affected()
    }

    #[test]
    fn rows_affected_reads_trailing_count() {
        assert_eq!(rows_affected("SELECT 5"), Some(5));
        assert_eq!(rows_affected("INSERT 0 1"), Some(1));
        assert_eq!(rows_affected("UPDATE 10"), Some(10));
        assert_eq!(rows_affected("DELETE 3"), Some(3));
        assert_eq!(rows_affected("MERGE 4"), Some(4));
        assert_eq!(rows_affected("COPY 0"), Some(0));
        assert_eq!(rows_affected("MOVE 7"), Some(7));
        assert_eq!(rows_affected("FETCH 2"), Some(2));
        assert_eq!(rows_affected("SELECT 18446744073709551615"), Some(u64::MAX));
    }

    #[test]
    fn rows_affected_ignores_trailing_whitespace() {
        assert_eq!(rows_affected("SELECT 5 "), Some(5));
        assert_eq!(rows_affected("INSERT 0 1 "), Some(1));
    }

    #[test]
    fn rows_affected_rejects_other_tags() {
        assert_eq!(rows_affected("CREATE TABLE"), None);
        assert_eq!(rows_affected("BEGIN"), None);
        assert_eq!(rows_affected("SELECT"), None);
        assert_eq!(rows_affected("SELECT many"), None);
        assert_eq!(rows_affected("SELECT 18446744073709551616"), None);
        assert_eq!(rows_affected("INSERT 1"), None);
        assert_eq!(rows_affected(""), None);
    }

    fn assert_protocol_bug<T: std::fmt::Debug>(result: Result<T>, expected: &str) {
        assert!(
            matches!(&result, Err(Error::ProtocolBug(message)) if message == expected),
            "expected ProtocolBug({expected:?}), got {result:?}"
        );
    }

    fn field_description(name: &str, type_oid: Oid) -> Vec<u8> {
        let mut bytes = name.as_bytes().to_vec();
        bytes.push(0);
        bytes.extend_from_slice(&0u32.to_be_bytes());
        bytes.extend_from_slice(&0i16.to_be_bytes());
        bytes.extend_from_slice(&type_oid.get().to_be_bytes());
        bytes.extend_from_slice(&4i16.to_be_bytes());
        bytes.extend_from_slice(&(-1i32).to_be_bytes());
        bytes.extend_from_slice(&1u16.to_be_bytes());
        bytes
    }

    #[test]
    fn row_description_parses_fields() {
        let mut payload = 2u16.to_be_bytes().to_vec();
        payload.extend(field_description("id", oid::INT4));
        payload.extend(field_description("name", oid::TEXT));

        let description = RowDescription::parse(&payload).unwrap();
        let fields = description.fields();
        assert_eq!(fields.len(), 2);
        assert_eq!((fields[0].name, fields[0].type_oid()), ("id", oid::INT4));
        assert_eq!((fields[1].name, fields[1].type_oid()), ("name", oid::TEXT));
    }

    #[test]
    fn row_description_rejects_missing_field_count() {
        for payload in [&[][..], &[0]] {
            assert_protocol_bug(
                RowDescription::parse(payload),
                "RowDescription: missing field count",
            );
        }
    }

    #[test]
    fn row_description_rejects_truncated_field_description() {
        let mut payload = 1u16.to_be_bytes().to_vec();
        payload.extend(field_description("id", oid::INT4));
        payload.pop();
        assert_protocol_bug(
            RowDescription::parse(&payload),
            "RowDescription: truncated field description",
        );
    }

    #[test]
    fn row_description_rejects_more_fields_than_present() {
        let mut payload = 2u16.to_be_bytes().to_vec();
        payload.extend(field_description("id", oid::INT4));
        assert!(matches!(
            RowDescription::parse(&payload),
            Err(Error::ProtocolBug(_))
        ));
    }

    #[test]
    fn data_row_rejects_missing_column_count() {
        for payload in [&[][..], &[0]] {
            assert_protocol_bug(DataRow::parse(payload), "DataRow: missing column count");
        }
    }

    #[test]
    fn data_row_keeps_columns_after_count() {
        let row = DataRow::parse(&[0, 1, 255, 255, 255, 255]).unwrap();
        assert_eq!(row.len(), 1);
        assert_eq!(row.raw_data(), [255, 255, 255, 255]);
    }

    fn assert_malformed(
        result: core::result::Result<Option<&[u8]>, ConversionReason>,
        expected: &str,
    ) {
        assert!(
            matches!(&result, Err(ConversionReason::Malformed(message)) if *message == expected),
            "expected Malformed({expected:?}), got {result:?}"
        );
    }

    #[test]
    fn data_row_reader_reads_values_and_nulls_in_order() {
        let payload = [
            0, 4, 0, 0, 0, 2, b'h', b'i', 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 1, 0,
        ];
        let row = DataRow::parse(&payload).unwrap();
        let mut reader = row.reader();
        assert_eq!(reader.read_value().unwrap(), Some(&b"hi"[..]));
        assert_eq!(reader.read_value().unwrap(), None);
        assert_eq!(reader.read_value().unwrap(), Some(&[][..]));
        assert_eq!(reader.read_value().unwrap(), Some(&[0][..]));
        assert_malformed(reader.read_value(), "DataRow: missing value");
    }

    #[test]
    fn data_row_reader_rejects_missing_value() {
        for payload in [
            &[0, 1][..],
            &[0, 1, 0],
            &[0, 1, 0, 0],
            &[0, 1, 0, 0, 0],
            &[0, 1, 255, 255, 255],
        ] {
            let row = DataRow::parse(payload).unwrap();
            assert_malformed(row.reader().read_value(), "DataRow: missing value");
        }
    }

    #[test]
    fn data_row_reader_rejects_missing_value_after_last_value() {
        let row = DataRow::parse(&[0, 2, 255, 255, 255, 255]).unwrap();
        let mut reader = row.reader();
        assert_eq!(reader.read_value().unwrap(), None);
        assert_malformed(reader.read_value(), "DataRow: missing value");
    }

    #[test]
    fn data_row_reader_rejects_negative_length_other_than_null() {
        for length in [-2i32, -3, i32::MIN] {
            let mut payload = 1u16.to_be_bytes().to_vec();
            payload.extend_from_slice(&length.to_be_bytes());
            payload.extend_from_slice(&[0; 8]);
            let row = DataRow::parse(&payload).unwrap();
            assert_malformed(row.reader().read_value(), "DataRow: invalid value length");
        }
    }

    #[test]
    fn data_row_reader_rejects_negative_length_after_valid_value() {
        let row = DataRow::parse(&[0, 2, 0, 0, 0, 1, 7, 255, 255, 255, 254]).unwrap();
        let mut reader = row.reader();
        assert_eq!(reader.read_value().unwrap(), Some(&[7][..]));
        assert_malformed(reader.read_value(), "DataRow: invalid value length");
    }

    #[test]
    fn data_row_reader_rejects_truncated_value() {
        for (length, value) in [
            (1i32, &[][..]),
            (5, &[1, 2, 3, 4]),
            (i32::MAX, &[1, 2, 3, 4]),
        ] {
            let mut payload = 1u16.to_be_bytes().to_vec();
            payload.extend_from_slice(&length.to_be_bytes());
            payload.extend_from_slice(value);
            let row = DataRow::parse(&payload).unwrap();
            assert_malformed(row.reader().read_value(), "DataRow: truncated value");
        }
    }

    #[test]
    fn data_row_reader_rejects_truncated_value_after_null() {
        let row = DataRow::parse(&[0, 2, 255, 255, 255, 255, 0, 0, 0, 3, 1, 2]).unwrap();
        let mut reader = row.reader();
        assert_eq!(reader.read_value().unwrap(), None);
        assert_malformed(reader.read_value(), "DataRow: truncated value");
    }

    #[test]
    fn data_row_get_reads_value_by_index() {
        let payload = [
            0, 3, 0, 0, 0, 1, b'a', 255, 255, 255, 255, 0, 0, 0, 2, b'b', b'c',
        ];
        let row = DataRow::parse(&payload).unwrap();
        assert_eq!(row.get(0).unwrap(), Some(&b"a"[..]));
        assert_eq!(row.get(1).unwrap(), None);
        assert_eq!(row.get(2).unwrap(), Some(&b"bc"[..]));
        assert_eq!(row.get(0).unwrap(), Some(&b"a"[..]));
        assert_malformed(row.get(3), "DataRow: missing value");
        assert_malformed(row.get(usize::MAX), "DataRow: missing value");
    }

    #[test]
    fn data_row_get_rejects_malformed_value_before_index() {
        let row = DataRow::parse(&[0, 3, 0, 0, 0, 1, 7, 255, 255, 255, 254, 0, 0, 0, 0]).unwrap();
        assert_eq!(row.get(0).unwrap(), Some(&[7][..]));
        assert_malformed(row.get(1), "DataRow: invalid value length");
        assert_malformed(row.get(2), "DataRow: invalid value length");

        let truncated_row = DataRow::parse(&[0, 2, 0, 0, 0, 9, 7, 0, 0, 0, 0]).unwrap();
        assert_malformed(truncated_row.get(0), "DataRow: truncated value");
        assert_malformed(truncated_row.get(1), "DataRow: truncated value");
    }
}
