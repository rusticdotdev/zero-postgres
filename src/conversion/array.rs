#[cfg(test)]
#[path = "array_tests.rs"]
mod tests;

use arrayvec::ArrayVec;

use crate::error::{Error, Result};
use crate::protocol::types::{Oid, oid};
use crate::type_registry::PgTypeKind;

use super::range::fill_length_prefix;
use super::{FromWireValue, ToWireValue, TypeRegistry, type_mismatch_of};

const MAX_DIMENSIONS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PgArray<T> {
    shape: ArrayVec<usize, MAX_DIMENSIONS>,
    start_indices: ArrayVec<i32, MAX_DIMENSIONS>,
    elements: Vec<T>,
}

impl<T> PgArray<T> {
    pub fn new(shape: &[usize], start_indices: &[i32], elements: Vec<T>) -> Result<Self> {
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
fn element_oid_of_registered_array(array_oid: Oid, types: &TypeRegistry) -> Option<Oid> {
    match types.get(array_oid)?.kind {
        PgTypeKind::Array { element } => Some(element),
        _ => None,
    }
}

// ─── Encoding ────────────────────────────────────────────────────────────────

fn encode_header_and_elements<T: ToWireValue>(
    array: &PgArray<T>,
    element_oid: Oid,
    buf: &mut Vec<u8>,
    types: &TypeRegistry,
) -> Result<()> {
    if element_oid == oid::NUMERIC {
        return Err(Error::Encode(
            "numeric array is not supported, because numeric elements are encoded as text".into(),
        ));
    }
    buf.extend_from_slice(&(array.shape.len() as i32).to_be_bytes());
    let has_null_position = buf.len();
    buf.extend_from_slice(&0_i32.to_be_bytes());
    buf.extend_from_slice(&element_oid.to_be_bytes());
    for (&axis_length, &start_index) in array.shape.iter().zip(&array.start_indices) {
        buf.extend_from_slice(&(axis_length as i32).to_be_bytes());
        buf.extend_from_slice(&start_index.to_be_bytes());
    }
    let mut has_null = false;
    for element in &array.elements {
        let element_position = buf.len();
        element.encode(element_oid, buf, types)?;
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
    fn natural_oid(types: &TypeRegistry) -> Option<Oid> {
        array_oid_for_element(T::natural_oid(types)?)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, types: &TypeRegistry) -> Result<()> {
        let Some(element_oid) = element_oid_of_array(target_oid)
            .or_else(|| element_oid_of_registered_array(target_oid, types))
        else {
            return Err(type_mismatch_of::<Self>(target_oid, types));
        };
        let length_position = buf.len();
        buf.extend_from_slice(&0_i32.to_be_bytes());
        if let Err(error) = encode_header_and_elements(self, element_oid, buf, types) {
            buf.truncate(length_position);
            return Err(error);
        }
        fill_length_prefix(buf, length_position);
        Ok(())
    }
}

// ─── Decoding ────────────────────────────────────────────────────────────────

fn take_4_bytes(unread: &mut &[u8]) -> Result<[u8; 4]> {
    let (taken, rest) = unread
        .split_first_chunk::<4>()
        .ok_or_else(|| Error::Decode("array is truncated".into()))?;
    *unread = rest;
    Ok(*taken)
}

fn array_from_binary<'a, T: FromWireValue<'a>>(
    oid: Oid,
    bytes: &'a [u8],
    types: &TypeRegistry,
) -> Result<PgArray<T>> {
    let expected_element_oid = element_oid_of_array(oid)
        .or_else(|| element_oid_of_registered_array(oid, types))
        .ok_or_else(|| Error::Decode(format!("cannot decode oid {} as array", oid)))?;
    let mut unread = bytes;
    let ndim = usize::try_from(i32::from_be_bytes(take_4_bytes(&mut unread)?))
        .ok()
        .filter(|ndim| *ndim <= MAX_DIMENSIONS)
        .ok_or_else(|| Error::Decode("array has an invalid number of dimensions".into()))?;
    let _has_null = take_4_bytes(&mut unread)?;
    let element_oid = Oid::from_be_bytes(take_4_bytes(&mut unread)?);
    if element_oid != expected_element_oid {
        return Err(Error::Decode(format!(
            "array of oid {} has elements of oid {}, but oid {} is expected",
            oid, element_oid, expected_element_oid
        )));
    }

    let mut shape = ArrayVec::new();
    let mut start_indices = ArrayVec::new();
    let mut element_count = usize::from(ndim != 0);
    for _ in 0..ndim {
        let axis_length = usize::try_from(i32::from_be_bytes(take_4_bytes(&mut unread)?))
            .map_err(|_unhelpful_err| Error::Decode("array has a negative dimension".into()))?;
        shape.push(axis_length);
        start_indices.push(i32::from_be_bytes(take_4_bytes(&mut unread)?));
        element_count = element_count
            .checked_mul(axis_length)
            .ok_or_else(|| Error::Decode("array dimensions multiply beyond usize".into()))?;
    }
    if element_count > unread.len() / 4 {
        return Err(Error::Decode("array is truncated".into()));
    }

    let mut elements = Vec::with_capacity(element_count);
    for _ in 0..element_count {
        let length = i32::from_be_bytes(take_4_bytes(&mut unread)?);
        let element = if length == -1 {
            T::from_null()?
        } else {
            let (value, rest) = usize::try_from(length)
                .ok()
                .and_then(|length| unread.split_at_checked(length))
                .ok_or_else(|| Error::Decode("array element is truncated".into()))?;
            unread = rest;
            T::from_binary(element_oid, value, types)?
        };
        elements.push(element);
    }
    if !unread.is_empty() {
        return Err(Error::Decode(format!(
            "array has {} trailing bytes",
            unread.len()
        )));
    }
    Ok(PgArray {
        shape,
        start_indices,
        elements,
    })
}

fn take_start_indices_from_text(unread: &mut &[u8]) -> Result<([i32; MAX_DIMENSIONS], usize)> {
    let mut start_indices = [0; MAX_DIMENSIONS];
    let mut start_index_count = 0;
    while let Some(after_bracket) = unread.strip_prefix(b"[") {
        let (start_index, rest) = memchr::memchr(b':', after_bracket)
            .and_then(|colon| after_bracket.split_at_checked(colon))
            .ok_or_else(|| Error::Decode("array bounds have no colon".into()))?;
        let stored = start_indices
            .get_mut(start_index_count)
            .ok_or_else(|| Error::Decode("array has too many dimensions".into()))?;
        *stored = core::str::from_utf8(start_index)
            .ok()
            .and_then(|start_index| start_index.parse().ok())
            .ok_or_else(|| Error::Decode("array start index is not an integer".into()))?;
        start_index_count += 1;
        *unread = memchr::memchr(b']', rest)
            .and_then(|closing_bracket| rest.get(closing_bracket + 1..))
            .ok_or_else(|| Error::Decode("array bounds have no closing bracket".into()))?;
    }
    if start_index_count != 0 {
        *unread = unread
            .strip_prefix(b"=")
            .ok_or_else(|| Error::Decode("array bounds are not followed by =".into()))?;
    }
    Ok((start_indices, start_index_count))
}

fn take_element_from_text<'a, T: FromWireValue<'a>>(
    element_oid: Oid,
    unread: &mut &'a [u8],
    types: &TypeRegistry,
) -> Result<T> {
    if let Some(quoted) = unread.strip_prefix(b"\"") {
        let (value, rest) = memchr::memchr(b'"', quoted)
            .and_then(|closing_quote| quoted.split_at_checked(closing_quote))
            .ok_or_else(|| Error::Decode("array element has no closing quote".into()))?;
        if memchr::memchr(b'\\', value).is_some() {
            return Err(Error::Decode(
                "array element with an escaped character is not supported".into(),
            ));
        }
        *unread = rest.get(1..).unwrap_or_default();
        return T::from_text(element_oid, value, types);
    }
    let (value, rest) =
        unread.split_at(memchr::memchr2(b',', b'}', unread).unwrap_or(unread.len()));
    *unread = rest;
    if value.eq_ignore_ascii_case(b"NULL") {
        T::from_null()
    } else {
        T::from_text(element_oid, value, types)
    }
}

fn array_from_text<'a, T: FromWireValue<'a>>(
    oid: Oid,
    text: &'a [u8],
    types: &TypeRegistry,
) -> Result<PgArray<T>> {
    let element_oid = element_oid_of_array(oid)
        .or_else(|| element_oid_of_registered_array(oid, types))
        .ok_or_else(|| Error::Decode(format!("cannot decode oid {} as array", oid)))?;
    let mut unread = text;
    let (mut start_indices, start_index_count) = take_start_indices_from_text(&mut unread)?;

    let mut ndim = 0;
    let mut depth = 0;
    let mut shape = [0; MAX_DIMENSIONS];
    let mut axis_length_is_known = [false; MAX_DIMENSIONS];
    let mut item_counts = [0_usize; MAX_DIMENSIONS];
    let mut elements = Vec::new();
    loop {
        match unread.split_first() {
            Some((b'{', rest)) => {
                *item_counts
                    .get_mut(depth)
                    .ok_or_else(|| Error::Decode("array has too many dimensions".into()))? = 0;
                depth += 1;
                ndim = ndim.max(depth);
                unread = rest;
            }
            Some((b'}', rest)) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| Error::Decode("array has an unmatched }".into()))?;
                let item_count = item_counts.get(depth).copied().unwrap_or_default();
                if let (Some(axis_length), Some(is_known)) =
                    (shape.get_mut(depth), axis_length_is_known.get_mut(depth))
                {
                    if *is_known && *axis_length != item_count {
                        return Err(Error::Decode("array is not rectangular".into()));
                    }
                    *axis_length = item_count;
                    *is_known = true;
                }
                unread = rest;
                let Some(parent_depth) = depth.checked_sub(1) else {
                    break;
                };
                if let Some(parent_item_count) = item_counts.get_mut(parent_depth) {
                    *parent_item_count += 1;
                }
            }
            Some((b',', rest)) => unread = rest,
            Some(_) => {
                let item_count = depth
                    .checked_sub(1)
                    .and_then(|element_depth| item_counts.get_mut(element_depth))
                    .ok_or_else(|| Error::Decode("array has no opening {".into()))?;
                *item_count += 1;
                elements.push(take_element_from_text(element_oid, &mut unread, types)?);
            }
            None => return Err(Error::Decode("array has no closing }".into())),
        }
    }
    if !unread.is_empty() {
        return Err(Error::Decode(format!(
            "array has {} trailing bytes",
            unread.len()
        )));
    }

    if elements.is_empty() {
        return Ok(PgArray {
            shape: ArrayVec::new(),
            start_indices: ArrayVec::new(),
            elements,
        });
    }
    if start_index_count == 0 {
        for start_index in start_indices.iter_mut().take(ndim) {
            *start_index = 1;
        }
    } else if start_index_count != ndim {
        return Err(Error::Decode(format!(
            "array has {ndim} dimensions, but {start_index_count} bounds"
        )));
    }
    let mut shape = ArrayVec::from(shape);
    shape.truncate(ndim);
    let mut start_indices = ArrayVec::from(start_indices);
    start_indices.truncate(ndim);
    Ok(PgArray {
        shape,
        start_indices,
        elements,
    })
}

impl<'a, T: FromWireValue<'a>> FromWireValue<'a> for PgArray<T> {
    fn from_text(oid: Oid, bytes: &'a [u8], types: &TypeRegistry) -> Result<Self> {
        array_from_text(oid, bytes, types)
    }

    fn from_binary(oid: Oid, bytes: &'a [u8], types: &TypeRegistry) -> Result<Self> {
        array_from_binary(oid, bytes, types)
    }
}
