#[cfg(test)]
#[path = "row_description_buffer_tests.rs"]
mod tests;

use std::borrow::Cow;

use crate::error::Result;
use crate::protocol::backend::RowDescription;
use crate::protocol::backend::query::FieldDescription;

pub(crate) struct RowDescriptionBuffer {
    payload: Vec<u8>,
    fields: Vec<FieldDescription<'static>>,
}

impl RowDescriptionBuffer {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            payload: Vec::with_capacity(capacity),
            fields: Vec::new(),
        }
    }

    pub(crate) fn write(&mut self, write: impl FnOnce(&mut Vec<u8>)) -> Result<()> {
        self.clear();
        write(&mut self.payload);
        // SAFETY: only `fields` keeps this reference. Every method empties `fields` before it
        // changes `payload`, and `row_description` shortens the lifetime to the borrow of `self`.
        let payload: &'static [u8] =
            unsafe { std::slice::from_raw_parts(self.payload.as_ptr(), self.payload.len()) };
        let result = RowDescription::parse_fields(payload, &mut self.fields);
        if result.is_err() {
            self.clear();
        }
        result
    }

    pub(crate) fn row_description(&self) -> RowDescription<'_> {
        RowDescription {
            fields: Cow::Borrowed(&self.fields),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.fields.clear();
        self.payload.clear();
    }

    pub(crate) fn shrink_to(&mut self, capacity: usize) {
        self.clear();
        self.fields
            .shrink_to(capacity / size_of::<FieldDescription<'static>>());
        self.payload.shrink_to(capacity);
    }
}
