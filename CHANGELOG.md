# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [v0.15.0](https://github.com/rusticdotdev/zero-postgres/compare/v0.14.0...v0.15.0) - 2027-01-02

### <!-- 0 -->New features
- [**breaking**] return the number of fetched rows from `UnnamedPortal::exec` and `UnnamedPortal::exec_foreach` instead of whether more rows are left, so that `while portal.exec(100, &mut handler)? > 0` also processes the last rows
- read a `NUMERIC` value as `String` in `exec`, not only in `query`
- [**breaking**] pass the results of `Conn::exec_batch` to a handler, add `Conn::exec_batch_drop`, and store no rows when a query or parameter encoding fails
- [**breaking**] add pool_max_lifetime
- [**breaking**] add TCP connect, socket read and write timeouts and rename the async timeouts

### <!-- 1 -->Bug fixes
- return `Ok` from `compio::Conn::close` when the server closes a connection without TLS right after receiving `Terminate`, instead of `unexpected end of file`, which happened when many tasks were running on the same runtime
- [**breaking**] when the closure of `Conn::pipeline` returns `Err`, roll back the statements queued after the last `Pipeline::sync` instead of committing them
- let the server check the bounds of range parameters, so that a range such as `'a'..'B'` is no longer rejected as `Malformed` when the collation of its range type orders `a` before `B`; reversed bounds and ranges such as `1..=i32::MAX` now fail with `Error::Server` instead of `Error::Encode`
- read ranges in `query` whose bounds contain quotes or backslashes, such as a user-defined range over `text`, instead of returning `range bound with an escaped character is not supported`, and reject range text that PostgreSQL never sends, such as `[,5)`
- [**breaking**] split text arrays in `query` at the delimiter of the element type, such as `:` for PostGIS `geometry` and `;` for domains over `box`, instead of always at `,`, and reject array text that PostgreSQL never sends
- [**breaking**] read array and range elements that contain quotes or backslashes in `query` as any type that implements `FromWireValue`, instead of failing unless the type also overrides `from_unescaped_text`
- print the SQLSTATE code, severity, and message of `ServerError` as text in its `Debug` output, instead of a byte array and byte ranges
- reset the async message handler and the type registry when a connection returns to the pool, so that the next user does not inherit the ones set with `set_async_message_handler` or `set_type_registry`
- send `time::OffsetDateTime` values whose UTC date is outside years -9999 to 9999, such as `9999-12-31 23:59:59 -05:30`, instead of panicking
- return `ConversionReason::OutOfRange` when `infinity` is read as, or a value past the `i64` microsecond range is sent from, `time::PrimitiveDateTime` or `time::OffsetDateTime` with the `time/large-dates` feature, instead of converting it to another date
- [**breaking**] reject unknown options in a connection URL, such as `client_timeout.query` and `sslmode`, with `Error::InvalidOpts`, and send only options with the `server_params.` prefix to the server
- reuse a connection returned to the pool while `Pool::get` is retrying a failed connect, instead of returning `Error::Timeout` when the server is at its connection limit
- [**breaking**] return `ConversionReason::PrecisionLoss` from both `query` and `exec` when `rust_decimal::Decimal` cannot hold every decimal place of a `NUMERIC` value, instead of dropping trailing zeros in `exec`
- decode `TIMESTAMPTZ` text with UTC offsets of 100 hours or more, such as `-100:30`, and reject date and time text that PostgreSQL never sends, such as `00044-03-15` and `12:34:56.50`
- decode `DATE` and `TIMESTAMP` values before year 1, such as `0044-03-15 BC`, from text results as `time` and `jiff` types
- [**breaking**] reject another connection in `Transaction::exec_portal_named` even when both connections have the same backend process ID
- [**breaking**] return an error from `Conn::pipeline` when a statement whose result was not read, the commit, or the connection fails after the closure returns `Ok`
- parse server errors and notices that are not valid UTF-8 instead of failing with `Error::Unsupported`
- [**breaking**] return an error from `Conn::transaction` when the closure returns `Ok` after a failed query
- [**breaking**] make `Error::is_connection_broken` return true for the errors of `COPY`, `COMMIT`, and `ROLLBACK` queries that break the connection
- keep `Conn::transaction` from leaving the transaction open when `COMMIT` or `ROLLBACK` is canceled, and return the error when `ROLLBACK` breaks the connection
- [**breaking**] remove `Transaction::commit` and `Transaction::rollback` in favor of returning `Ok` or `Err` from the closure
- return an error instead of panicking when TLS server verification fails
- return the same f64 from query() and exec() for REAL columns
- prevent the sync Conn from hanging on large requests on macOS and fix the sync build on Windows
- strip brackets from IPv6 hosts in URLs
- reject a repeated SCRAM server-first-message during authentication
- [**breaking**] resolve domain OIDs to their root type before every conversion
- [**breaking**] keep Transaction and named portals from outliving the server transaction
- apply client_timeout.pool_get while the sync Pool::get waits for a permit
- validate the TCP keepalive options before connecting
- apply the async query timeout to pipeline cleanup
- reject malformed array text instead of decoding it to wrong values
- reject invalid digit groups and signs when decoding binary NUMERIC

### <!-- 2 -->Performance
- compute binary `NUMERIC` values of up to 8 base-10000 digits in `u128` instead of through text or a digit buffer for `f32`, `f64`, `Decimal`, `BigDecimal`, and `GenericFraction`, write `String` in one allocation, and reduce fractions by dividing out only 2 and 5
- increase `ReadBuffer` capacity from 8KiB to 64KiB

### <!-- 3 -->Documentation
- correct what `Opts::tls_config` does when it is `None`, and set `TlsMode::Pki` in its private CA example so that the connection never falls back to plaintext
- fix the examples of `query_collect`, `exec_foreach_ref`, `derive(RefFromRow)`, `#[from_row(strict)]`, and `PgEnum` that failed when copied, correct the description of `Action::NonFatalError`, remove the claim that an error from the `query_foreach` or `exec_foreach` closure stops the iteration early, and link `Conn::transaction` to the user guide
- list every connection URL option in `Opts::try_from`, including `client_timeout.*` and `server_params.<name>`
- fix the broken User Guide link on the docs.rs front page

### <!-- 9 -->Other
- refactor: rename `BatchStateMachine::cancel` to `BatchStateMachine::raise_error_before_sync`, because canceling means `CancelRequest` in PostgreSQL
- [**breaking**] refactor!: merge `CopyInResponse`, `CopyOutResponse`, and `CopyBothResponse` into `CopyResponse`, and remove message types from `protocol` whose `parse` checked nothing, such as `ParseComplete` and `NoData`
- refactor: convert `NUMERIC` values to and from `String`, `f32`, `f64`, `Decimal`, `BigDecimal`, and `GenericFraction` with shared functions in `numeric_util.rs`
- refactor: implement `FromWireValue` and `ToWireValue` for the 15 `std`, `time`, and `jiff` date and time types with one macro, `impl_temporal_wire_value!`
- test: disable the rustls session cache in the `TlsHandshake` test helper so that the TLS unit tests pass when `DATABASE_URL` points to a server with TLS enabled
- refactor: rename `conversion::datetime_text` to `conversion::temporal_util`
- test: cover every text form the server emits for `DATE`, `TIME`, `TIMESTAMP`, and `TIMESTAMPTZ`
- [**breaking**] refactor!: move the choice of which `COPY` error to return into `CopyOutStateMachine` and `CopyInStateMachine`
- refactor: configure the socket inside connect_tcp

## [v0.14.0](https://github.com/rusticdotdev/zero-postgres/compare/v0.13.0...v0.14.0) - 2026-12-24

This release fixes two notable bugs.

1. A performance bug: we have been unnecessarily parsing the same RowDescription packet every row. This is cached now.
2. A (very rare) edge case: a user can setup a trigger to send N async server messages on a single `INSERT`. This self DDOS can deadlock the client. The state machine is refactored to remove `Action::Write` and `Action::WriteAndRead` and instead use `Action::ReadOrWrite` which concurrently tries both reads and writes. `libpq` also does concurrent reads and writes like this.

The refactoring was so large because the existing tls stream types we use from `rustls` or `compio-tls` did not support the concurrent reads and writes. We implemented our own `TlsStream` on top of the unbuffered API of rustls. The feature `compio-tls` no longer uses the crate `compio-tls`.

### <!-- 0 -->New features
- implement `FromStr` for `TlsMode`
- retry connecting with backoff in `sync::Pool::get`
- ping at most two idle connections and retry connecting in `Pool::get`
- support `?socket=` in the connection string
- [**experimental**] `Conn::copy_in` and `Conn::copy_out`

### <!-- 1 -->Bug fixes
- return Error::Timeout when a client timeout elapses instead of Error::Network
  - because a timeout from `tokio::timeout` does not tell whether it's a network or slow server
- [**breaking**] return an error from Pool::new when pool_max_concurrency is 0
- [**breaking**] read while writing so a blocked send cannot deadlock the connection
- return Error::Unsupported for non-UTF-8 text in a backend message
- return Error::Unsupported for a non-UTF-8 error or notice response
- [**breaking**] return an error for a malformed or missing DataRow value
- return Error::InvalidUsage when COPY runs through query, exec or a pipeline
- stop retrying in the sync Pool::get after client_timeout.pool_get
- accept zero capacity in the tokio Pool and BufferPool
- decode text-format array elements with backslash escapes

### <!-- 2 -->Performance
- parse RowDescription once per result instead of once per row
- build the prepared statement name once instead of on each execution
  - Tested String vs `format_args!()` (zero alloc), and String was faster
- reuse TLS, compio, and OID buffers and keep Oid in wire format (U32BE)

### <!-- 9 -->Other
- [**breaking**] refactor!: make Pipeline::sync and Pipeline::flush not `async fn`.

## [v0.13.0](https://github.com/rusticdotdev/zero-postgres/compare/v0.12.0...v0.13.0) - 2026-12-15

### Important Changes
- `crate::Error` is refactored to a different set of errors.
- APIs that accept user closures now return `Result<T, UserError>` instead of `Result<T, crate::Error>`.
- `encode()/decode()` now accepts `ConnContext` which contains the required server information. For example, a NUMERIC value starting with '0x' is only supported since PG16. This can be checked by reading the server version from the context.
- `Opts::upgrade_to_unix_socket` is removed for simplicity.
- Every server message length is checked against the pre-defined size. This prevents a DDOS during authentication and prevents OOM during query against a wrongly implemented pg server.

### <!-- 1 -->Bug fixes
- [**breaking**] reject date/time conversions that need the session's TimeZone
- [**breaking**] reject a non-ISO DateStyle and a non-UTF8 client_encoding
- parse NUMERIC text parameters by the server version
- [**breaking**] remove upgrade_to_unix_socket
- [**breaking**] reject prepared statements and portals used on another connection
- [**breaking**] reject frontend messages over the server's length limits
- decode timestamptz text as UTC and reject non-ISO DateStyle
- [**breaking**] accept non-UTF-8 passwords and apply SASLprep to SCRAM passwords
- reject more than 65535 parameters instead of truncating the count
- reject a Bind whose parameter count differs from the statement
- return an error instead of panicking on truncated backend messages
- tighten the server message length limit for each message type
- validate the server message length before allocation
- avoid compio pipeline deadlock when requests or results exceed socket buffers
- flush pending TLS records in tokio pipeline reads
- avoid pipeline deadlock when requests or results exceed socket buffers
- [**breaking**] flush instead of sync when reading pipeline results
- mark the connection broken when a transaction closure panics or is cancelled
- route pipeline I/O through Conn::drive
- keep the connection usable after a portal or pipeline error
- handle EmptyQueryResponse when executing a portal
- [**breaking**] keep the connection usable after an exec_portal bind error
- [**breaking**] keep the connection usable after a prepare_batch server error
- [**breaking**] return ConnectionBroken on a broken connection and keep it usable after a decode error
- append to the compio read buffer instead of overwriting it

### <!-- 2 -->Performance
- skip SSLRequest on Unix socket connections
- parse TIME text with a hand-written parser and range-check binary TIME
- move backend parser error construction to a cold function

### <!-- 3 -->Documentation
- fix broken rustdoc links and declare required features for TLS examples
- clarify if int32 is signed or unsigned in the wire-protocol doc
- note the missing trailing-byte check in RowDescription::parse
- fix outdated docstrings
- remove extra sentences from transaction return value
- describe transaction return value
- move wire protocol link to user guide references

### <!-- 9 -->Other
- send NUMERIC and XML parameters in binary format
- [**breaking**] refactor!: pass ConnContext to conversion traits and handlers
- test: add async type-loading and f32 NUMERIC midpoint tests
- refactor: remove unused PipelineSendStateMachine
- refactor: drop broken checks that duplicate the drive guard
- [**breaking**] refactor!: read pipeline results in order without tickets
- [**breaking**] refactor!: classify Error by the nature of the failure
- [**breaking**] refactor!: remove lowlevel_bind and lowlevel_execute
- [**breaking**] refactor!: replace lowlevel_sync with SyncStateMachine
- [**breaking**] refactor!: clean up unused lowlevel_* methods
- refactor: remove drive_batch

## [v0.12.0](https://github.com/rusticdotdev/zero-postgres/compare/v0.11.0...v0.12.0) - 2026-12-02

### Highlights

- Add many built-in types, `PgArray<T>`, `PgRange<T>`, and a macro `PgEnum`,
- Add the support for two more decimal crates, `fraction` and `bigdecimal`.
- Support the registration of custom type with user-provided encode/decode functions.
- [**breaking**] Change the signature of `FromWireValue` and `ToWireValue` to accommodate the custom OIDs.

### <!-- 0 -->New features
- [**breaking**] add TypeRegistry for custom PostgreSQL types ([#98](https://github.com/rusticdotdev/zero-postgres/pull/98))
- add `with-fraction`, `with-bigdecimal`
- add oid, reg*, xid, cid, xid8, oid8 and pg_lsn conversions for u32 and u64
- decode any type as str and String in text format
- add unit conversion for void
- add PgArray conversion for array types
- add xml and numeric conversions for str and String
- add money conversion for i64
- add bit and varbit conversions and the `with-bitvec` feature
- add `PgRange::full`
- add range type conversions
- add macaddr, macaddr8, inet and cidr conversions
- [**breaking**] add ReportedParameters and update it on ParameterStatus
- [**breaking**] extend type conversions and reject lossy ones

### <!-- 1 -->Bug fixes
- correct NUMERIC conversions for f32, f64, Decimal and BigDecimal
- bind str to numeric and xml domains in text format
- reject numeric values that do not fit in rust_decimal::Decimal instead of losing precision
- sync the built-in OID constants with PostgreSQL 19
- remove the natural OID of [u8; 6], [u8; 8] and (IpAddr, u8)

### <!-- 3 -->Documentation
- explain PgEnum, TypeRegistry, custom types
- add with-bitvec
- add type conversion tables
- document the auth-gss feature flag

## [v0.11.0](https://github.com/rusticdotdev/zero-postgres/compare/v0.10.0...v0.11.0) - 2026-11-26

### Summary
- Add all auth methods supported by PostgresQL: SCRAM-SHA-256-PLUS, OAUTHBEARER, GSSAPI, SSPI
- Add client-side timeout options and TCP keepalive
- Refactor `TlsMode`
- Reject \0 byte in the user inputs where it's disallowed
- Add `BufferPool::soft_buffer_cap`
- Many security hardening against malformed server packets
- Redact secrets in `Debug` implemenations

### <!-- 0 -->New features
- [**breaking**] add client timeout options ([#91](https://github.com/rusticdotdev/zero-postgres/pull/91))
- channel binding for RSA-PSS certificates
- SCRAM-SHA-256-PLUS authentication
- GSSAPI and SSPI authentication ([#86](https://github.com/rusticdotdev/zero-postgres/pull/86))
- add OAUTHBEARER authentication and Opts::oauth_discovery_fn
- add Opts::password_fn and Opts::oauth_bearer_token_fn
- add BufferPool::soft_buffer_cap
- [**breaking**] refactor!: introduce a new set of TlsMode

### <!-- 1 -->Bug fixes
- reject message lengths shorter than the length field
- harden connection startup against a misbehaving server
- [**breaking**] reject NUL bytes and empty names in startup parameters
- reject NUL bytes in queries and statement and portal names
- reject invalid NegotiateProtocolVersion and ReadyForQuery fields
- redact secrets in `Debug` implementations
- mark the connection broken when an operation stops mid-response

### <!-- 3 -->Documentation
- add authentication methods and dynamic credentials to the book

### <!-- 9 -->Other

## [v0.10.0](https://github.com/rusticdotdev/zero-postgres/compare/v0.9.0...v0.10.0) - 2026-11-21

### <!-- 0 -->Breaking Changes
- [**breaking**] the `with-chrono` feature is replaced with `with-jiff`
- [**breaking**] rename `SslMode` to `TlsMode`, and the `sslmode` URL parameter to `tls_mode`
- [**breaking**] `native-tls` is replaceed  with `rustls` and `rustls-platform-verifier`

### New Features
- add `Opts::tls_config` for a custom `rustls` config

### <!-- 1 -->Bug fixes
- release the sync pool permit when connecting fails
- make async pools safe to drop without a runtime and limit compio
- percent-decode the user, password and database in connection URLs
- stop capping tracing levels in applications that depend on the crate
- return a decode error for time::Date out of range such as infinity
- prefix the version byte when encoding strings as JSONB
- map Diesel exclusion, restrict and read-only SQLSTATEs to their error kinds
- hold the tokio pool permit until the connection reset finishes
- report rows affected for MERGE

## [v0.9.0](https://github.com/elbaro/zero-postgres/compare/v0.8.0...v0.9.0) - 2026-03-02

### <!-- 0 -->New features
- diesel test
- diesel
- experimental compio
- RefFromRow
- zerocopy exec_foreach_ref

### <!-- 1 -->Bug fixes
- move error draining from drivers into state machines
- drain server errors so the connection can be reused ([#16](https://github.com/elbaro/zero-postgres/pull/16))
- move separateMajorMinor to top-level config

### <!-- 2 -->Performance
- eliminate a temporary allocation from Vec ([#17](https://github.com/elbaro/zero-postgres/pull/17))
- compio streams were not buffered

### <!-- 3 -->Documentation
- document derive feature flag
- add a link to diesel benchmark
- update
- add diesel flag to README

### <!-- 9 -->Other
- tidy: eliminate all clippy warnings in integration tests ([#26](https://github.com/elbaro/zero-postgres/pull/26))
- tidy: relax clippy lints, add clippy.toml, expose PG_EPOCH_JULIAN_DAY
- tidy: remove clippy::integer_division_remainder_used lint
- tidy: suppress redundant clippy restriction lints for --all-features
- tidy: rename remaining Error::Protocol to Error::LibraryBug in compio
- [**breaking**] tidy!: rename Error::Protocol to Error::LibraryBug
- [**breaking**] tidy!: replace IntoStatement Option methods with StatementRef enum
- tidy: eliminate redundant bounds checks and clippy warnings
- tidy: simplify get_conn in error_recovery tests
- [**breaking**] tidy!: rename severity accessors on ServerError for clarity
- tidy: remove redundant test_ prefix from test functions
- tidy: fix trivial clippy warnings and enforce clippy in CI
- infra: grant checks:write permission to security audit
- infra: tune renovate config and normalize dep ranges
- infra: fix renovate hourly limit and branch splitting
- infra: group renovate PRs by breaking changes
- infra: configure renovate
- infra: replace trybuild with compile_fail doc tests
- infra: fix release-plz for multi-packages
- [**breaking**] tidy!: rename feature flags

## [v0.8.0](https://github.com/elbaro/zero-postgres/compare/v0.7.0...v0.8.0) - 2026-01-21

### <!-- 0 -->New features
- add tests for [T], Vec<T> params
- Support [T], Vec<T> as parameters

### <!-- 3 -->Documentation
- revise data type page
- data type conversion

## [v0.7.0](https://github.com/elbaro/zero-postgres/compare/v0.6.0...v0.7.0) - 2026-01-11

### <!-- 1 -->Bug fixes
- [**breaking**] fix async closure API
- [**breaking**] change transaction implicit commit/rollback behavior

### <!-- 3 -->Documentation
- add more explanations

### <!-- 9 -->Other
- [**breaking**] tidy!: rename conn.tx to conn.transaction
- [**breaking**] tidy!: rename TextHandler, BinaryHandler to SimpleHandler, ExtendedHandler

## [v0.6.0](https://github.com/elbaro/zero-postgres/compare/v0.5.0...v0.6.0) - 2026-01-10

### <!-- 1 -->Bug fixes
- [**breaking**] exec_foreach closure returns Result

### <!-- 3 -->Documentation
- remove api reference

## [v0.5.0](https://github.com/elbaro/zero-postgres/compare/v0.4.3...v0.5.0) - 2026-01-10

### <!-- 0 -->New features
- add #[derive(FromRawRow)]

### <!-- 1 -->Bug fixes
- wrong release-plz config
- wrong release-plz config
- use Conn::new instead of Conn::connect in docs

### <!-- 3 -->Documentation
- add mdbook and documentation links
- clarify TLS support is experimental

### <!-- 9 -->Other
- tidy: remove unnecessary pipeline's own buffer

## [v0.4.3](https://github.com/elbaro/zero-postgres/compare/v0.4.2...v0.4.3) - 2025-12-29

### <!-- 1 -->Bug fixes
- gate unix socket code behind cfg(unix)

## [v0.4.2](https://github.com/elbaro/zero-postgres/compare/v0.4.1...v0.4.2) - 2025-12-29

### <!-- 1 -->Bug fixes
- edge case in pipeline API

## [v0.4.1](https://github.com/elbaro/zero-postgres/compare/v0.4.0...v0.4.1) - 2025-12-29

### <!-- 1 -->Bug fixes
- support complex pipeline cases

## [v0.4.0](https://github.com/elbaro/zero-postgres/compare/v0.3.2...v0.4.0) - 2025-12-28

### <!-- 9 -->Other
- [**breaking**] tidy!: rename prefer_unix_socket to upgrade_to_unix_socket
- infra: simplify pr body
- infra: pr body
- infra: pr sections
- infra: allow clippy failure

## [0.3.2](https://github.com/elbaro/zero-postgres/compare/v0.3.1...v0.3.2) - 2025-12-28

### Other

- fix permission

## [0.3.1](https://github.com/elbaro/zero-postgres/compare/v0.3.0...v0.3.1) - 2025-12-28

### Other

- use postgres 18
- change release PR title
- trusted publishing
- setup release-plz
- release-plz
