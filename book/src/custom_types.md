# Custom Types

The PostgreSQL type system is flexible. Users and extensions can define custom types in a table called `pg_type`.

To use the custom types with zero-postgres, the library needs to know how to encode and decode them.

## Understanding OID and typename

A custom type's OID is assigned when the type is created, so it can differ from one PostgreSQL server to another.

Because of this, a user should not hardcode the OID of a custom type.
The OIDs should be read from the `pg_type` table in runtime with `conn.load_all_types()` or `conn.load_types()`.

```rust
fn run(mut opts: Opts) -> Result<()> {
    let mut conn = Conn::new(opts.clone())?;
    let registry1: TypeRegistry = conn.load_all_types()?;
    let registry2: TypeRegistry = conn.load_types(&["vector"])?;

    opts.type_registry = Arc::new(registry1);
    let pool = Pool::new(opts)?;
    run_app(pool);
    Ok(())
}
```

## Supporting a new Rust type or PG type

A new Rust type needs to implement `ToWireValue` and `FromWireValue`.
Any proper implementation should reject unknown OIDs.

```rust
pub struct PgVector(pub Vec<f32>);

impl ToWireValue for PgVector {
    fn natural_oid(context: &ConnContext) -> Option<Oid> {
        context.registry().oid_by_name("vector")
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, context: &ConnContext) -> Result<(), ValueEncodeError> {
        if !context.registry().is_named(target_oid, "vector") {
            return Err(ValueEncodeError::type_mismatch::<Self>(target_oid));
        }
        let dimension = u16::try_from(self.0.len()).map_err(|_| {
            ValueEncodeError::out_of_range::<Self>(
                target_oid,
                "PgVector has more than 65535 elements",
            )
        })?;
        buf.extend_from_slice(&(4 + 4 * i32::from(dimension)).to_be_bytes());
        buf.extend_from_slice(&dimension.to_be_bytes());
        buf.extend_from_slice(&0_u16.to_be_bytes());
        for element in &self.0 {
            buf.extend_from_slice(&element.to_be_bytes());
        }
        Ok(())
    }
}

impl FromWireValue<'_> for PgVector {
    fn from_text(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if !context.registry().is_named(oid, "vector") {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let invalid = || ValueDecodeError::malformed::<Self>(oid, "invalid vector text");
        let elements = str::from_utf8(bytes)
            .ok()
            .and_then(|text| text.strip_prefix('[')?.strip_suffix(']'))
            .ok_or_else(invalid)?;
        elements
            .split(',')
            .map(|element| element.trim().parse::<f32>().map_err(|_| invalid()))
            .collect::<Result<Vec<f32>, ValueDecodeError>>()
            .map(Self)
    }

    fn from_binary(oid: Oid, bytes: &[u8], context: &ConnContext) -> Result<Self, ValueDecodeError> {
        if !context.registry().is_named(oid, "vector") {
            return Err(ValueDecodeError::type_mismatch::<Self>(oid));
        }
        let invalid = || ValueDecodeError::malformed::<Self>(oid, "invalid vector binary");
        let (header, elements) = bytes.split_first_chunk::<4>().ok_or_else(invalid)?;
        let dimension = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let (elements, remainder) = elements.as_chunks::<4>();
        if elements.len() != dimension || !remainder.is_empty() {
            return Err(invalid());
        }
        Ok(Self(
            elements
                .iter()
                .map(|element| f32::from_be_bytes(*element))
                .collect(),
        ))
    }
}
```

## Custom types that work without an impl

Some Rust types can read and write custom OIDs learned in runtime.
For example, if your type registry knows about a range type of float64, `PgRange<f64>` just works.

```rust
conn.query_drop("CREATE TYPE floatrange AS RANGE (subtype = float8)")?;

let registry = Arc::new(conn.load_types(&["floatrange"])?);
conn.set_type_registry(registry);

let row: Option<(PgRange<f64>,)> = conn.exec_first("SELECT '[1.5,2.5)'::floatrange", ())?;
assert_eq!(
    row,
    Some((PgRange::NonEmpty {
        lower: Bound::Included(1.5),
        upper: Bound::Excluded(2.5),
    },))
);

let stmt = conn.prepare("SELECT $1::floatrange @> 2.0::float8")?;
let row: Option<(bool,)> = conn.exec_first(&stmt, (1.5..2.5,))?;
assert_eq!(row, Some((true,)));
```

| typtype | Example |
|---|---|
| Array Type | `PgArray<T>` works for known `T` |
| Composite Type | |
| Domain Type | The Rust type of the base type works, such as `String` for a domain over `text` |
| Enum Type | `#[derive(PgEnum)]` on a Rust enum, or `String` |
| Range Type | `PgRange<T>` works for known `T` |
| Multirange Type |  |
| Pseudo-Type | - |

## PgEnum

Enum types can be read and written with `&str` or `String`.
If you want a strict validation and reject unknown value, `PgEnum`.

```rust
#[derive(Debug, PartialEq, PgEnum)]
#[pg_enum(name = "mood", case = "lowercase")]
enum Mood {
    Sad,
    Happy,
}

let registry = Arc::new(conn.load_types(&["mood"])?);
conn.set_type_registry(registry);

let stmt = conn.prepare("SELECT $1::mood")?;

let row: Option<(String,)> = conn.exec_first(&stmt, ("happy",))?;
assert_eq!(row, Some(("happy".to_owned(),)));

let row: Option<(Mood,)> = conn.exec_first(&stmt, (Mood::Happy,))?;
assert_eq!(row, Some((Mood::Happy,)));
```
