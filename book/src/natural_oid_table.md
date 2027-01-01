# Natural OID Table

Read [Data Types](data_types.md) to understand what a natural OID is.

| Rust | PG name (typname) | oid |
|---|---|---|
| `bool` | `bool` | `16` |
| `i8` | `int2` | `21` |
| `i16` | `int2` | `21` |
| `i32` | `int4` | `23` |
| `i64` | `int8` | `20` |
| `u8` | `int2` | `21` |
| `u16` | `int4` | `23` |
| `u32` | `int8` | `20` |
| `u64` | `int8` | `20` |
| `f32` | `float4` | `700` |
| `f64` | `float8` | `701` |
| `&str` | `text` | `25` |
| `String` | `text` | `25` |
| `&[u8]` | `bytea` | `17` |
| `Vec<u8>` | `bytea` | `17` |
| `Interval` | `interval` | `1186` |
| `()` | `void` | `2278` |
| `&T` | Same as `T` | |
| `Option<T>` | Same as `T` | |
| `(T0, T1, ..)` **(TODO)** | `record` | `2249` |
| `[T]` **(TODO)** | `typarray` of `T` | |
| `Vec<T>` **(TODO)** | `typarray` of `T` | |
| `[T; N]` **(TODO)** | `typarray` of `T` | |

## Range

`PgRange<T>`, std range types (except `RangeFull`)

| Natural type of `T` | PG name (typname) | oid |
|---|---|---|
| `int2`, `int4` | `int4range` | `3904` |
| `int8` | `int8range` | `3926` |
| `date` | `daterange` | `3912` |
| `timestamp` | `tsrange` | `3908` |
| `timestamptz` | `tstzrange` | `3910` |
| other | `ParamsEncodeError::NoNaturalOid` | |

## Array

`PgArray<T>`

| Natural type of `T` | PG name (typname) | oid |
|---|---|---|
| `bool` | `_bool` | `1000` |
| `int2` | `_int2` | `1005` |
| `int4` | `_int4` | `1007` |
| `int8` | `_int8` | `1016` |
| `float4` | `_float4` | `1021` |
| `float8` | `_float8` | `1022` |
| `text` | `_text` | `1009` |
| `bytea` | `_bytea` | `1001` |
| `date` | `_date` | `1182` |
| `time` | `_time` | `1183` |
| `timestamp` | `_timestamp` | `1115` |
| `timestamptz` | `_timestamptz` | `1185` |
| `interval` | `_interval` | `1187` |
| `numeric` | `_numeric` | `1231` |
| `varbit` | `_varbit` | `1563` |
| `uuid` | `_uuid` | `2951` |
| `int4range` | `_int4range` | `3905` |
| `int8range` | `_int8range` | `3927` |
| `daterange` | `_daterange` | `3913` |
| `tsrange` | `_tsrange` | `3909` |
| `tstzrange` | `_tstzrange` | `3911` |
| other | `ParamsEncodeError::NoNaturalOid` | |

## `with-jiff` (`jiff` crate)

| Rust | PG name (typname) | oid |
|---|---|---|
| `jiff::civil::Date` | `date` | `1082` |
| `jiff::civil::Time` | `time` | `1083` |
| `jiff::civil::DateTime` | `timestamp` | `1114` |
| `jiff::Timestamp` | `timestamptz` | `1184` |
| `jiff::ZonedDateTime` | `timestamptz` | `1184` |
| `jiff::Span` | `interval` | `1186` |
| `jiff::SignedDuration` | `interval` | `1186` |

## `with-time` (`time` crate)

| Rust | PG name (typname) | oid |
|---|---|---|
| `time::Date` | `date` | `1082` |
| `time::Time` | `time` | `1083` |
| `time::PrimitiveDateTime` | `timestamp` | `1114` |
| `time::OffsetDateTime` | `timestamptz` | `1184` |
| `time::SignedDuration` | `interval` | `1186` |

## `with-uuid` (`uuid` crate)

| Rust | PG name (typname) | oid |
|---|---|---|
| `uuid::Uuid` | `uuid` | `2950` |

## `with-rust-decimal` (`rust_decimal` crate)

| Rust | PG name (typname) | oid |
|---|---|---|
| `rust_decimal::Decimal` | `numeric` | `1700` |

## `with-bigdecimal` (`bigdecimal` crate)

| Rust | PG name (typname) | oid |
|---|---|---|
| `bigdecimal::BigDecimal` | `numeric` | `1700` |

## `with-fraction` (`fraction` crate)

| Rust | PG name (typname) | oid |
|---|---|---|
| `fraction::Fraction` | `numeric` | `1700` |
| `fraction::BigFraction` | `numeric` | `1700` |
| `fraction::DynaFraction<T>` | `numeric` | `1700` |

## `with-bitvec` (`bitvec` crate)

| Rust | PG name (typname) | oid |
|---|---|---|
| `&bitvec::slice::BitSlice<u8, Msb0>` | `varbit` | `1562` |
| `bitvec::vec::BitVec<u8, Msb0>` | `varbit` | `1562` |
