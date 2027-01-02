# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [v0.15.0](https://github.com/rusticdotdev/zero-postgres/compare/v0.14.0...v0.15.0) - 2027-01-02

v0.15.0 fixes many bugs in encoding/decoding functions and `Conn::transaction` and `Conn::pipeline` cleanup behavior

### <!-- 0 -->New features
- [**breaking**] return the number of fetched rows from `UnnamedPortal::exec` and `UnnamedPortal::exec_foreach` instead of whether more rows are left, so that `while portal.exec(100, &mut handler)? > 0` also processes the last rows
- support reading a `NUMERIC` value as `String` in `exec`
- [**breaking**] add `Conn::exec_batch_drop`
- [**breaking**] add pool_max_lifetime
- [**breaking**] add TCP connect, socket read and write timeouts and rename other timeouts

### <!-- 1 -->Bug fixes
- `Conn::close` now gracefully closes.
- [**breaking**] When the closure of `Conn::pipeline` returns `Err`, roll back the statements queued after the last `Pipeline::sync` instead of committing them
- The library does not check the bound for domain types because it depends on the collation.
- Read ranges whose bounds contain quotes or backslashes
- Reject range text that PostgreSQL never sends, such as `[,5)`
- Correctly parse array text with delimiters
- The SQLSTATE code (`[u8;5]`), severity (`Vec<u8>`), message are now printed as readable strings instead of byte array in `Debug`
- Reset the async message handler and the type registry when a connection returns to the pool
- Send `time::OffsetDateTime` values whose UTC date is outside years -9999 to 9999
- Correctly handle/reject infinity temporal types or numeric type
- Correctly check the supported precision and range of temporal types and numeric types
- Use the platform-specific SystemTime bounds, for example Windows rejects a year befor 1600
- [**breaking**] Reject unknown options in a connection URL. Server parameters should be prefixed with `server_params.`
- Fix a bug where a named portal could be used on a wrong session with the accidentally same server process ID
- Return an error from `Conn::pipeline` when a statement whose result was not read, the commit, or the connection fails after the closure returns `Ok`
- Parse server errors and notices as lossy UTF8 instead of ProtocolBug
- Return an error from `Conn::transaction` when the closure returns `Ok` after a failed query
- Make `Error::is_connection_broken` return true for the errors of `COPY`, `COMMIT`, and `ROLLBACK` queries that break the connection
- Keep `Conn::transaction` from leaving the transaction open when `COMMIT` or `ROLLBACK` is canceled, and return the error when `ROLLBACK` breaks the connection
- [**breaking**] Remove `Transaction::commit` and `Transaction::rollback` in favor of returning `Ok` or `Err` from the closure
- Return an error instead of panicking inside rustls when TLS server verification fails
- Fix that decoding 4 bytes REAL column to f64 gives a different result in query() and exec()
- Prevent the sync Conn from hanging on large requests on macOS
- Strip brackets from IPv6 hosts in URLs (url uses [:::1], but ipv6 accepts no bracket)
- Reject a repeated SCRAM server-first-message during authentication
- Resolve domain OIDs to their root type before every conversion
- Keep Transaction and named portals from outliving the server transaction
- Apply client_timeout.pool_get while the sync Pool::get waits for a permit
- Validate the TCP keepalive options before connecting
- Apply the async query timeout to pipeline cleanup

### <!-- 2 -->Performance
- `NUMERIC` parsing functions handle the large input and small in put separately.
- Increase `ReadBuffer` capacity from 8KiB to 64KiB to reduce the number of syscalls

### <!-- 3 -->Documentation
- Correct the documented behavior of `opts.tls_config=None`
- Fix the broken examples of `query_collect`, `exec_foreach_ref`, `derive(RefFromRow)`, `#[from_row(strict)]`, and `PgEnum` 
- List every connection URL option in `Opts::try_from`, including `client_timeout.*` and `server_params.<name>`
- Fix the broken User Guide link on the docs.rs front page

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
