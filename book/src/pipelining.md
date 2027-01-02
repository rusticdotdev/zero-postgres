# Pipelining

Pipelining allows you to send multiple queries to the server without waiting for the response of each query. This reduces the number of round-trips.

## Basic Pipelining

```rust,ignore
// Prepare statements outside the pipeline
let stmts = conn.prepare_batch(&[
    "SELECT id, name FROM users WHERE active = $1",
    "SELECT COUNT(*) FROM users",
])?;

let (active_users, count) = conn.pipeline(|p| {
    // Queue executions
    p.exec(&stmts[0], (true,))?;
    p.exec(&stmts[1], ())?;

    p.sync();

    // Read results in order
    let active_users: Vec<(i32, String)> = p.read_collect()?;
    let count: Vec<(i64,)> = p.read_collect()?;

    Ok::<_, Error>((active_users, count))
})?;
```

## When the Closure Returns

The library runs a few clean-ups to gracefully finish the pipeline:

- If there is unread data, drain them.
- If `Pipeline::sync()` is not called after `Pipeline::exec()`, sends `SYNC`.
- Decide the return value of `Conn::pipeline()` with the return value of the user closure and any execution error within the user closure.

### Return Value

| Closure Returns | Clean-up | `Conn::pipeline()` Returns |
|---|---|---|
| `Ok(x)` | Succeeded | `Ok(x)` |
| `Ok(x)` | Failed | The clean-up error |
| `Err(e)` | Succeeded or failed | `Err(e)` |
| `Err(e)` | Broke the connection | The clean-up error |

### Statements after the Last `Pipeline::sync()`

| Closure Returns | Execution | Outside a Transaction | Inside a Transaction |
|---|---|---|---|
| `Ok(x)` | All succeeded | Committed | The transaction stays open |
| `Ok(x)` | A statement or the commit failed | Rolled back | The transaction fails |
| `Ok(x)` | Connection broken | Committed or rolled back | Rolled back |
| `Err(e)` | Any | Rolled back | The transaction fails |
