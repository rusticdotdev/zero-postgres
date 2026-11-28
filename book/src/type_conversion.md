# Type Conversion

## Number

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `bool` | `bool` (`BOOLEAN`) | same as query parameter |
| `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64` | `int2` (`SMALLINT`) | `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64` |
| `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64` | `int4` (`INTEGER`) | `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64` |
| `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64` | `int8` (`BIGINT`) | `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64` |
| `f32`, `f64`, `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64` | `float4` (`REAL`) | `f32`, `f64` |
| `f32`, `f64`, `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64` | `float8` (`DOUBLE PRECISION`) | `f64` |
| `f32`, `f64`, `rust_decimal::Decimal` | `numeric` (`DECIMAL`) | `f32`, `f64`, `&str`, `String`, `rust_decimal::Decimal` |
| `i64` | `money`<br>⚠️ [Avoid `money`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_money) | same as query parameter |

## String

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `str`, `String` | `text` | `&str`, `String` |
| `str`, `String` | `varchar` (`CHARACTER VARYING`) | `&str`, `String` |
| `str`, `String` | `bpchar` (`CHARACTER`)<br>⚠️ [Avoid `char(n)`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_char.28n.29) | `&str`, `String` |
| `str`, `String` | `name` | `&str`, `String` |
| `i8`, `u8` | `char` | same as query parameter |
| `[u8]`, `Vec<u8>` | `bytea` | `&[u8]`, `Vec<u8>` |
| `(&[u8], u32)`, `(Vec<u8>, u32)`, `bitvec::slice::BitSlice<u8, Msb0>`, `bitvec::vec::BitVec<u8, Msb0>` | `bit` | `(&[u8], u32)`, `(Vec<u8>, u32)`, `&bitvec::slice::BitSlice<u8, Msb0>`, `bitvec::vec::BitVec<u8, Msb0>` |
| `(&[u8], u32)`, `(Vec<u8>, u32)`, `bitvec::slice::BitSlice<u8, Msb0>`, `bitvec::vec::BitVec<u8, Msb0>` | `varbit` (`BIT VARYING`) | `(&[u8], u32)`, `(Vec<u8>, u32)`, `&bitvec::slice::BitSlice<u8, Msb0>`, `bitvec::vec::BitVec<u8, Msb0>` |

## Date, Time

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `jiff::civil::Date`, `time::Date` | `date` | same as query parameter |
| `jiff::civil::Time`, `time::Time` | `time` (`TIME WITHOUT TIME ZONE`) | same as query parameter |
|  | `timetz` (`TIME WITH TIME ZONE`)<br>⚠️ [Avoid `timetz`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_timetz) |  |
| `jiff::civil::DateTime`, `jiff::Timestamp`, `time::PrimitiveDateTime`, `time::OffsetDateTime` | `timestamp` (`TIMESTAMP WITHOUT TIME ZONE`)<br>⚠️ [Avoid `timestamp`](https://wiki.postgresql.org/wiki/Don%27t_Do_This#Don.27t_use_timestamp_.28without_time_zone.29) | `jiff::civil::DateTime`, `time::PrimitiveDateTime` |
| `std::time::SystemTime`, `jiff::civil::DateTime`, `jiff::Timestamp`, `jiff::ZonedDateTime`, `time::PrimitiveDateTime`, `time::OffsetDateTime` | `timestamptz` (`TIMESTAMP WITH TIME ZONE`) | same as query parameter |
| `Interval`, `std::time::Duration`, `jiff::Span`, `jiff::SignedDuration`, `time::SignedDuration` | `interval` | same as query parameter |

## UUID, JSON, XML

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `uuid::Uuid` | `uuid` | same as query parameter |
| `str`, `String` | `json` | `&str`, `String` |
| `str`, `String` | `jsonb` | `&str`, `String` |
| `str`, `String` | `jsonpath` | `&str`, `String` |
|  | `xml` |  |

## Network

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `(std::net::IpAddr, u8)` | `inet` | same as query parameter |
| `(std::net::IpAddr, u8)` | `cidr` | same as query parameter |
| `[u8; 6]` | `macaddr` | same as query parameter |
| `[u8; 8]` | `macaddr8` | same as query parameter |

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

Note that `std::ops::RangeFull` is not supported because it lackas the type T.
It could be a full range of int4 or date. Instead, use `PgRange::<T>::full()`.

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
| `PgRange<T>`, std range types (except `RangeFull`) | `int4range` | same as query parameter |
| `PgRange<T>`, std range types (except `RangeFull`) | `int8range` | same as query parameter |
|  | `numrange` |  |
| `PgRange<T>`, std range types (except `RangeFull`) | `tsrange` | same as query parameter |
| `PgRange<T>`, std range types (except `RangeFull`) | `tstzrange` | same as query parameter |
| `PgRange<T>`, std range types (except `RangeFull`) | `daterange` | same as query parameter |
|  | `int4multirange` |  |
|  | `int8multirange` |  |
|  | `nummultirange` |  |
|  | `tsmultirange` |  |
|  | `tstzmultirange` |  |
|  | `datemultirange` |  |

## Array

| Rust (Query Parameter) | PostgreSQL | Rust (Query Result) |
|---|---|---|
|  | `_xml` |  |
|  | `_json` |  |
|  | `_pg_type` |  |
|  | `_pg_attribute` |  |
|  | `_xid8` |  |
|  | `_pg_proc` |  |
|  | `_pg_class` |  |
|  | `_line` |  |
|  | `_cidr` |  |
|  | `_circle` |  |
|  | `_macaddr8` |  |
|  | `_money` |  |
|  | `_bool` |  |
|  | `_bytea` |  |
|  | `_char` |  |
|  | `_name` |  |
|  | `_int2` |  |
|  | `_int2vector` |  |
|  | `_int4` |  |
|  | `_regproc` |  |
|  | `_text` |  |
|  | `_tid` |  |
|  | `_xid` |  |
|  | `_cid` |  |
|  | `_oidvector` |  |
|  | `_bpchar` |  |
|  | `_varchar` |  |
|  | `_int8` |  |
|  | `_point` |  |
|  | `_lseg` |  |
|  | `_path` |  |
|  | `_box` |  |
|  | `_float4` |  |
|  | `_float8` |  |
|  | `_polygon` |  |
|  | `_oid` |  |
|  | `_aclitem` |  |
|  | `_macaddr` |  |
|  | `_inet` |  |
|  | `_timestamp` |  |
|  | `_date` |  |
|  | `_time` |  |
|  | `_timestamptz` |  |
|  | `_interval` |  |
|  | `_numeric` |  |
|  | `_cstring` |  |
|  | `_timetz` |  |
|  | `_bit` |  |
|  | `_varbit` |  |
|  | `_refcursor` |  |
|  | `_regprocedure` |  |
|  | `_regoper` |  |
|  | `_regoperator` |  |
|  | `_regclass` |  |
|  | `_regtype` |  |
|  | `_record` |  |
|  | `_txid_snapshot` |  |
|  | `_uuid` |  |
|  | `_pg_lsn` |  |
|  | `_tsvector` |  |
|  | `_gtsvector` |  |
|  | `_tsquery` |  |
|  | `_regconfig` |  |
|  | `_regdictionary` |  |
|  | `_jsonb` |  |
|  | `_int4range` |  |
|  | `_numrange` |  |
|  | `_tsrange` |  |
|  | `_tstzrange` |  |
|  | `_daterange` |  |
|  | `_int8range` |  |
|  | `_jsonpath` |  |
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
|  | `oid` |  |
|  | `oid8` |  |
|  | `regproc` |  |
|  | `regprocedure` |  |
|  | `regoper` |  |
|  | `regoperator` |  |
|  | `regclass` |  |
|  | `regtype` |  |
|  | `regrole` |  |
|  | `regnamespace` |  |
|  | `regconfig` |  |
|  | `regdictionary` |  |
|  | `regcollation` |  |
|  | `regdatabase` |  |
|  | `xid` |  |
|  | `xid8` |  |
|  | `cid` |  |
|  | `tid` |  |
|  | `pg_lsn` |  |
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
|  | `void` |  |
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
