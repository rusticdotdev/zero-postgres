# Changelog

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
