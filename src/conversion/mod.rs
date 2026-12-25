//! Type encoding and decoding for PostgreSQL wire protocol.
//!
//! This module provides traits and implementations for converting between
//! Rust types and PostgreSQL wire format values.

mod array;
mod bit_string;
mod bool;
mod bytes;
mod network;
mod number;
mod numeric_util;
mod oid;
mod range;
pub mod ref_row;
mod row;
mod std_time;
mod string;
mod time_of_day_util;
mod timestamptz_text;
mod unit;

pub use array::PgArray;
pub use numeric_util::numeric_to_string;
pub use range::PgRange;
pub use std_time::Interval;

#[cfg(feature = "with-bigdecimal")]
mod bigdecimal;
#[cfg(feature = "with-bitvec")]
mod bitvec;
#[cfg(feature = "with-fraction")]
mod fraction;
#[cfg(feature = "with-jiff")]
mod jiff;
#[cfg(feature = "with-rust-decimal")]
mod rust_decimal;
#[cfg(feature = "with-time")]
mod time;
#[cfg(feature = "with-uuid")]
mod uuid;

pub use crate::conn_context::ConnContext;
use crate::error::{ConversionReason, ParamsEncodeError, ValueDecodeError, ValueEncodeError};
use crate::protocol::types::Oid;
pub use crate::type_registry::{PgType, PgTypeKind, TypeRegistry};
pub use row::FromRow;

/// PostgreSQL epoch (2000-01-01) as a Julian day number.
pub const PG_EPOCH_JULIAN_DAY: i32 = 2_451_545;

/// Trait for decoding PostgreSQL values into Rust types.
///
/// This trait provides methods for decoding values from different formats:
/// - `from_null()` - Handle NULL values
/// - `from_text()` - Decode from text format (simple queries)
/// - `from_binary()` - Decode from binary format (extended queries)
///
/// The OID parameter allows implementations to check the PostgreSQL type
/// and reject incompatible types with clear error messages.
pub trait FromWireValue<'a>: Sized {
    /// Decode from NULL value.
    ///
    /// Default implementation returns an error. Override for types that can
    /// represent NULL (like `Option<T>`).
    fn from_null(oid: Oid) -> Result<Self, ValueDecodeError> {
        Err(ValueDecodeError::new::<Self>(
            oid,
            ConversionReason::UnexpectedNull,
        ))
    }

    /// Decode from text format bytes.
    ///
    /// Text format is the default for simple queries. Values are UTF-8 encoded
    /// string representations.
    fn from_text(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError>;

    fn from_unescaped_text(
        oid: Oid,
        _bytes: &[u8],
        _context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        Err(ValueDecodeError::malformed::<Self>(
            oid,
            "array element with an escaped character is not supported",
        ))
    }

    /// Decode from binary format bytes.
    ///
    /// Binary format uses PostgreSQL's internal representation. Integers are
    /// big-endian, floats are IEEE 754, etc.
    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError>;
}

/// Trait for encoding Rust values as PostgreSQL parameters.
///
/// Implementations write length-prefixed data directly to the buffer:
/// - Int32 length followed by the value bytes, OR
/// - Int32 -1 for NULL
///
/// The trait provides OID-aware encoding:
/// - `natural_oid()` is the OID this value naturally encodes to
/// - `encode()` encodes the value for a specific target OID
pub trait ToWireValue {
    /// The OID this value naturally encodes to.
    ///
    /// For example, i64 naturally encodes to INT8 (OID 20).
    fn natural_oid(context: &ConnContext) -> Option<Oid>;

    /// Encode this value for the given target OID.
    ///
    /// This allows flexible encoding: an i64 can encode as INT2, INT4, or INT8
    /// depending on what the server expects (with overflow checking).
    ///
    /// The implementation should write:
    /// - 4-byte length (i32, big-endian)
    /// - followed by the encoded data
    ///
    /// For NULL values, write -1 as the length (no data follows).
    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError>;
}

/// Trait for encoding multiple parameters.
pub trait ToParams {
    /// Number of parameters.
    fn param_count(&self) -> usize;

    /// Write natural OIDs for all parameters (for exec_* with SQL string).
    fn write_natural_oids(
        &self,
        natural_oids: &mut [Oid],
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError>;

    /// Encode all parameters using specified target OIDs.
    ///
    /// The target_oids slice must have the same length as param_count().
    fn encode(
        &self,
        target_oids: &[Oid],
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError>;
}

// === Option<T> - NULL handling ===

impl<'a, T: FromWireValue<'a>> FromWireValue<'a> for Option<T> {
    fn from_null(_oid: Oid) -> Result<Self, ValueDecodeError> {
        Ok(None)
    }

    fn from_text(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        T::from_text(oid, bytes, context).map(Some)
    }

    fn from_unescaped_text(
        oid: Oid,
        bytes: &[u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        T::from_unescaped_text(oid, bytes, context).map(Some)
    }

    fn from_binary(
        oid: Oid,
        bytes: &'a [u8],
        context: &ConnContext,
    ) -> Result<Self, ValueDecodeError> {
        T::from_binary(oid, bytes, context).map(Some)
    }
}

impl<T: ToWireValue> ToWireValue for Option<T> {
    fn natural_oid(context: &ConnContext) -> Option<Oid> {
        T::natural_oid(context)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        match self {
            Some(v) => v.encode(target_oid, buf, context),
            None => {
                // NULL is represented as -1 length
                buf.extend_from_slice(&(-1_i32).to_be_bytes());
                Ok(())
            }
        }
    }
}

// === Reference support ===

impl<T: ToWireValue + ?Sized> ToWireValue for &T {
    fn natural_oid(context: &ConnContext) -> Option<Oid> {
        T::natural_oid(context)
    }

    fn encode(
        &self,
        target_oid: Oid,
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ValueEncodeError> {
        (*self).encode(target_oid, buf, context)
    }
}

fn natural_oid_of_parameter<T: ToWireValue + ?Sized>(
    index: usize,
    context: &ConnContext,
) -> Result<Oid, ParamsEncodeError> {
    T::natural_oid(context).ok_or_else(|| ParamsEncodeError::no_natural_oid::<T>(index))
}

fn encode_parameter<T: ToWireValue + ?Sized>(
    index: usize,
    value: &T,
    target_oid: Oid,
    buf: &mut Vec<u8>,
    context: &ConnContext,
) -> Result<(), ParamsEncodeError> {
    value
        .encode(context.registry().root_oid(target_oid), buf, context)
        .map_err(|source| ParamsEncodeError::Parameter { index, source })
}

// === ToParams implementations ===

impl ToParams for () {
    fn param_count(&self) -> usize {
        0
    }

    fn write_natural_oids(
        &self,
        _natural_oids: &mut [Oid],
        _context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        Ok(())
    }

    fn encode(
        &self,
        _target_oids: &[Oid],
        _buf: &mut Vec<u8>,
        _context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        Ok(())
    }
}

impl<T: ToParams + ?Sized> ToParams for &T {
    fn param_count(&self) -> usize {
        (*self).param_count()
    }

    fn write_natural_oids(
        &self,
        natural_oids: &mut [Oid],
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        (*self).write_natural_oids(natural_oids, context)
    }

    fn encode(
        &self,
        target_oids: &[Oid],
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        (*self).encode(target_oids, buf, context)
    }
}

impl<T: ToWireValue> ToParams for [T] {
    fn param_count(&self) -> usize {
        self.len()
    }

    fn write_natural_oids(
        &self,
        natural_oids: &mut [Oid],
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        if !self.is_empty() {
            natural_oids.fill(natural_oid_of_parameter::<T>(0, context)?);
        }
        Ok(())
    }

    fn encode(
        &self,
        target_oids: &[Oid],
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        for (index, (v, &oid)) in self.iter().zip(target_oids).enumerate() {
            encode_parameter(index, v, oid, buf, context)?;
        }
        Ok(())
    }
}

impl<T: ToWireValue> ToParams for Vec<T> {
    fn param_count(&self) -> usize {
        self.as_slice().param_count()
    }

    fn write_natural_oids(
        &self,
        natural_oids: &mut [Oid],
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        self.as_slice().write_natural_oids(natural_oids, context)
    }

    fn encode(
        &self,
        target_oids: &[Oid],
        buf: &mut Vec<u8>,
        context: &ConnContext,
    ) -> Result<(), ParamsEncodeError> {
        self.as_slice().encode(target_oids, buf, context)
    }
}

// Tuple implementations via macro
macro_rules! impl_to_params {
    ($count:expr, $($idx:tt: $T:ident),+) => {
        impl<$($T: ToWireValue),+> ToParams for ($($T,)+) {
            fn param_count(&self) -> usize {
                $count
            }

            fn write_natural_oids(&self, natural_oids: &mut [Oid], context: &ConnContext) -> Result<(), ParamsEncodeError> {
                natural_oids.copy_from_slice(&[$(natural_oid_of_parameter::<$T>($idx, context)?),+]);
                Ok(())
            }

            fn encode(&self, target_oids: &[Oid], buf: &mut Vec<u8>, context: &ConnContext) -> Result<(), ParamsEncodeError> {
                let mut _idx = 0;
                $(
                    encode_parameter($idx, &self.$idx, target_oids[_idx], buf, context)?;
                    _idx += 1;
                )+
                Ok(())
            }
        }
    };
}

impl_to_params!(1, 0: T0);
impl_to_params!(2, 0: T0, 1: T1);
impl_to_params!(3, 0: T0, 1: T1, 2: T2);
impl_to_params!(4, 0: T0, 1: T1, 2: T2, 3: T3);
impl_to_params!(5, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4);
impl_to_params!(6, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5);
impl_to_params!(7, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6);
impl_to_params!(8, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7);
impl_to_params!(9, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8);
impl_to_params!(10, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9);
impl_to_params!(11, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9, 10: T10);
impl_to_params!(12, 0: T0, 1: T1, 2: T2, 3: T3, 4: T4, 5: T5, 6: T6, 7: T7, 8: T8, 9: T9, 10: T10, 11: T11);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::types::oid;

    fn natural_oids<P: ToParams + ?Sized>(params: &P) -> Result<Vec<Oid>, ParamsEncodeError> {
        let mut natural_oids = vec![Oid::new(0); params.param_count()];
        params.write_natural_oids(&mut natural_oids, &ConnContext::default())?;
        Ok(natural_oids)
    }

    #[test]
    fn option_null() {
        assert_eq!(Option::<i32>::from_null(oid::INT4).unwrap(), None);
    }

    #[test]
    fn option_natural_oid() {
        assert_eq!(natural_oids(&(None::<i32>,)).unwrap(), vec![oid::INT4]);
        assert_eq!(natural_oids(&(Some(1_i32),)).unwrap(), vec![oid::INT4]);
    }

    #[test]
    fn slice_to_params() {
        let params: &[i32] = &[1, 2, 3];
        assert_eq!(params.param_count(), 3);
        assert_eq!(
            natural_oids(params).unwrap(),
            vec![oid::INT4, oid::INT4, oid::INT4]
        );

        let mut buf = Vec::new();
        params
            .encode(
                &[oid::INT4, oid::INT4, oid::INT4],
                &mut buf,
                &ConnContext::default(),
            )
            .unwrap();
        // Each i32 is encoded as 4-byte length + 4-byte value
        assert_eq!(buf.len(), 3 * 8);
    }

    #[test]
    fn vec_to_params() {
        let params: Vec<i64> = vec![10, 20];
        assert_eq!(params.param_count(), 2);
        assert_eq!(natural_oids(&params).unwrap(), vec![oid::INT8, oid::INT8]);

        let mut buf = Vec::new();
        params
            .encode(&[oid::INT8, oid::INT8], &mut buf, &ConnContext::default())
            .unwrap();
        // Each i64 is encoded as 4-byte length + 8-byte value
        assert_eq!(buf.len(), 2 * 12);
    }

    #[test]
    fn empty_slice_to_params() {
        let params: &[i32] = &[];
        assert_eq!(params.param_count(), 0);
        assert_eq!(natural_oids(params).unwrap(), vec![]);

        let mut buf = Vec::new();
        params
            .encode(&[], &mut buf, &ConnContext::default())
            .unwrap();
        assert!(buf.is_empty());
    }

    #[test]
    fn natural_oids_reject_a_parameter_without_natural_oid() {
        let error = natural_oids(&(1_i32, [0_u8; 6])).unwrap_err();
        assert!(matches!(
            error,
            ParamsEncodeError::NoNaturalOid {
                index: 1,
                rust_type: "[u8; 6]"
            }
        ));
        assert!(error.to_string().contains("parameter $2"));

        let macaddrs: &[[u8; 6]] = &[[0; 6]];
        let slice_error = natural_oids(macaddrs).unwrap_err();
        assert!(matches!(
            slice_error,
            ParamsEncodeError::NoNaturalOid { index: 0, .. }
        ));
    }

    #[test]
    fn non_null_value_rejects_null() {
        let error = i32::from_null(oid::INT4).unwrap_err();
        assert!(matches!(
            error,
            ValueDecodeError {
                oid: oid::INT4,
                rust_type: "i32",
                reason: ConversionReason::UnexpectedNull,
            }
        ));
    }

    #[test]
    fn encode_reports_the_failing_parameter_index() {
        let mut buf = Vec::new();
        let error = (1_i32, 2_i32)
            .encode(&[oid::INT4, oid::BOOL], &mut buf, &ConnContext::default())
            .unwrap_err();
        assert!(matches!(
            error,
            ParamsEncodeError::Parameter {
                index: 1,
                source: ValueEncodeError {
                    rust_type: "i32",
                    target_oid: oid::BOOL,
                    reason: ConversionReason::TypeMismatch(_),
                },
            }
        ));
    }
}
