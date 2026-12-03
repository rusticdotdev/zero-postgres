# Transaction

Transactions ensure a group of operations either all succeed (commit) or all fail (rollback).

## Implicit Commit/Rollback

```rust,ignore
use zero_postgres::sync::Conn;

conn.transaction(|conn, _tx| {
    conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",))?;
    conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Bob",))?;
    Ok(())
})?;
```

If the closure returns `Ok`, the transaction is automatically committed.\
If the closure returns `Err`, the transaction is automatically rolled back.

## Explicit Commit/Rollback

Use `tx.commit()` or `tx.rollback()` for explicit control:

```rust,ignore
conn.transaction(|conn, tx| {
    conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",))?;

    if some_condition {
        tx.commit(conn)
    } else {
        tx.rollback(conn)
    }
})?;
```

## Nested Transactions

Nested transactions are not supported. Calling `transaction` while already in a transaction returns `Error::NestedTransaction`.

## Async Transactions

For async connections, use async closures:

```rust,ignore
use zero_postgres::tokio::Conn;

conn.transaction(async |conn, _tx| {
    conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",)).await?;
    Ok(())
}).await?;
```

## Return Value

`transaction` returns the closure's `Result<R>`, except when the implicit `COMMIT` fails.

| Case | `transaction` returns |
|---|---|
| The closure returns `Ok(r)` and the implicit `COMMIT` succeeds | `Ok(r)` |
| The closure returns `Ok(r)` and the implicit `COMMIT` fails | The `Err` from the implicit `COMMIT` |
| The closure returns `Err(e)` | `Err(e)` |
| The closure ignores the error of a failed query and returns `Ok(r)` | `Ok(r)`, but the server rolls the transaction back |

In the last case the server accepts the implicit `COMMIT` on a failed transaction without an error and performs a rollback instead.
