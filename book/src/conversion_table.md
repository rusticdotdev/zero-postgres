# Conversion Table

## Number

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `bool` | `bool` (`BOOLEAN`) | `bool` |
| `i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64` | `int2` (`SMALLINT`) | `i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64`,<br>`f32`, `f64` |
| `i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64` | `int4` (`INTEGER`) | `i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64`,<br>`f32`, `f64` |
| `i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64` | `int8` (`BIGINT`) | `i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64`,<br>`f32`, `f64` |
| `f32`, `f64`,<br>`i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64` | `float4` (`REAL`) | `f32`, `f64` |
| `f32`, `f64`,<br>`i8`, `i16`, `i32`, `i64`,<br>`u8`, `u16`, `u32`, `u64` | `float8` (`DOUBLE PRECISION`) | `f64` |
| `f32`, `f64`,<br>`&str`, `String`,<br>`rust_decimal::Decimal`,<br>`bigdecimal::BigDecimal`,<br>`fraction::Fraction`,<br>`fraction::BigFraction`,<br>`fraction::DynaFraction<T>` | `numeric` (`DECIMAL`) | `f32`, `f64`,<br>`&str` (simple protocol only), `String`,<br>`rust_decimal::Decimal`,<br>`bigdecimal::BigDecimal`,<br>`fraction::Fraction`,<br>`fraction::BigFraction`,<br>`fraction::DynaFraction<T>` |
| `i64` | `money`<br>⚠️ [Avoid `money`; prefer `numeric`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_money) | `i64` |

## String

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `&str`, `String` | `text` | `&str`, `String` |
| `&str`, `String` | `varchar` (`CHARACTER VARYING`) | `&str`, `String` |
| `&str`, `String` | `bpchar` (`CHARACTER`)<br>⚠️ [Avoid `char(n)`; prefer `text`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_char.28n.29) | `&str`, `String` |
| `&str`, `String` | `name` | `&str`, `String` |
| `i8`, `u8` | `char` | `i8`, `u8` |
| `&[u8]`, `Vec<u8>` | `bytea` | `&[u8]`, `Vec<u8>` |
| `(&[u8], u32)`,<br>`(Vec<u8>, u32)`,<br>`&bitvec::slice::BitSlice<u8, Msb0>`,<br>`bitvec::vec::BitVec<u8, Msb0>` | `bit` | same as query parameter |
| `(&[u8], u32)`,<br>`(Vec<u8>, u32)`,<br>`&bitvec::slice::BitSlice<u8, Msb0>`,<br>`bitvec::vec::BitVec<u8, Msb0>` | `varbit` (`BIT VARYING`) | same as query parameter |

## Date, Time

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `jiff::civil::Date`, `time::Date` | `date` | `jiff::civil::Date`, `time::Date` |
| `jiff::civil::Time`, `time::Time` | `time` (`TIME WITHOUT TIME ZONE`) | `jiff::civil::Time`, `time::Time` |
|  | `timetz` (`TIME WITH TIME ZONE`)<br>⚠️ [Avoid `timetz`; prefer `timestamptz`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_timetz) |  |
| `jiff::civil::DateTime`,<br>`time::PrimitiveDateTime` | `timestamp` (`TIMESTAMP WITHOUT TIME ZONE`)<br>⚠️ [Avoid `timestamp`; prefer `timestamptz`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_timestamp_.28without_time_zone.29) | `jiff::civil::DateTime`, `time::PrimitiveDateTime` |
| `std::time::SystemTime`,<br>`jiff::Timestamp`,<br>`jiff::ZonedDateTime`,<br>`time::OffsetDateTime` | `timestamptz` (`TIMESTAMP WITH TIME ZONE`) | same as query parameter |
| `Interval`,<br>`std::time::Duration`,<br>`jiff::Span`,<br>`jiff::SignedDuration`,<br>`time::SignedDuration` | `interval` | same as query parameter |

## UUID, JSON, XML

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `uuid::Uuid` | `uuid` | `uuid::Uuid` |
| `&str`, `String` | `json` | `&str`, `String` |
| `&str`, `String` | `jsonb` | `&str`, `String` |
| `&str`, `String` | `jsonpath` | `&str`, `String` |
| `&str`, `String` | `xml` | `&str`, `String` |

## Network

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `(std::net::IpAddr, u8)` | `inet` | `(std::net::IpAddr, u8)` |
| `(std::net::IpAddr, u8)` | `cidr` | `(std::net::IpAddr, u8)` |
| `[u8; 6]` | `macaddr` | `[u8; 6]` |
| `[u8; 8]` | `macaddr8` | `[u8; 8]` |

## Geometric

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
|  | `point` |  |
|  | `line` |  |
|  | `lseg` |  |
|  | `box` |  |
|  | `path` |  |
|  | `polygon` |  |
|  | `circle` |  |

## Text Search

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
|  | `tsvector` |  |
|  | `tsquery` |  |
|  | `gtsvector` |  |

## Range, Multirange

Note that `std::ops::RangeFull` is not supported because it lacks the type T.
It could be a full range of int4 or date. Instead, use `PgRange::<T>::full()`.

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `PgRange<T>`, std range types (except `RangeFull`) | `int4range` | `PgRange<T>`, std range types (except `RangeFull`) |
| `PgRange<T>`, std range types (except `RangeFull`) | `int8range` | `PgRange<T>`, std range types (except `RangeFull`) |
|  | `numrange` |  |
| `PgRange<T>`, std range types (except `RangeFull`) | `tsrange` | `PgRange<T>`, std range types (except `RangeFull`) |
| `PgRange<T>`, std range types (except `RangeFull`) | `tstzrange` | `PgRange<T>`, std range types (except `RangeFull`) |
| `PgRange<T>`, std range types (except `RangeFull`) | `daterange` | `PgRange<T>`, std range types (except `RangeFull`) |
|  | `int4multirange` |  |
|  | `int8multirange` |  |
|  | `nummultirange` |  |
|  | `tsmultirange` |  |
|  | `tstzmultirange` |  |
|  | `datemultirange` |  |

## Array

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `PgArray<T>` | `_xml` | `PgArray<T>` |
| `PgArray<T>` | `_json` | `PgArray<T>` |
|  | `_pg_type` |  |
|  | `_pg_attribute` |  |
|  | `_xid8` |  |
|  | `_pg_proc` |  |
|  | `_pg_class` |  |
|  | `_line` |  |
| `PgArray<T>` | `_cidr` | `PgArray<T>` |
|  | `_circle` |  |
| `PgArray<T>` | `_macaddr8` | `PgArray<T>` |
| `PgArray<T>` | `_money` | `PgArray<T>` |
| `PgArray<T>` | `_bool` | `PgArray<T>` |
| `PgArray<T>` | `_bytea` | `PgArray<T>` |
| `PgArray<T>` | `_char` | `PgArray<T>` |
| `PgArray<T>` | `_name` | `PgArray<T>` |
| `PgArray<T>` | `_int2` | `PgArray<T>` |
|  | `_int2vector` |  |
| `PgArray<T>` | `_int4` | `PgArray<T>` |
|  | `_regproc` |  |
| `PgArray<T>` | `_text` | `PgArray<T>` |
|  | `_tid` |  |
|  | `_xid` |  |
|  | `_cid` |  |
|  | `_oidvector` |  |
| `PgArray<T>` | `_bpchar` | `PgArray<T>` |
| `PgArray<T>` | `_varchar` | `PgArray<T>` |
| `PgArray<T>` | `_int8` | `PgArray<T>` |
|  | `_point` |  |
|  | `_lseg` |  |
|  | `_path` |  |
|  | `_box` |  |
| `PgArray<T>` | `_float4` | `PgArray<T>` |
| `PgArray<T>` | `_float8` | `PgArray<T>` |
|  | `_polygon` |  |
|  | `_oid` |  |
|  | `_aclitem` |  |
| `PgArray<T>` | `_macaddr` | `PgArray<T>` |
| `PgArray<T>` | `_inet` | `PgArray<T>` |
| `PgArray<T>` | `_timestamp` | `PgArray<T>` |
| `PgArray<T>` | `_date` | `PgArray<T>` |
| `PgArray<T>` | `_time` | `PgArray<T>` |
| `PgArray<T>` | `_timestamptz` | `PgArray<T>` |
| `PgArray<T>` | `_interval` | `PgArray<T>` |
| `PgArray<T>` | `_numeric` | `PgArray<T>` |
|  | `_cstring` |  |
|  | `_timetz` |  |
| `PgArray<T>` | `_bit` | `PgArray<T>` |
| `PgArray<T>` | `_varbit` | `PgArray<T>` |
|  | `_refcursor` |  |
|  | `_regprocedure` |  |
|  | `_regoper` |  |
|  | `_regoperator` |  |
|  | `_regclass` |  |
|  | `_regtype` |  |
|  | `_record` |  |
|  | `_txid_snapshot` |  |
| `PgArray<T>` | `_uuid` | `PgArray<T>` |
|  | `_pg_lsn` |  |
|  | `_tsvector` |  |
|  | `_gtsvector` |  |
|  | `_tsquery` |  |
|  | `_regconfig` |  |
|  | `_regdictionary` |  |
| `PgArray<T>` | `_jsonb` | `PgArray<T>` |
| `PgArray<T>` | `_int4range` | `PgArray<T>` |
|  | `_numrange` |  |
| `PgArray<T>` | `_tsrange` | `PgArray<T>` |
| `PgArray<T>` | `_tstzrange` | `PgArray<T>` |
| `PgArray<T>` | `_daterange` | `PgArray<T>` |
| `PgArray<T>` | `_int8range` | `PgArray<T>` |
| `PgArray<T>` | `_jsonpath` | `PgArray<T>` |
|  | `_regnamespace` |  |
|  | `_regrole` |  |
|  | `_regcollation` |  |
|  | `_pg_snapshot` |  |
|  | `_int4multirange` |  |
|  | `_nummultirange` |  |
|  | `_tsmultirange` |  |
|  | `_tstzmultirange` |  |
|  | `_datemultirange` |  |
|  | `_int8multirange` |  |
|  | `_oid8` |  |
|  | `_regdatabase` |  |

## System

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `u32` | `oid` | `u32` |
| `u64` | `oid8` | `u64` |
| `u32` | `regproc` | `u32` |
| `u32` | `regprocedure` | `u32` |
| `u32` | `regoper` | `u32` |
| `u32` | `regoperator` | `u32` |
| `u32` | `regclass` | `u32` |
| `u32` | `regtype` | `u32` |
| `u32` | `regrole` | `u32` |
| `u32` | `regnamespace` | `u32` |
| `u32` | `regconfig` | `u32` |
| `u32` | `regdictionary` | `u32` |
| `u32` | `regcollation` | `u32` |
| `u32` | `regdatabase` | `u32` |
| `u32` | `xid` | `u32` |
| `u64` | `xid8` | `u64` |
| `u32` | `cid` | `u32` |
|  | `tid` |  |
| `u64` | `pg_lsn` | `u64` |
|  | `txid_snapshot` |  |
|  | `pg_snapshot` |  |
|  | `int2vector` |  |
|  | `oidvector` |  |
|  | `aclitem` |  |
|  | `refcursor` |  |
|  | `pg_node_tree` |  |
|  | `pg_ndistinct` |  |
|  | `pg_dependencies` |  |
|  | `pg_mcv_list` |  |
|  | `pg_brin_bloom_summary` |  |
|  | `pg_brin_minmax_multi_summary` |  |
|  | `pg_type` |  |
|  | `pg_attribute` |  |
|  | `pg_proc` |  |
|  | `pg_class` |  |
|  | `pg_database` |  |
|  | `pg_parameter_acl` |  |
|  | `pg_authid` |  |
|  | `pg_auth_members` |  |
|  | `pg_shseclabel` |  |
|  | `pg_subscription` |  |
|  | `pg_ddl_command` |  |
|  | `table_am_handler` |  |
|  | `index_am_handler` |  |
|  | `unknown` |  |
|  | `record` |  |
|  | `cstring` |  |
|  | `any` |  |
|  | `anyarray` |  |
| `()` | `void` | `()` |
|  | `trigger` |  |
|  | `language_handler` |  |
|  | `internal` |  |
|  | `anyelement` |  |
|  | `anynonarray` |  |
|  | `fdw_handler` |  |
|  | `tsm_handler` |  |
|  | `anyenum` |  |
|  | `anyrange` |  |
|  | `event_trigger` |  |
|  | `anymultirange` |  |
|  | `anycompatiblemultirange` |  |
|  | `anycompatible` |  |
|  | `anycompatiblearray` |  |
|  | `anycompatiblenonarray` |  |
|  | `anycompatiblerange` |  |
