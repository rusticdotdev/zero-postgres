# Custom Types

The PostgreSQL type system is dynamic; users and extensions can define custom types in a table called `pg_type`.

To pass parameters or decode a query response with custom types, zero-postgres needs to know how to read and write these types.

There are several ways to teach the custom types to zero-postgres.


## `ToWireValue`, `FromWireValue`

A user implements `ToWireValue` and `FromWireValue` for a new type.

```rust
impl ToWireValue for PgVector {
}

impl FromWireValue for PgVector {
}
```

A proper implementation should reject unknown OIDs.
The OID number can vary between PG servers. It's safer to read the OID in runtime.

```rust

static PGVECTOR_OID: OnceLock<u32> = ..;

PGVECTOR_OID.try_init(|| {
    conn.exec("SELECT oid from pg_type WHERE typname=$1", ("pgvector",));
});


impl FromWireValue for PgVector {
    fn ..(oid: &Oid) -> Result<..> {
        if oid == PGVECTOR_OID {
            ...
        } else {
            Err("Unknown OID")
        }
    }
}

```



## `register_type`

```
type_registry.register_type_from_catalog("pgvector", Some((encode_fn, decode_fn)));
type_registry.register_type_locally("pgvector", oid, encode_fn, decode_fn);


```
