# Data Types


## Simple Query (Text Protocol)


A simple query has no parameter. The response types are always UTF-8 strings (`&str` / `String`).

In the example below, the library converts two strings to the user-requested `(i32, String)`.

{{#include data_types_simple.svg}}

{{#include data_types_simple_flow.svg}}




## Extended Query (Binary Protocol)

### with PreparedStatement

{{#include data_types_extended_prepared.svg}}


The PostgreSQL server returns the prepared statement with types of `$1` and `$2` inferred from the SQL.
This information is stored in `stmt` and the library knows that `(18, true)` should be converted to `(INT4, BOOL)`.

{{#include data_types_extended_prepared_flow.svg}}

### without PreparedStatement

{{#include data_types_extended_direct.svg}}


Because the library has no chance to receive the type information of `$1` and `$2` from the server, the library has to guess their types in client-side.

Each Rust type is mapped to its [natural OIDs](natural_oid_table.md).

The PostgreSQL supports an implicit cast (See [pg_cast](pg_cast.md)), so the natural OID does not have to be exact.
You can just pass Rust `i16` (16 bits) to PostgreSQL `INT8` (64 bits).

{{#include data_types_extended_direct_flow.svg}}
