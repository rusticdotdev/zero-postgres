use std::sync::Arc;

use diesel::QueryResult;

use crate::conversion::ConnContext;
use crate::error::{RowDecodeError, ValueDecodeError};
use crate::handler::ExtendedHandler;
use crate::protocol::backend::query::{CommandComplete, DataRow, RowDescription};

use super::row::ZeroPgRow;

pub struct ColumnInfo {
    pub name: String,
    pub type_oid: u32,
}

pub struct Cursor {
    columns: Arc<[ColumnInfo]>,
    rows: Vec<Vec<Option<Vec<u8>>>>,
    current: usize,
}

impl Cursor {
    pub(in crate::diesel) fn new(
        columns: Arc<[ColumnInfo]>,
        rows: Vec<Vec<Option<Vec<u8>>>>,
    ) -> Self {
        Self {
            columns,
            rows,
            current: 0,
        }
    }
}

impl Iterator for Cursor {
    type Item = QueryResult<ZeroPgRow>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.current >= self.rows.len() {
            return None;
        }
        let idx = self.current;
        self.current += 1;
        let values = std::mem::take(&mut self.rows[idx]);
        Some(Ok(ZeroPgRow {
            columns: Arc::clone(&self.columns),
            values,
        }))
    }
}

pub(in crate::diesel) struct CollectRawHandler {
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Vec<Option<Vec<u8>>>>,
}

impl CollectRawHandler {
    pub fn new() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
        }
    }
}

impl ExtendedHandler for CollectRawHandler {
    type Error = crate::Error;

    fn result_start(&mut self, cols: RowDescription<'_>) -> crate::Result<()> {
        self.columns = cols
            .iter()
            .map(|f| ColumnInfo {
                name: f.name.to_owned(),
                type_oid: f.type_oid().get(),
            })
            .collect();
        Ok(())
    }

    fn row(
        &mut self,
        cols: RowDescription<'_>,
        row: DataRow<'_>,
        _context: &ConnContext,
    ) -> crate::Result<()> {
        let mut reader = row.reader();
        let mut values = Vec::with_capacity(cols.len());
        for (index, field) in cols.iter().enumerate() {
            let value = reader
                .read_value()
                .map_err(|reason| RowDecodeError::Column {
                    index,
                    source: ValueDecodeError::new::<Vec<u8>>(field.type_oid(), reason),
                })?;
            values.push(value.map(<[u8]>::to_vec));
        }
        self.rows.push(values);
        Ok(())
    }

    fn result_end(&mut self, _complete: CommandComplete<'_>) -> crate::Result<()> {
        Ok(())
    }
}
