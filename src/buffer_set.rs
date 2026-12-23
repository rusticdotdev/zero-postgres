//! Buffer set for state machine operations.

use std::ops::Range;

use crate::error::Result;
use crate::protocol::backend::payload_length;

const BUFFER_CAPACITY: usize = 8192;
const HEADER_LENGTH: usize = 5;

#[derive(Default)]
pub struct ReadBuffer {
    bytes: Vec<u8>,
    read_pos: usize,
}

impl ReadBuffer {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
            read_pos: 0,
        }
    }

    pub(crate) fn unread(&self) -> &[u8] {
        self.bytes.get(self.read_pos..).unwrap_or_default()
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    pub(crate) fn unread_mut(&mut self) -> &mut [u8] {
        self.bytes.get_mut(self.read_pos..).unwrap_or_default()
    }

    pub(crate) fn consume(&mut self, length: usize) -> Range<usize> {
        let start = self.read_pos;
        self.read_pos += length;
        start..self.read_pos
    }

    pub(crate) fn discard_consumed(&mut self) {
        self.bytes.drain(..self.read_pos);
        self.read_pos = 0;
    }

    pub(crate) fn reserve_unread(&mut self, length: usize) {
        self.bytes
            .reserve(length.saturating_sub(self.unread().len()));
    }

    pub(crate) fn reserve_spare_capacity(&mut self) -> &mut Vec<u8> {
        if self.bytes.len() == self.bytes.capacity() {
            self.bytes.reserve(BUFFER_CAPACITY);
        }
        &mut self.bytes
    }

    #[cfg(any(feature = "sync-tls", feature = "tokio-tls", feature = "compio-tls"))]
    pub(crate) fn extend_from_slice(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    #[cfg(feature = "compio")]
    pub(crate) fn take(&mut self) -> Vec<u8> {
        std::mem::take(self.reserve_spare_capacity())
    }

    #[cfg(feature = "compio")]
    pub(crate) fn restore(&mut self, bytes: Vec<u8>) {
        self.bytes = bytes;
    }

    fn clear(&mut self) {
        self.bytes.clear();
        self.read_pos = 0;
    }
}

#[derive(Default)]
pub struct WriteBuffer {
    pub(crate) bytes: Vec<u8>,
    write_pos: usize,
}

impl WriteBuffer {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
            write_pos: 0,
        }
    }

    #[cfg(any(
        feature = "sync",
        feature = "tokio",
        feature = "sync-tls",
        feature = "tokio-tls",
        feature = "compio-tls"
    ))]
    pub(crate) fn unsent(&self) -> &[u8] {
        &self.bytes[self.write_pos..]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.write_pos == self.bytes.len()
    }

    #[cfg(any(
        feature = "sync",
        feature = "tokio",
        feature = "sync-tls",
        feature = "tokio-tls",
        feature = "compio-tls"
    ))]
    pub(crate) fn advance(&mut self, sent: usize) {
        self.write_pos += sent;
        if self.write_pos == self.bytes.len() {
            self.clear();
        }
    }

    pub(crate) fn clear(&mut self) {
        self.bytes.clear();
        self.write_pos = 0;
    }

    #[cfg(feature = "compio")]
    pub(crate) fn take(&mut self, replacement: Vec<u8>) -> (Vec<u8>, usize) {
        let write_pos = std::mem::take(&mut self.write_pos);
        (std::mem::replace(&mut self.bytes, replacement), write_pos)
    }
}

/// Buffer set for state machine operations.
pub struct BufferSet {
    pub(crate) read_buffer: ReadBuffer,
    payload: Range<usize>,
    pub(crate) write_buffer: WriteBuffer,
    /// Column buffer for storing RowDescription payload
    pub column_buffer: Vec<u8>,
    /// Type byte of the last message read
    pub type_byte: u8,
}

impl BufferSet {
    /// Create a new buffer set.
    pub fn new() -> Self {
        Self {
            read_buffer: ReadBuffer::with_capacity(BUFFER_CAPACITY),
            payload: 0..0,
            write_buffer: WriteBuffer::with_capacity(BUFFER_CAPACITY),
            column_buffer: Vec::with_capacity(512),
            type_byte: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.read_buffer.clear();
        self.payload = 0..0;
        self.write_buffer.clear();
        self.column_buffer.clear();
        self.type_byte = 0;
    }

    pub(crate) fn shrink_to(&mut self, capacity: usize) {
        self.read_buffer.bytes.shrink_to(capacity);
        self.write_buffer.bytes.shrink_to(capacity);
        self.column_buffer.shrink_to(capacity);
    }

    pub fn payload(&self) -> &[u8] {
        &self.read_buffer.bytes[self.payload.clone()]
    }

    pub fn save_column_buffer(&mut self) {
        self.column_buffer.clear();
        self.column_buffer
            .extend_from_slice(&self.read_buffer.bytes[self.payload.clone()]);
    }

    pub fn write_messages<T>(
        &mut self,
        write: impl FnOnce(&mut Vec<u8>) -> Result<T>,
    ) -> Result<T> {
        let length = self.write_buffer.bytes.len();
        let result = write(&mut self.write_buffer.bytes);
        if result.is_err() {
            self.write_buffer.bytes.truncate(length);
        }
        result
    }

    pub(crate) fn has_unread(&self) -> bool {
        !self.read_buffer.unread().is_empty()
    }

    pub(crate) fn take_u8(&mut self) -> Option<u8> {
        let byte = *self.read_buffer.unread().first()?;
        let end = self.read_buffer.consume(1).end;
        self.payload = end..end;
        Some(byte)
    }

    pub(crate) fn next_message(&mut self, max_length: Option<u32>) -> Result<bool> {
        let unread = self.read_buffer.unread();
        let header = unread.first_chunk::<HEADER_LENGTH>().copied();
        let message_length = match header {
            Some([type_byte, length_bytes @ ..]) => {
                HEADER_LENGTH + payload_length(type_byte, length_bytes, max_length)?
            }
            None => 0,
        };
        match header {
            Some([type_byte, ..]) if message_length <= unread.len() => {
                let message = self.read_buffer.consume(message_length);
                self.payload = message.start + HEADER_LENGTH..message.end;
                self.type_byte = type_byte;
                Ok(true)
            }
            _ => {
                self.read_buffer.discard_consumed();
                self.payload = 0..0;
                self.read_buffer.reserve_unread(message_length);
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
impl BufferSet {
    pub(crate) fn receive(&mut self, type_byte: u8, payload: &[u8]) {
        self.read_buffer.bytes.push(type_byte);
        self.read_buffer
            .bytes
            .extend_from_slice(&(payload.len() as u32 + 4).to_be_bytes());
        self.read_buffer.bytes.extend_from_slice(payload);
    }
}

impl Default for BufferSet {
    fn default() -> Self {
        Self::new()
    }
}
