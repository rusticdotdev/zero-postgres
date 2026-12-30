# Transaction

Transactions ensure a group of operations either all succeed (commit) or all fail (rollback).

## `Conn::transaction`

`Conn::transaction` provides numerous advantages compared to manual `BEGIN`/`COMMIT`/`ROLLBACK`.
The API handles many edge cases correctly, and guarantees the connection is not in transaction after `conn.transaction()` returns.

```rust,ignore
use zero_postgres::sync::Conn;

// Sync
conn.transaction(|conn, _tx| {
    conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",))?;
    conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Bob",))?;
    Ok::<_, Error>(())
})?;


// Async
conn.transaction(async |conn, _tx| {
    conn.exec_drop("INSERT INTO users (name) VALUES ($1)", ("Alice",)).await?;
    Ok::<_, Error>(())
}).await?;
```

If the closure returns `Ok(x)`, the transaction is automatically committed and returns `Ok(x)`.\
If the closure returns `Err(e)`, the transaction is automatically rolled back and returns `Err(e)`.\
If the transaction has an error but the closure returns `Ok(x)`, the library rolls back and returns `Error::InvalidUsage`.

### Edge Cases

`COMMIT` or `ROLLBACK` can fail. They can also be cancelled by another session, in which case the managed API automatically retries.

The table below is the possible scenarios when the user closure returns.

| Transaction Status | Closure Returns | `COMMIT` or `ROLLBACK` | Result | Follow-up by Library |
|---|---|---|---|---|
| `InTransaction` | `Ok(x)` | `COMMIT` | `COMMIT` succeeded | Returns `Ok(x)`. |
| `InTransaction` | `Ok(x)` | `COMMIT` | `COMMIT` failed and the server rolled back the transaction | Returns `Err(Error::Server)`. |
| `InTransaction` | `Ok(x)` | `COMMIT` | `COMMIT` cancelled and the transaction is still open | Sends `ROLLBACK`, then returns `Err(Error::Server)` from `COMMIT`. |
| `InTransaction` | `Ok(x)` | `COMMIT` | Connection broken | Returns `Err(Error::Network)`, `Err(Error::Timeout)`, or `Err(Error::Server)`, depending on the cause.<br>The transaction may or may not have been committed. |
| `Failed` | `Ok(x)` | `ROLLBACK` | `ROLLBACK` succeeded | Returns `Err(Error::InvalidUsage)`. |
| `InTransaction` or `Failed` | `Err(e)` | `ROLLBACK` | `ROLLBACK` succeeded | Returns `Err(e)`. |
| `InTransaction` or `Failed` | Any | `ROLLBACK` | `ROLLBACK` cancelled | Sends `ROLLBACK` again until it is not cancelled. |
| `InTransaction` or `Failed` | Any | `ROLLBACK` | `ROLLBACK` failed | Marks the connection as broken and returns `Err(Error::ProtocolBug)`. |
| `InTransaction` or `Failed` | Any | `ROLLBACK` | Connection broken | Returns `Err(Error::Network)`, `Err(Error::Timeout)`, or `Err(Error::Server)`, depending on the cause. |
| Connection already broken | `Ok(x)` | Not sent | - | Returns `Err(Error::ConnectionBroken)`. |
| Connection already broken | `Err(e)` | Not sent | - | Returns `Err(e)`. |

In any case, the most severe error is returned.

## Nested Transactions

PostgreSQL does not support nested transactions. Calling `Conn::transaction` while already in a transaction returns `Error::InvalidUsage`.
