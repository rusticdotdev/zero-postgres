# Changelog

## [v0.7.0](https://github.com/rusticdotdev/zero-postgres/compare/derive-v0.6.0...derive-v0.7.0) - 2027-01-02

### <!-- 1 -->Bug fixes
- [**breaking**] read array and range elements that contain quotes or backslashes in `query` as any type that implements `FromWireValue`, instead of failing unless the type also overrides `from_unescaped_text`

### <!-- 3 -->Documentation
- fix the examples of `query_collect`, `exec_foreach_ref`, `derive(RefFromRow)`, `#[from_row(strict)]`, and `PgEnum` that failed when copied, correct the description of `Action::NonFatalError`, remove the claim that an error from the `query_foreach` or `exec_foreach` closure stops the iteration early, and link `Conn::transaction` to the user guide

## [v0.6.0](https://github.com/rusticdotdev/zero-postgres/compare/derive-v0.5.0...derive-v0.6.0) - 2026-12-24

### <!-- 1 -->Bug fixes
- [**breaking**] return an error for a malformed or missing DataRow value
- decode text-format array elements with backslash escapes

## [v0.5.0](https://github.com/rusticdotdev/zero-postgres/compare/derive-v0.4.0...derive-v0.5.0) - 2026-12-15

### <!-- 1 -->Bug fixes
- MaybeUninit memory leak in #[derive(FromRow)]
- [**breaking**] reject duplicate columns in #[derive(FromRow)]
- accept raw identifier and _set-suffixed field names in #[derive(FromRow)]

### <!-- 9 -->Other
- [**breaking**] refactor!: pass ConnContext to conversion traits and handlers
- [**breaking**] refactor!: classify Error by the nature of the failure

## [v0.4.0](https://github.com/rusticdotdev/zero-postgres/compare/derive-v0.3.0...derive-v0.4.0) - 2026-12-02

### <!-- 0 -->New features
- add #[derive(PgEnum)]
- [**breaking**] add TypeRegistry for custom PostgreSQL types ([#98](https://github.com/rusticdotdev/zero-postgres/pull/98))

### <!-- 9 -->Other
- test: add edge cases for type conversions and PgEnum derive

## [v0.3.0](https://github.com/rusticdotdev/zero-postgres/compare/derive-v0.2.0...derive-v0.3.0) - 2026-11-21

### <!-- 1 -->Bug fixes
- make #[derive(RefFromRow)] compile and check every column

## [v0.2.0](https://github.com/elbaro/zero-postgres/compare/derive-v0.1.0...derive-v0.2.0) - 2026-03-02

### <!-- 0 -->New features
- zerocopy exec_foreach_ref

### <!-- 9 -->Other
- [**breaking**] tidy!: rename Error::Protocol to Error::LibraryBug
