# Portal

A portal is a feature of PostgreSQL that can incrementally executes a query fetches the result rows. \
They are useful if the whole result set does not fit into the client memory. \
The server does not keep the result rows after they are sent to the client.

`zero-postgres` provides `UnnamedPortal` and `NamedPortal`.

## Internals

`Prepare` creates an unnamed/named statement.
`Bind` creates an unnamed/named portal.
`Execute` runs the portal.

## Unnamed Portal

An unnamed portal is created by `Conn::exec_portal`.

An unnamed portal lives till
- the end of transaction
- next `Bind` to an unnamed portal
- `Query`
- `Close(unnamed_portal)`
- the end of session

## Named Portal

A named portal is created by `Transaction::exec_portal_named`.

A named portal lives till
- the end of transaction
- `Close(portal_name)`
- the end of session

## Example: Portal-based Iteration

For large result sets, use `exec_portal` to fetch rows incrementally with a handler.

```rust,ignore
let stmt = conn.prepare("SELECT * FROM large_table")?;

conn.exec_portal(&stmt, (), |portal| {
    loop {
        let mut handler = CollectHandler::<(i32, String)>::new();
        let has_more = portal.exec(100, &mut handler)?;
        process(handler.into_rows());
        if !has_more {
            break;
        }
    }
    Ok::<_, Error>(())
})?;
```

You can also use `exec_foreach` on the portal to process rows with a closure:

```rust,ignore
conn.exec_portal(&stmt, (), |portal| {
    while portal.exec_foreach(100, |row: (i32, String)| {
        println!("{}: {}", row.0, row.1);
        Ok::<_, Error>(())
    })? {
        // continues until all rows processed
    }
    Ok::<_, Error>(())
})?;
```

## Example: Interleaving Two Row Streams

Use `tx.exec_portal_named` to create named portals that can be interleaved within a transaction:

```rust,ignore
let stmt1 = conn.prepare("SELECT * FROM table1")?;
let stmt2 = conn.prepare("SELECT * FROM table2")?;

conn.transaction(|conn, tx| {
    let mut portal1 = tx.exec_portal_named(conn, &stmt1, ())?;
    let mut portal2 = tx.exec_portal_named(conn, &stmt2, ())?;

    loop {
        let rows1: Vec<(i32,)> = portal1.exec_collect(conn, 100)?;
        let rows2: Vec<(i32,)> = portal2.exec_collect(conn, 100)?;
        process(rows1, rows2);
        if portal1.is_complete() && portal2.is_complete() {
            break;
        }
    }

    portal1.close(conn)?;
    portal2.close(conn)?;
    tx.commit(conn)
})?;
```

Named portals also support `exec_foreach` for processing rows with a closure:

```rust,ignore
conn.transaction(|conn, tx| {
    let mut portal = tx.exec_portal_named(conn, &stmt, ())?;

    while !portal.is_complete() {
        portal.exec_foreach(conn, 100, |row: (i32, String)| {
            println!("{}: {}", row.0, row.1);
            Ok::<_, Error>(())
        })?;
    }

    portal.close(conn)?;
    tx.commit(conn)
})?;
```
