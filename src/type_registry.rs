#[cfg(test)]
#[path = "type_registry_tests.rs"]
mod tests;

use std::sync::{Arc, LazyLock};

use crate::conversion::{FromRow, PgArray, ToWireValue};
use crate::error::{Error, Result};
use crate::protocol::backend::query::{DataRow, FieldDescription};
use crate::protocol::types::{FormatCode, Oid, oid};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgType {
    pub oid: Oid,
    pub schema: String,
    pub name: String,
    pub kind: PgTypeKind,
    pub same_wire_format_as: Option<Oid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgTypeKind {
    Base,
    Enum,
    Domain { base: Oid },
    Array { element: Oid },
    Range { subtype: Oid },
    Multirange { range: Oid },
    Composite { fields: Vec<(String, Oid)> },
}

#[derive(Debug, Clone, Copy)]
struct WireOid {
    oid: Oid,
    wire_oid: Oid,
}

#[derive(Debug, Clone, Default)]
pub struct TypeRegistry {
    wire_oids: Vec<WireOid>,
    indices_sorted_by_name: Vec<u32>,
    types: Vec<PgType>,
}

pub(crate) static EMPTY_TYPE_REGISTRY: LazyLock<Arc<TypeRegistry>> =
    LazyLock::new(|| Arc::new(TypeRegistry::default()));

fn wire_oid_in_sorted_types(types: &[PgType], oid: Oid) -> Oid {
    let mut wire_oid = oid;
    for _ in 0..=types.len() {
        let pg_type = types
            .binary_search_by_key(&wire_oid, |existing| existing.oid)
            .ok()
            .and_then(|index| types.get(index));
        let Some(pg_type) = pg_type else {
            return wire_oid;
        };
        wire_oid = match (&pg_type.kind, pg_type.same_wire_format_as) {
            (PgTypeKind::Domain { base }, _) => *base,
            (_, Some(same_wire_format_as)) => same_wire_format_as,
            (PgTypeKind::Enum, None) => return oid::TEXT,
            (_, None) => return wire_oid,
        };
    }
    oid
}

impl FromIterator<PgType> for TypeRegistry {
    fn from_iter<I: IntoIterator<Item = PgType>>(iter: I) -> Self {
        let mut types: Vec<PgType> = iter.into_iter().collect();
        if !types.is_sorted_by_key(|pg_type| pg_type.oid) {
            types.sort_by_key(|pg_type| pg_type.oid);
        }
        types.dedup_by(|later, earlier| {
            let same_oid = later.oid == earlier.oid;
            if same_oid {
                core::mem::swap(later, earlier);
            }
            same_oid
        });
        let wire_oids = types
            .iter()
            .map(|pg_type| WireOid {
                oid: pg_type.oid,
                wire_oid: wire_oid_in_sorted_types(&types, pg_type.oid),
            })
            .collect();
        let mut indices_sorted_by_name: Vec<u32> = (0..types.len() as u32).collect();
        indices_sorted_by_name.sort_unstable_by_key(|&index| {
            types
                .get(index as usize)
                .map(|pg_type| pg_type.name.as_str())
        });
        Self {
            wire_oids,
            indices_sorted_by_name,
            types,
        }
    }
}

macro_rules! load_sql {
    ($with:literal, $from:literal) => {
        concat!(
            $with,
            "\
SELECT
    t.oid::int8,
    n.nspname::text,
    t.typname::text,
    ascii(t.typtype::text),
    ascii(t.typcategory::text),
    t.typelem::int8,
    t.typbasetype::int8,
    r.rngsubtype::int8,
    mr.rngtypid::int8,
    COALESCE(p.prosrc = 'textsend', false),
    a.names,
    a.type_oids
FROM ",
            $from,
            "
JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
LEFT JOIN pg_catalog.pg_class c ON c.oid = t.typrelid
LEFT JOIN pg_catalog.pg_type e ON e.oid = t.typelem
LEFT JOIN pg_catalog.pg_class ec ON ec.oid = e.typrelid
LEFT JOIN pg_catalog.pg_range r ON r.rngtypid = t.oid
LEFT JOIN pg_catalog.pg_range mr ON mr.rngmultitypid = t.oid
LEFT JOIN pg_catalog.pg_proc p ON p.oid = t.typsend::oid
LEFT JOIN LATERAL (
    SELECT
        array_agg(attname::text ORDER BY attnum) AS names,
        array_agg(atttypid::int8 ORDER BY attnum) AS type_oids
    FROM pg_catalog.pg_attribute
    WHERE attrelid = t.typrelid AND attnum > 0 AND NOT attisdropped
) a ON t.typtype = 'c'
WHERE t.oid >= 10000
  AND (c.relkind IS NULL OR c.relkind = 'c')
  AND (ec.relkind IS NULL OR ec.relkind = 'c')
ORDER BY t.oid"
        )
    };
}

impl TypeRegistry {
    fn index_of(&self, oid: Oid) -> Option<usize> {
        self.wire_oids
            .binary_search_by_key(&oid, |existing| existing.oid)
            .ok()
    }

    pub fn get(&self, oid: Oid) -> Option<&PgType> {
        self.types.get(self.index_of(oid)?)
    }

    pub fn oid_by_name(&self, name: &str) -> Option<Oid> {
        let name_at = |index: &u32| {
            self.types
                .get(*index as usize)
                .map(|pg_type| pg_type.name.as_str())
        };
        let first = self
            .indices_sorted_by_name
            .partition_point(|index| name_at(index) < Some(name));
        let mut indices_with_name = self
            .indices_sorted_by_name
            .get(first..)?
            .iter()
            .take_while(|index| name_at(index) == Some(name));
        let pg_type = self.types.get(*indices_with_name.next()? as usize)?;
        indices_with_name.next().is_none().then_some(pg_type.oid)
    }

    pub fn is_named(&self, oid: Oid, name: &str) -> bool {
        self.get(oid).is_some_and(|pg_type| pg_type.name == name)
    }

    pub fn wire_oid(&self, oid: Oid) -> Oid {
        self.index_of(oid)
            .and_then(|index| self.wire_oids.get(index))
            .map_or(oid, |existing| existing.wire_oid)
    }

    /// Returns the preferred format code for a given OID.
    ///
    /// Most types use binary format for efficiency, but some types
    /// (like NUMERIC) use text format because the binary encoding
    /// is complex and text is equally efficient.
    pub fn preferred_format(&self, oid: Oid) -> FormatCode {
        match self.wire_oid(oid) {
            oid::NUMERIC => FormatCode::Text,
            // The text format uses the client encoding instead of <?xml encoding=".."?>
            oid::XML => FormatCode::Text,
            _ => FormatCode::Binary,
        }
    }

    pub(crate) const LOAD_ALL_SQL: &'static str = load_sql!("", "pg_catalog.pg_type t");

    pub(crate) const LOAD_NAMED_SQL: &'static str = load_sql!(
        "\
WITH RECURSIVE named(oid) AS (
    SELECT oid FROM pg_catalog.pg_type WHERE typname = ANY($1::text[])
    UNION
    SELECT related.oid
    FROM named
    JOIN pg_catalog.pg_type t ON t.oid = named.oid
    LEFT JOIN pg_catalog.pg_range r ON r.rngtypid = t.oid
    LEFT JOIN pg_catalog.pg_range mr ON mr.rngmultitypid = t.oid
    CROSS JOIN LATERAL (
        VALUES
            (t.typarray),
            (t.typelem),
            (t.typbasetype),
            (r.rngsubtype),
            (r.rngmultitypid),
            (mr.rngtypid)
        UNION ALL
        SELECT atttypid
        FROM pg_catalog.pg_attribute
        WHERE attrelid = t.typrelid AND attnum > 0 AND NOT attisdropped
    ) related(oid)
    WHERE related.oid >= 10000
)
",
        "named JOIN pg_catalog.pg_type t ON t.oid = named.oid"
    );

    pub(crate) fn from_catalog(catalog_types: Vec<CatalogPgType>) -> Self {
        catalog_types
            .into_iter()
            .map(|catalog_type| catalog_type.0)
            .collect()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TypeNames<'a>(pub(crate) &'a [&'a str]);

impl ToWireValue for TypeNames<'_> {
    fn natural_oid(_registry: &TypeRegistry) -> Option<Oid> {
        Some(oid::TEXT_ARRAY)
    }

    fn encode(&self, target_oid: Oid, buf: &mut Vec<u8>, _registry: &TypeRegistry) -> Result<()> {
        match target_oid {
            oid::TEXT_ARRAY => {
                let names_length: usize = self.0.iter().map(|name| 4 + name.len()).sum();
                buf.extend_from_slice(&((20 + names_length) as i32).to_be_bytes());
                buf.extend_from_slice(&1_i32.to_be_bytes());
                buf.extend_from_slice(&0_i32.to_be_bytes());
                buf.extend_from_slice(&oid::TEXT.to_be_bytes());
                buf.extend_from_slice(&(self.0.len() as i32).to_be_bytes());
                buf.extend_from_slice(&1_i32.to_be_bytes());
                for name in self.0 {
                    buf.extend_from_slice(&(name.len() as i32).to_be_bytes());
                    buf.extend_from_slice(name.as_bytes());
                }
                Ok(())
            }
            _ => Err(Error::type_mismatch(oid::TEXT_ARRAY, target_oid)),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CatalogPgType(pub(crate) PgType);

#[derive(Debug, Clone)]
pub(crate) struct CatalogRow {
    pub(crate) oid: Oid,
    pub(crate) schema: String,
    pub(crate) name: String,
    pub(crate) typtype: i32,
    pub(crate) typcategory: i32,
    pub(crate) typelem: Oid,
    pub(crate) typbasetype: Oid,
    pub(crate) range_subtype: Option<Oid>,
    pub(crate) range_of_multirange: Option<Oid>,
    pub(crate) typsend_is_textsend: bool,
    pub(crate) attribute_names: Option<PgArray<String>>,
    pub(crate) attribute_type_oids: Option<PgArray<Oid>>,
}

impl TryFrom<CatalogRow> for PgType {
    type Error = Error;

    fn try_from(row: CatalogRow) -> Result<Self> {
        let typtype = u8::try_from(row.typtype).unwrap_or(0);
        let typcategory = u8::try_from(row.typcategory).unwrap_or(0);
        let kind = match (typtype, typcategory) {
            (b'e', _) => PgTypeKind::Enum,
            (b'd', _) => PgTypeKind::Domain {
                base: row.typbasetype,
            },
            (b'r', _) => PgTypeKind::Range {
                subtype: row.range_subtype.ok_or_else(|| {
                    Error::Decode(format!("range type {} has no pg_range row", row.oid))
                })?,
            },
            (b'm', _) => PgTypeKind::Multirange {
                range: row.range_of_multirange.ok_or_else(|| {
                    Error::Decode(format!("multirange type {} has no pg_range row", row.oid))
                })?,
            },
            (b'c', _) => {
                let names = row.attribute_names.map(PgArray::into_elements);
                let type_oids = row.attribute_type_oids.map(PgArray::into_elements);
                PgTypeKind::Composite {
                    fields: names
                        .unwrap_or_default()
                        .into_iter()
                        .zip(type_oids.unwrap_or_default())
                        .collect(),
                }
            }
            (b'b', b'A') => PgTypeKind::Array {
                element: row.typelem,
            },
            _ => PgTypeKind::Base,
        };
        let same_wire_format_as =
            (kind == PgTypeKind::Base && row.typsend_is_textsend).then_some(oid::TEXT);
        Ok(Self {
            oid: row.oid,
            schema: row.schema,
            name: row.name,
            kind,
            same_wire_format_as,
        })
    }
}

type CatalogColumns = (
    Oid,
    String,
    String,
    i32,
    i32,
    Oid,
    Oid,
    Option<Oid>,
    Option<Oid>,
    bool,
    Option<PgArray<String>>,
    Option<PgArray<Oid>>,
);

impl From<CatalogColumns> for CatalogRow {
    fn from(columns: CatalogColumns) -> Self {
        let (
            oid,
            schema,
            name,
            typtype,
            typcategory,
            typelem,
            typbasetype,
            range_subtype,
            range_of_multirange,
            typsend_is_textsend,
            attribute_names,
            attribute_type_oids,
        ) = columns;
        Self {
            oid,
            schema,
            name,
            typtype,
            typcategory,
            typelem,
            typbasetype,
            range_subtype,
            range_of_multirange,
            typsend_is_textsend,
            attribute_names,
            attribute_type_oids,
        }
    }
}

impl<'a> FromRow<'a> for CatalogPgType {
    fn from_row_text(
        cols: &[FieldDescription],
        row: DataRow<'a>,
        types: &TypeRegistry,
    ) -> Result<Self> {
        PgType::try_from(CatalogRow::from(CatalogColumns::from_row_text(
            cols, row, types,
        )?))
        .map(Self)
    }

    fn from_row_binary(
        cols: &[FieldDescription],
        row: DataRow<'a>,
        types: &TypeRegistry,
    ) -> Result<Self> {
        PgType::try_from(CatalogRow::from(CatalogColumns::from_row_binary(
            cols, row, types,
        )?))
        .map(Self)
    }
}
