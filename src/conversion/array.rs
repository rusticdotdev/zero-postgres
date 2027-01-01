#[cfg(test)]
#[path = "array_tests.rs"]
mod tests;

use arrayvec::ArrayVec;
use zerocopy::IntoBytes;

use crate::error::{ConversionReason, Error, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};
use crate::type_registry::PgTypeKind;

use super::range::fill_length_prefix;
use super::{ConnContext, FromWireValue, ToWireValue};

const MAX_DIMENSIONS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PgArray<T> {
    shape: ArrayVec<usize, MAX_DIMENSIONS>,
    start_indices: ArrayVec<i32, MAX_DIMENSIONS>,
    elements: Vec<T>,
}

impl<T> PgArray<T> {
    pub fn new(shape: &[usize], start_indices: &[i32], elements: Vec<T>) -> Result<Self, Error> {
        let ndim = shape.len();
        let shape = ArrayVec::try_from(shape).map_err(|_unhelpful_err| {
            Error::InvalidUsage(format!(
                "array has {ndim} dimensions, but PostgreSQL allows at most {MAX_DIMENSIONS}"
            ))
        })?;
        let start_index_count = start_indices.len();
        let start_indices = ArrayVec::try_from(start_indices)
            .ok()
            .filter(|_start_indices| start_index_count == ndim)
            .ok_or_else(|| {
                Error::InvalidUsage(format!(
                    "array has {ndim} dimensions, but {start_index_count} start indices"
                ))
            })?;
        let mut element_count = usize::from(ndim != 0);
        for (&axis_length, &start_index) in shape.iter().zip(&start_indices) {
            let upper_bound_fits = i32::try_from(axis_length)
                .ok()
                .and_then(|axis_length| start_index.checked_add(axis_length.saturating_sub(1)))
                .is_some();
            if !upper_bound_fits {
                return Err(Error::InvalidUsage(format!(
                    "array dimension of length {axis_length} with start index {start_index} has an upper bound beyond i32"
                )));
            }
            element_count = element_count.checked_mul(axis_length).ok_or_else(|| {
                Error::InvalidUsage("array dimensions multiply beyond usize".into())
            })?;
        }
        if element_count != elements.len() {
            return Err(Error::InvalidUsage(format!(
                "array dimensions hold {element_count} elements, but {} elements are given",
                elements.len()
            )));
        }
        Ok(Self {
            shape,
            start_indices,
            elements,
        })
    }

    pub fn shape(&self) -> &[usize] {
        &self.shape
    }

    pub fn start_indices(&self) -> &[i32] {
        &self.start_indices
    }

    pub fn elements(&self) -> &[T] {
        &self.elements
    }

    pub fn into_elements(self) -> Vec<T> {
        self.elements
    }
}

macro_rules! array_oids {
    ($($element:ident => $array:ident,)+) => {
        const fn array_oid_for_element(element_oid: Oid) -> Option<Oid> {
            match element_oid {
                $(oid::$element => Some(oid::$array),)+
                _ => None,
            }
        }

        const fn element_oid_of_array(array_oid: Oid) -> Option<Oid> {
            match array_oid {
                $(oid::$array => Some(oid::$element),)+
                _ => None,
            }
        }
    };
}

array_oids! {
    BOOL => BOOL_ARRAY,
    BYTEA => BYTEA_ARRAY,
    CHAR => CHAR_ARRAY,
    NAME => NAME_ARRAY,
    INT8 => INT8_ARRAY,
    INT2 => INT2_ARRAY,
    INT4 => INT4_ARRAY,
    TEXT => TEXT_ARRAY,
    JSON => JSON_ARRAY,
    XML => XML_ARRAY,
    CIDR => CIDR_ARRAY,
    FLOAT4 => FLOAT4_ARRAY,
    FLOAT8 => FLOAT8_ARRAY,
    MACADDR8 => MACADDR8_ARRAY,
    MONEY => MONEY_ARRAY,
    MACADDR => MACADDR_ARRAY,
    INET => INET_ARRAY,
    BPCHAR => BPCHAR_ARRAY,
    VARCHAR => VARCHAR_ARRAY,
    DATE => DATE_ARRAY,
    TIME => TIME_ARRAY,
    TIMESTAMP => TIMESTAMP_ARRAY,
    TIMESTAMPTZ => TIMESTAMPTZ_ARRAY,
    INTERVAL => INTERVAL_ARRAY,
    BIT => BIT_ARRAY,
    VARBIT => VARBIT_ARRAY,
    NUMERIC => NUMERIC_ARRAY,
    UUID => UUID_ARRAY,
    JSONB => JSONB_ARRAY,
    INT4RANGE => INT4RANGE_ARRAY,
    TSRANGE => TSRANGE_ARRAY,
    TSTZRANGE => TSTZRANGE_ARRAY,
    DATERANGE => DATERANGE_ARRAY,
    INT8RANGE => INT8RANGE_ARRAY,
    JSONPATH => JSONPATH_ARRAY,
}

#[cold]
#[inline(never)]
fn element_of_registered_array(array_oid: Oid, context: &ConnContext) -> Option<(Oid, u8)> {
    match context.registry().get(array_oid)?.kind {
        PgTypeKind::Array { element, delimiter } => Some((element, delimiter)),
        _ => None,
    }
}

fn element_oid_and_delimiter_of_array(array_oid: Oid, context: &ConnContext) -> Option<(Oid, u8)> {
    match element_oid_of_array(array_oid) {
        Some(element_oid) => Some((element_oid, b',')),
        None => element_of_registered_array(array_oid, context),
    }
}

// ─── Encoding ────────────────────────────────────────────────────────────────

fn encode_header_and_elements<T: ToWireValue>(
    array: &PgArray<T>,
    element_oid: Oid,
    buf: &mut Vec<u8>,
    context: &ConnContext,
) -> Result<(), ValueEncodeError> {
    buf.extend_from_slice(&(array.shape.len() as i32).to_be_bytes());
    let has_null_position = buf.len();
    buf.extend_from_slice(&0_i32.to_be_bytes());
    buf.extend_from_slice(element_oid.as_bytes());
    for (&axis_length, &start_index) in array.shape.iter().zip(&array.start_indices) {
        buf.extend_from_slice(&(axis_length as i32).to_be_bytes());
        buf.extend_from_slice(&start_index.to_be_bytes());
    }
    let element_root_oid = context.registry().root_oid(element_oid);
    let mut has_null = false;
    for element in &array.elements {
        let element_position = buf.len();
        element.encode(element_root_oid, buf, context)?;
        has_null |= buf
            .get(element_position..)
            .is_some_and(|encoded| encoded.starts_with(&(-1_i32).to_be_bytes()));
    }
    if let Some(has_null_bytes) = buf.get_mut(has_null_position..has_null_position + 4) {
        has_null_bytes.copy_from_slice(&i32::from(has_null).to_be_bytes());
    }
    Ok(())
}

impl<T: ToWireValue> ToWireValue for PgArray<T> {
    fn natural_oid(context: &ConnContext) -> Option<Oid> {
        array_oid_for_element(T::natural_oid(context)?)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        let (element_oid, _delimiter) = element_oid_and_delimiter_of_array(target_oid, context)
            .ok_or_else(|| ValueEncodeError::type_mismatch::<Self>(target_oid))?;
        let length_position = buf.len();
        buf.extend_from_slice(&0_i32.to_be_bytes());
        if let Err(error) = encode_header_and_elements(self, element_oid, buf, context) {
            buf.truncate(length_position);
            return Err(error);
        }
        fill_length_prefix(buf, length_position);
        Ok(())
    }
}

// ─── Decoding ────────────────────────────────────────────────────────────────

fn take_4_bytes(unread: &mut &[u8]) -> Result<[u8; 4], ConversionReason> {
    let (taken, rest) = unread
        .split_first_chunk::<4>()
        .ok_or_else(|| ConversionReason::Malformed("array is truncated"))?;
    *unread = rest;
    Ok(*taken)
}

fn array_from_binary<'a, T: FromWireValue<'a>>(
    oid: Oid,
    bytes: &'a [u8],
    context: &ConnContext,
) -> Result<PgArray<T>, ValueDecodeError> {
    let malformed = |message: &'static str| ValueDecodeError::malformed::<PgArray<T>>(oid, message);
    let truncated = |reason| ValueDecodeError::new::<PgArray<T>>(oid, reason);
    let (expected_element_oid, _delimiter) = element_oid_and_delimiter_of_array(oid, context)
        .ok_or_else(|| ValueDecodeError::type_mismatch::<PgArray<T>>(oid))?;
    let mut unread = bytes;
    let ndim = usize::try_from(i32::from_be_bytes(
        take_4_bytes(&mut unread).map_err(truncated)?,
    ))
    .ok()
    .filter(|ndim| *ndim <= MAX_DIMENSIONS)
    .ok_or_else(|| malformed("array has an invalid number of dimensions"))?;
    let _has_null = take_4_bytes(&mut unread).map_err(truncated)?;
    let element_oid = Oid::new(u32::from_be_bytes(
        take_4_bytes(&mut unread).map_err(truncated)?,
    ));
    if element_oid != expected_element_oid {
        return Err(malformed("array elements have an unexpected oid"));
    }

    let mut shape = ArrayVec::new();
    let mut start_indices = ArrayVec::new();
    let mut element_count = usize::from(ndim != 0);
    for _ in 0..ndim {
        let axis_length = usize::try_from(i32::from_be_bytes(
            take_4_bytes(&mut unread).map_err(truncated)?,
        ))
        .map_err(|_unhelpful_err| malformed("array has a negative dimension"))?;
        shape.push(axis_length);
        start_indices.push(i32::from_be_bytes(
            take_4_bytes(&mut unread).map_err(truncated)?,
        ));
        element_count = element_count
            .checked_mul(axis_length)
            .ok_or_else(|| malformed("array dimensions multiply beyond usize"))?;
    }
    if element_count > unread.len() / 4 {
        return Err(malformed("array is truncated"));
    }

    let element_root_oid = context.registry().root_oid(element_oid);
    let mut elements = Vec::with_capacity(element_count);
    for _ in 0..element_count {
        let length = i32::from_be_bytes(take_4_bytes(&mut unread).map_err(truncated)?);
        let element = if length == -1 {
            T::from_null(element_root_oid)?
        } else {
            let (value, rest) = usize::try_from(length)
                .ok()
                .and_then(|length| unread.split_at_checked(length))
                .ok_or_else(|| malformed("array element is truncated"))?;
            unread = rest;
            T::from_binary(element_root_oid, value, context)?
        };
        elements.push(element);
    }
    if !unread.is_empty() {
        return Err(malformed("array has trailing bytes"));
    }
    Ok(PgArray {
        shape,
        start_indices,
        elements,
    })
}

// Text sent by PostgreSQL for an array (`array_out`):
//
//   array     \{\}|(<bound>{n}=)?<nested n>, n = 1..6
//   bound     \[<int>:<int>\], lower:upper, sent only when a lower bound is not 1
//   int       0|-?[1-9]\d*
//   nested k  \{<nested k-1>(<delim><nested k-1>)*\}, same item count at the same depth
//   nested 0  NULL|<bare>|"<quoted>"
//   bare      [^{}"\\ \t\n\v\f\r<delim>]+, never `NULL` in any case
//   quoted    ([^"\\]|\\["\\])*, never an element that fits <bare>
//   delim     `pg_type.typdelim` of the element type

const NO_CLOSING_QUOTE: &str = "array element has no closing quote";

const fn requires_quotes(byte: u8, delimiter: u8) -> bool {
    (byte == delimiter)
        | (byte == b'{')
        | (byte == b'}')
        | (byte == b'"')
        | (byte == b'\\')
        | (byte == b' ')
        | (byte.wrapping_sub(b'\t') <= b'\r' - b'\t')
}

#[inline]
fn position_requiring_quotes(bytes: &[u8], delimiter: u8) -> Option<usize> {
    let (blocks, rest) = bytes.as_chunks::<16>();
    for (index, block) in blocks.iter().enumerate() {
        let found = block.map(|byte| u8::from(requires_quotes(byte, delimiter)));
        let found = u128::from_le_bytes(found);
        if found != 0 {
            return Some(index * 16 + found.trailing_zeros() as usize / 8);
        }
    }
    rest.iter()
        .position(|&byte| requires_quotes(byte, delimiter))
        .map(|position| blocks.len() * 16 + position)
}

enum ElementText<'text> {
    Null,
    Borrowed(&'text [u8]),
    Unescaped,
}

struct ArrayTextReader<'text> {
    unread: &'text [u8],
    delimiter: u8,
    start_indices: ArrayVec<i32, MAX_DIMENSIONS>,
    axis_lengths: [usize; MAX_DIMENSIONS],
    item_counts: [usize; MAX_DIMENSIONS],
    unescaped: Vec<u8>,
}

impl<'text> ArrayTextReader<'text> {
    fn new(text: &'text [u8], delimiter: u8) -> Result<Self, &'static str> {
        let mut unread = text;
        let mut start_indices = ArrayVec::new();
        let mut axis_lengths = [0; MAX_DIMENSIONS];
        if text.starts_with(b"[") {
            for axis_length in &mut axis_lengths {
                let Some(bound) = unread.strip_prefix(b"[") else {
                    break;
                };
                unread = bound;
                let lower = take_bound(&mut unread, b':')?;
                let upper = take_bound(&mut unread, b']')?;
                *axis_length = usize::try_from(i64::from(upper) - i64::from(lower) + 1)
                    .ok()
                    .filter(|length| *length != 0)
                    .ok_or("array upper bound is below its lower bound")?;
                start_indices.push(lower);
            }
            unread = unread
                .strip_prefix(b"=")
                .ok_or("array bounds are not followed by =")?;
            if start_indices.iter().all(|&start_index| start_index == 1) {
                return Err("array has bounds although every lower bound is 1");
            }
        }
        let ndim = unread.iter().take_while(|&&byte| byte == b'{').count();
        if start_indices.is_empty() {
            start_indices.extend(core::iter::repeat_n(1, ndim.min(MAX_DIMENSIONS)));
        }
        if ndim == 0 {
            return Err("array has no opening {");
        }
        if ndim > MAX_DIMENSIONS {
            return Err("array has too many dimensions");
        }
        if ndim != start_indices.len() {
            return Err("array bounds do not match its dimensions");
        }
        Ok(Self {
            unread: &unread[ndim..],
            delimiter,
            start_indices,
            axis_lengths,
            item_counts: [0; MAX_DIMENSIONS],
            unescaped: Vec::new(),
        })
    }

    #[inline(always)]
    fn read_element(&mut self) -> Result<ElementText<'text>, &'static str> {
        if let Some(quoted) = self.unread.strip_prefix(b"\"") {
            return self.read_quoted_element(quoted);
        }
        let length =
            position_requiring_quotes(self.unread, self.delimiter).unwrap_or(self.unread.len());
        let (bare, rest) = self.unread.split_at(length);
        self.unread = rest;
        match bare {
            b"" => Err("array element is missing"),
            b"NULL" => Ok(ElementText::Null),
            _ if bare.eq_ignore_ascii_case(b"NULL") => {
                Err("array element NULL is not in upper case")
            }
            _ => Ok(ElementText::Borrowed(bare)),
        }
    }

    #[inline(always)]
    fn read_quoted_element(
        &mut self,
        quoted: &'text [u8],
    ) -> Result<ElementText<'text>, &'static str> {
        let length = memchr::memchr2(b'"', b'\\', quoted).ok_or(NO_CLOSING_QUOTE)?;
        let (value, rest) = quoted.split_at(length);
        let Some(after_closing_quote) = rest.strip_prefix(b"\"") else {
            return self.unescape_quoted_element(quoted, length);
        };
        self.unread = after_closing_quote;
        let is_bare = position_requiring_quotes(quoted, self.delimiter) == Some(length)
            && !value.is_empty()
            && !value.eq_ignore_ascii_case(b"NULL");
        if is_bare {
            return Err("array element is quoted without need");
        }
        Ok(ElementText::Borrowed(value))
    }

    fn unescape_quoted_element(
        &mut self,
        quoted: &'text [u8],
        first_backslash: usize,
    ) -> Result<ElementText<'text>, &'static str> {
        self.unescaped.clear();
        let mut unread = quoted;
        let mut special = first_backslash;
        loop {
            let (run, rest) = unread.split_at(special);
            self.unescaped.extend_from_slice(run);
            match rest {
                [b'"', after_closing_quote @ ..] => {
                    self.unread = after_closing_quote;
                    return Ok(ElementText::Unescaped);
                }
                [_backslash, b'"' | b'\\', after_escaped @ ..] => {
                    special =
                        1 + memchr::memchr2(b'"', b'\\', after_escaped).ok_or(NO_CLOSING_QUOTE)?;
                    unread = &rest[1..];
                }
                [_backslash, _, ..] => {
                    return Err("array element has a backslash before an ordinary character");
                }
                _ => return Err(NO_CLOSING_QUOTE),
            }
        }
    }

    #[inline(always)]
    fn move_to_next_element(&mut self) -> Result<bool, &'static str> {
        self.item_counts[self.start_indices.len() - 1] += 1;
        match self.unread.split_first() {
            Some((&byte, rest)) if byte == self.delimiter => {
                self.unread = rest;
                Ok(true)
            }
            _ => self.leave_sub_arrays(),
        }
    }

    fn leave_sub_arrays(&mut self) -> Result<bool, &'static str> {
        let ndim = self.start_indices.len();
        for axis in (0..ndim).rev() {
            match self.unread.split_first() {
                Some((b'}', rest)) => self.unread = rest,
                Some((&byte, rest)) if byte == self.delimiter => {
                    let opening_braces = &b"{{{{{{"[..ndim - 1 - axis];
                    self.unread = rest
                        .strip_prefix(opening_braces)
                        .ok_or("array has an element in place of a sub-array")?;
                    return Ok(true);
                }
                Some(_) => return Err("array items are not separated by a delimiter"),
                None => return Err("array has no closing }"),
            }
            let item_count = core::mem::take(&mut self.item_counts[axis]);
            let axis_length = &mut self.axis_lengths[axis];
            if *axis_length == 0 {
                *axis_length = item_count;
            } else if *axis_length != item_count {
                return Err("array is not rectangular");
            }
            if let Some(outer_axis) = axis.checked_sub(1) {
                self.item_counts[outer_axis] += 1;
            }
        }
        if !self.unread.is_empty() {
            return Err("array has trailing bytes");
        }
        Ok(false)
    }
}

fn take_bound(unread: &mut &[u8], terminator: u8) -> Result<i32, &'static str> {
    let length = unread.iter().position(|&byte| byte == terminator);
    let (integer, rest) = length
        .and_then(|length| unread.split_at_checked(length))
        .ok_or("array bound is not terminated")?;
    *unread = &rest[1..];
    match integer {
        b"0" | [b'1'..=b'9', ..] | [b'-', b'1'..=b'9', ..] => core::str::from_utf8(integer)
            .ok()
            .and_then(|integer| integer.parse().ok()),
        _ => None,
    }
    .ok_or("array bound is not an integer")
}

fn array_from_text<'a, 'text, T: FromWireValue<'a>>(
    oid: Oid,
    text: &'text [u8],
    context: &ConnContext,
    decode_borrowed: impl Fn(Oid, &'text [u8], &ConnContext) -> Result<T, ValueDecodeError>,
) -> Result<PgArray<T>, ValueDecodeError> {
    let (element_oid, delimiter) = element_oid_and_delimiter_of_array(oid, context)
        .ok_or_else(|| ValueDecodeError::type_mismatch::<PgArray<T>>(oid))?;
    if text == b"{}" {
        return Ok(PgArray {
            shape: ArrayVec::new(),
            start_indices: ArrayVec::new(),
            elements: Vec::new(),
        });
    }
    let element_root_oid = context.registry().root_oid(element_oid);
    let malformed = |message| ValueDecodeError::malformed::<PgArray<T>>(oid, message);
    let mut reader = ArrayTextReader::new(text, delimiter).map_err(malformed)?;
    let mut elements = Vec::new();
    loop {
        let element = match reader.read_element().map_err(malformed)? {
            ElementText::Null => T::from_null(element_root_oid),
            ElementText::Borrowed(element) => decode_borrowed(element_root_oid, element, context),
            ElementText::Unescaped => T::from_text(element_root_oid, &reader.unescaped, context),
        }?;
        elements.push(element);
        if !reader.move_to_next_element().map_err(malformed)? {
            break;
        }
    }
    let mut shape = ArrayVec::from(reader.axis_lengths);
    shape.truncate(reader.start_indices.len());
    Ok(PgArray {
        shape,
        start_indices: reader.start_indices,
        elements,
    })
}

impl<'a, T: FromWireValue<'a>> FromWireValue<'a> for PgArray<T> {
    fn from_text(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        array_from_text(oid, bytes, context, T::from_text)
    }

    fn from_borrowed_text(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        array_from_text(oid, bytes, context, T::from_borrowed_text)
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        array_from_binary(oid, bytes, context)
    }
}
