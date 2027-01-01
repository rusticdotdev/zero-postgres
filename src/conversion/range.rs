#[cfg(test)]
#[path = "range_tests.rs"]
mod tests;

use core::ops::{Bound, Range, RangeFrom, RangeInclusive, RangeTo, RangeToInclusive};

use crate::error::{ConversionReason, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::{Oid, oid};
use crate::type_registry::PgTypeKind;

use super::byte_search::position_of_byte;
use super::{ConnContext, FromWireValue, ToWireValue};

const FLAG_EMPTY: u8 = 0x01;
const FLAG_LOWER_INCLUDED: u8 = 0x02;
const FLAG_UPPER_INCLUDED: u8 = 0x04;
const FLAG_LOWER_UNBOUNDED: u8 = 0x08;
const FLAG_UPPER_UNBOUNDED: u8 = 0x10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PgRange<T> {
    Empty,
    NonEmpty { lower: Bound<T>, upper: Bound<T> },
}

impl<T> PgRange<T> {
    pub const fn full() -> Self {
        Self::NonEmpty {
            lower: Bound::Unbounded,
            upper: Bound::Unbounded,
        }
    }
}

const fn range_oid_for_element(element_oid: Oid) -> Option<Oid> {
    match element_oid {
        oid::INT2 | oid::INT4 => Some(oid::INT4RANGE),
        oid::INT8 => Some(oid::INT8RANGE),
        oid::DATE => Some(oid::DATERANGE),
        oid::TIMESTAMP => Some(oid::TSRANGE),
        oid::TIMESTAMPTZ => Some(oid::TSTZRANGE),
        _ => None,
    }
}

const fn element_oid_of_range(range_oid: Oid) -> Option<Oid> {
    match range_oid {
        oid::INT4RANGE => Some(oid::INT4),
        oid::INT8RANGE => Some(oid::INT8),
        oid::DATERANGE => Some(oid::DATE),
        oid::TSRANGE => Some(oid::TIMESTAMP),
        oid::TSTZRANGE => Some(oid::TIMESTAMPTZ),
        _ => None,
    }
}

#[cold]
#[inline(never)]
fn element_root_oid_of_registered_range(range_oid: Oid, context: &ConnContext) -> Option<Oid> {
    match context.registry().get(range_oid)?.kind {
        PgTypeKind::Range { subtype } => Some(context.registry().root_oid(subtype)),
        _ => None,
    }
}

// ─── Encoding ────────────────────────────────────────────────────────────────

pub(super) fn fill_length_prefix(buf: &mut [u8], length_position: usize) {
    let length = buf.len() - length_position - 4;
    if let Some(length_bytes) = buf.get_mut(length_position..length_position + 4) {
        length_bytes.copy_from_slice(&(length as i32).to_be_bytes());
    }
}

fn encode_bound_value<Target: ?Sized, T: ToWireValue>(
    bound: Bound<&T>,
    target_oid: Oid,
    element_oid: Oid,
    buf: &mut Vec<u8>,
    context: &ConnContext,
) -> Result<(), ValueEncodeError> {
    let (Bound::Included(value) | Bound::Excluded(value)) = bound else {
        return Ok(());
    };
    let value_position = buf.len();
    value.encode(element_oid, buf, context)?;
    if buf
        .get(value_position..)
        .is_some_and(|encoded| encoded.starts_with(&(-1_i32).to_be_bytes()))
    {
        return Err(ValueEncodeError::new::<Target>(
            target_oid,
            ConversionReason::UnexpectedNull,
        ));
    }
    Ok(())
}

fn is_integer_max(range_oid: Oid, encoded_bound: &[u8]) -> bool {
    match range_oid {
        oid::INT4RANGE => {
            encoded_bound.strip_prefix(&4_i32.to_be_bytes()) == Some(&i32::MAX.to_be_bytes())
        }
        oid::INT8RANGE => {
            encoded_bound.strip_prefix(&8_i32.to_be_bytes()) == Some(&i64::MAX.to_be_bytes())
        }
        _ => false,
    }
}

fn encode_flags_and_bounds<Target: ?Sized, T: ToWireValue + PartialOrd>(
    lower: Bound<&T>,
    upper: Bound<&T>,
    target_oid: Oid,
    element_oid: Oid,
    buf: &mut Vec<u8>,
    context: &ConnContext,
) -> Result<(), ValueEncodeError> {
    let lower_flag = match lower {
        Bound::Included(_) => FLAG_LOWER_INCLUDED,
        Bound::Excluded(_) => 0,
        Bound::Unbounded => FLAG_LOWER_UNBOUNDED,
    };
    let upper_flag = match upper {
        Bound::Included(_) => FLAG_UPPER_INCLUDED,
        Bound::Excluded(_) => 0,
        Bound::Unbounded => FLAG_UPPER_UNBOUNDED,
    };
    let mut server_treats_as_empty = false;
    if let (
        Bound::Included(lower_value) | Bound::Excluded(lower_value),
        Bound::Included(upper_value) | Bound::Excluded(upper_value),
    ) = (lower, upper)
    {
        if lower_value > upper_value {
            return Err(ValueEncodeError::malformed::<Target>(
                target_oid,
                "range lower bound must be less than or equal to range upper bound",
            ));
        }
        let both_included = lower_flag == FLAG_LOWER_INCLUDED && upper_flag == FLAG_UPPER_INCLUDED;
        server_treats_as_empty = lower_value == upper_value && !both_included;
    }

    buf.push(lower_flag | upper_flag);
    let lower_position = buf.len();
    encode_bound_value::<Target, T>(lower, target_oid, element_oid, buf, context)?;
    let upper_position = buf.len();
    encode_bound_value::<Target, T>(upper, target_oid, element_oid, buf, context)?;

    let (encoded_lower, encoded_upper) = buf
        .get(lower_position..)
        .unwrap_or_default()
        .split_at(upper_position - lower_position);
    let server_increments_lower = matches!(lower, Bound::Excluded(_));
    let server_increments_upper = matches!(upper, Bound::Included(_));
    if !server_treats_as_empty
        && ((server_increments_lower && is_integer_max(target_oid, encoded_lower))
            || (server_increments_upper && is_integer_max(target_oid, encoded_upper)))
    {
        return Err(ValueEncodeError::out_of_range::<Target>(
            target_oid,
            "range bound is the largest integer, so the server cannot store the range",
        ));
    }
    Ok(())
}

fn encode_range_parameter<Target: ?Sized, T: ToWireValue + PartialOrd>(
    lower: Bound<&T>,
    upper: Bound<&T>,
    target_oid: Oid,
    buf: &mut Vec<u8>,
    context: &ConnContext,
) -> Result<(), ValueEncodeError> {
    let Some(element_oid) = element_oid_of_range(target_oid)
        .or_else(|| element_root_oid_of_registered_range(target_oid, context))
    else {
        return Err(ValueEncodeError::type_mismatch::<Target>(target_oid));
    };
    let length_position = buf.len();
    buf.extend_from_slice(&0_i32.to_be_bytes());
    if let Err(error) =
        encode_flags_and_bounds::<Target, T>(lower, upper, target_oid, element_oid, buf, context)
    {
        buf.truncate(length_position);
        return Err(error);
    }
    fill_length_prefix(buf, length_position);
    Ok(())
}

fn encode_empty_range_parameter<Target: ?Sized>(
    target_oid: Oid,
    buf: &mut Vec<u8>,
    context: &ConnContext,
) -> Result<(), ValueEncodeError> {
    if element_oid_of_range(target_oid).is_none()
        && element_root_oid_of_registered_range(target_oid, context).is_none()
    {
        return Err(ValueEncodeError::type_mismatch::<Target>(target_oid));
    }
    buf.extend_from_slice(&1_i32.to_be_bytes());
    buf.push(FLAG_EMPTY);
    Ok(())
}

macro_rules! impl_range_encode {
    ($range:ident, |$value:ident| $lower:expr, $upper:expr) => {
        impl<T: ToWireValue + PartialOrd> ToWireValue for $range<T> {
            fn natural_oid(context: &ConnContext) -> Option<Oid> {
                range_oid_for_element(T::natural_oid(context)?)
            }

            fn encode(
                &self,
                target_oid: Oid,
                buf: &mut Vec<u8>,
                context: &ConnContext,
            ) -> Result<(), ValueEncodeError> {
                let $value = self;
                encode_range_parameter::<Self, T>($lower, $upper, target_oid, buf, context)
            }
        }
    };
}

impl_range_encode!(
    Range,
    |range| Bound::Included(&range.start),
    Bound::Excluded(&range.end)
);
impl_range_encode!(
    RangeFrom,
    |range| Bound::Included(&range.start),
    Bound::Unbounded
);
impl_range_encode!(
    RangeTo,
    |range| Bound::Unbounded,
    Bound::Excluded(&range.end)
);
impl_range_encode!(
    RangeToInclusive,
    |range| Bound::Unbounded,
    Bound::Included(&range.end)
);

impl<T: ToWireValue + PartialOrd> ToWireValue for RangeInclusive<T> {
    fn natural_oid(context: &ConnContext) -> Option<Oid> {
        range_oid_for_element(T::natural_oid(context)?)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        let exhausted_by_iteration = self.is_empty() && self.start() == self.end();
        if exhausted_by_iteration {
            return encode_empty_range_parameter::<Self>(target_oid, buf, context);
        }
        encode_range_parameter::<Self, T>(
            Bound::Included(self.start()),
            Bound::Included(self.end()),
            target_oid,
            buf,
            context,
        )
    }
}

impl<T: ToWireValue + PartialOrd> ToWireValue for PgRange<T> {
    fn natural_oid(context: &ConnContext) -> Option<Oid> {
        range_oid_for_element(T::natural_oid(context)?)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match self {
            PgRange::Empty => encode_empty_range_parameter::<Self>(target_oid, buf, context),
            PgRange::NonEmpty { lower, upper } => encode_range_parameter::<Self, T>(
                lower.as_ref(),
                upper.as_ref(),
                target_oid,
                buf,
                context,
            ),
        }
    }
}

// ─── Decoding ────────────────────────────────────────────────────────────────

fn take_bound_from_binary<'a, Target: ?Sized, T: FromWireValue<'a>>(
    unbounded: bool,
    included: bool,
    oid: Oid,
    element_oid: Oid,
    unread: &mut &'a [u8],
    context: &ConnContext,
) -> Result<Bound<T>, ValueDecodeError> {
    if unbounded {
        return Ok(Bound::Unbounded);
    }
    let malformed = |message: &'static str| ValueDecodeError::malformed::<Target>(oid, message);
    let (length, rest) = unread
        .split_first_chunk::<4>()
        .ok_or_else(|| malformed("range bound length is truncated"))?;
    let length = usize::try_from(i32::from_be_bytes(*length))
        .map_err(|_unhelpful_err| malformed("range bound cannot be NULL"))?;
    let (value, rest) = rest
        .split_at_checked(length)
        .ok_or_else(|| malformed("range bound value is truncated"))?;
    *unread = rest;
    let value = T::from_binary(element_oid, value, context)?;
    Ok(if included {
        Bound::Included(value)
    } else {
        Bound::Excluded(value)
    })
}

fn range_from_binary<'a, Target: ?Sized, T: FromWireValue<'a>>(
    oid: Oid,
    bytes: &'a [u8],
    context: &ConnContext,
) -> Result<PgRange<T>, ValueDecodeError> {
    let element_oid = element_oid_of_range(oid)
        .or_else(|| element_root_oid_of_registered_range(oid, context))
        .ok_or_else(|| ValueDecodeError::type_mismatch::<Target>(oid))?;
    let Some((&flags, mut unread)) = bytes.split_first() else {
        return Err(ValueDecodeError::malformed::<Target>(
            oid,
            "range flags are missing",
        ));
    };
    let range = if flags & FLAG_EMPTY != 0 {
        PgRange::Empty
    } else {
        PgRange::NonEmpty {
            lower: take_bound_from_binary::<Target, T>(
                flags & FLAG_LOWER_UNBOUNDED != 0,
                flags & FLAG_LOWER_INCLUDED != 0,
                oid,
                element_oid,
                &mut unread,
                context,
            )?,
            upper: take_bound_from_binary::<Target, T>(
                flags & FLAG_UPPER_UNBOUNDED != 0,
                flags & FLAG_UPPER_INCLUDED != 0,
                oid,
                element_oid,
                &mut unread,
                context,
            )?,
        }
    };
    if !unread.is_empty() {
        return Err(ValueDecodeError::malformed::<Target>(
            oid,
            "range has trailing bytes",
        ));
    }
    Ok(range)
}

// Text sent by PostgreSQL for a range (`range_out`):
//
//   range   empty|[(\[]<bound>,<bound>[)\]]
//   bound   (<bare>|"<quoted>")?, left out when unbounded, which is never next to `[` or `]`
//   bare    [^"\\()\[\], \t\n\v\f\r]+
//   quoted  ([^"\\]|""|\\\\)*, never a bound that fits <bare>, unless it has a non-ASCII byte,
//           which the locale of the server can count as a space

const NO_CLOSING_QUOTE: &str = "range bound has no closing quote";

const fn requires_quotes(byte: u8) -> bool {
    (byte == b'"')
        | (byte == b',')
        | (byte == b' ')
        | (byte.wrapping_sub(b'(') <= b')' - b'(')
        | (byte.wrapping_sub(b'[') <= b']' - b'[')
        | (byte.wrapping_sub(b'\t') <= b'\r' - b'\t')
}

enum BoundText<'text> {
    Unbounded,
    Borrowed(&'text [u8]),
    Unescaped,
}

#[inline(always)]
fn take_bound_text<'text>(
    unread: &mut &'text [u8],
    unescaped: &mut Vec<u8>,
) -> Result<BoundText<'text>, &'static str> {
    let Some(quoted) = unread.strip_prefix(b"\"") else {
        let length = position_of_byte(unread, requires_quotes);
        let (bare, rest) = unread.split_at(length.unwrap_or(unread.len()));
        *unread = rest;
        return Ok(match bare {
            b"" => BoundText::Unbounded,
            _ => BoundText::Borrowed(bare),
        });
    };
    let length = memchr::memchr2(b'"', b'\\', quoted).ok_or(NO_CLOSING_QUOTE)?;
    let (value, rest) = quoted.split_at(length);
    match rest {
        [b'"', b'"', ..] | [b'\\', ..] => {
            *unread = unescape_quoted_bound(quoted, length, unescaped)?;
            Ok(BoundText::Unescaped)
        }
        _ => {
            *unread = &rest[1..];
            let fits_without_quotes = !value.is_empty()
                && position_of_byte(quoted, |byte| requires_quotes(byte) | !byte.is_ascii())
                    == Some(length);
            if fits_without_quotes {
                return Err("range bound is quoted without need");
            }
            Ok(BoundText::Borrowed(value))
        }
    }
}

#[cold]
#[inline(never)]
fn unescape_quoted_bound<'text>(
    quoted: &'text [u8],
    first_special: usize,
    unescaped: &mut Vec<u8>,
) -> Result<&'text [u8], &'static str> {
    unescaped.clear();
    let mut unread = quoted;
    let mut special = first_special;
    loop {
        match &unread[special..] {
            [b'"', b'"', rest @ ..] | [b'\\', b'\\', rest @ ..] => {
                unescaped.extend_from_slice(&unread[..=special]);
                unread = rest;
            }
            [b'"', after_closing_quote @ ..] => {
                unescaped.extend_from_slice(&unread[..special]);
                return Ok(after_closing_quote);
            }
            _ => return Err("range bound has a backslash that is not doubled"),
        }
        special = memchr::memchr2(b'"', b'\\', unread).ok_or(NO_CLOSING_QUOTE)?;
    }
}

fn range_from_text<'a, 'text, Target: ?Sized, T: FromWireValue<'a>>(
    oid: Oid,
    text: &'text [u8],
    context: &ConnContext,
    decode_borrowed: impl Fn(Oid, &'text [u8], &ConnContext) -> Result<T, ValueDecodeError>,
) -> Result<PgRange<T>, ValueDecodeError> {
    let malformed = |message: &'static str| ValueDecodeError::malformed::<Target>(oid, message);
    let element_oid = element_oid_of_range(oid)
        .or_else(|| element_root_oid_of_registered_range(oid, context))
        .ok_or_else(|| ValueDecodeError::type_mismatch::<Target>(oid))?;
    let decode_bound = |bound_text: BoundText<'text>, included: bool, unescaped: &[u8]| {
        let value = match bound_text {
            BoundText::Unbounded if included => {
                return Err(malformed(
                    "range has a square bracket next to an unbounded side",
                ));
            }
            BoundText::Unbounded => return Ok(Bound::Unbounded),
            BoundText::Borrowed(value) => decode_borrowed(element_oid, value, context)?,
            BoundText::Unescaped => T::from_text(element_oid, unescaped, context)?,
        };
        Ok(if included {
            Bound::Included(value)
        } else {
            Bound::Excluded(value)
        })
    };

    let (lower_included, mut unread) = match text {
        b"empty" => return Ok(PgRange::Empty),
        [b'[', rest @ ..] => (true, rest),
        [b'(', rest @ ..] => (false, rest),
        _ => return Err(malformed("range has no opening bracket")),
    };
    let mut unescaped = Vec::new();
    let lower_text = take_bound_text(&mut unread, &mut unescaped).map_err(malformed)?;
    let lower = decode_bound(lower_text, lower_included, &unescaped)?;
    unread = unread
        .strip_prefix(b",")
        .ok_or_else(|| malformed("range bounds are not separated by a comma"))?;
    let upper_text = take_bound_text(&mut unread, &mut unescaped).map_err(malformed)?;
    let upper_included = match unread {
        b"]" => true,
        b")" => false,
        _ => return Err(malformed("range does not end with one closing bracket")),
    };
    let upper = decode_bound(upper_text, upper_included, &unescaped)?;
    Ok(PgRange::NonEmpty { lower, upper })
}

impl<'a, T: FromWireValue<'a>> FromWireValue<'a> for PgRange<T> {
    fn from_text(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        range_from_text::<Self, T>(oid, bytes, context, T::from_text)
    }

    fn from_borrowed_text(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        range_from_text::<Self, T>(oid, bytes, context, T::from_borrowed_text)
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        range_from_binary::<Self, T>(oid, bytes, context)
    }
}

macro_rules! impl_range_decode {
    ($range:ident, $lower:pat, $upper:pat => $value:expr) => {
        impl<'a, T: FromWireValue<'a>> FromWireValue<'a> for $range<T> {
            fn from_text(
                oid: Oid,
                bytes: &[u8],
                context: &ConnContext,
            ) -> Result<Self, ValueDecodeError> {
                Self::try_from(range_from_text::<Self, T>(
                    oid,
                    bytes,
                    context,
                    T::from_text,
                )?)
                .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
            }

            fn from_borrowed_text(
                oid: Oid,
                bytes: &'a [u8],
                context: &ConnContext,
            ) -> Result<Self, ValueDecodeError> {
                Self::try_from(range_from_text::<Self, T>(
                    oid,
                    bytes,
                    context,
                    T::from_borrowed_text,
                )?)
                .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
            }

            fn from_binary(
                oid: Oid,
                bytes: &'a [u8],
                context: &ConnContext,
            ) -> Result<Self, ValueDecodeError> {
                Self::try_from(range_from_binary::<Self, T>(oid, bytes, context)?)
                    .map_err(|reason| ValueDecodeError::new::<Self>(oid, reason))
            }
        }

        impl<T> TryFrom<PgRange<T>> for $range<T> {
            type Error = ConversionReason;

            fn try_from(range: PgRange<T>) -> Result<Self, ConversionReason> {
                match range {
                    PgRange::NonEmpty {
                        lower: $lower,
                        upper: $upper,
                    } => Ok($value),
                    _ => Err(ConversionReason::OutOfRange(concat!(
                        "range does not have the bounds of ",
                        stringify!($range)
                    ))),
                }
            }
        }
    };
}

impl_range_decode!(Range, Bound::Included(start), Bound::Excluded(end) => start..end);
impl_range_decode!(RangeInclusive, Bound::Included(start), Bound::Included(end) => start..=end);
impl_range_decode!(RangeFrom, Bound::Included(start), Bound::Unbounded => start..);
impl_range_decode!(RangeTo, Bound::Unbounded, Bound::Excluded(end) => ..end);
impl_range_decode!(RangeToInclusive, Bound::Unbounded, Bound::Included(end) => ..=end);
