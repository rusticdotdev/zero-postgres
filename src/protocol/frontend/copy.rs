//! COPY protocol frontend messages.

use crate::consts::LARGE_MESSAGE_LIMIT_FROM_CLIENT;
use crate::error::{Error, Result};
use crate::protocol::codec::MessageBuilder;

/// Write a CopyData message.
pub fn write_copy_data(buf: &mut Vec<u8>, data: &[u8]) -> Result<()> {
    let mut msg = MessageBuilder::new(buf, super::msg_type::COPY_DATA)?;
    msg.write_bytes(data);
    msg.finish()
}

pub fn begin_copy_data(buf: &mut Vec<u8>) {
    buf.push(super::msg_type::COPY_DATA);
    buf.extend_from_slice(&[0, 0, 0, 0]);
}

pub fn end_copy_data(message: &mut [u8]) -> Result<()> {
    let content_length = message.len().saturating_sub(1);
    match (
        message.split_first_chunk_mut::<5>(),
        u32::try_from(content_length),
    ) {
        (Some(([_, length @ ..], _)), Ok(len)) if len <= LARGE_MESSAGE_LIMIT_FROM_CLIENT => {
            *length = len.to_be_bytes();
            Ok(())
        }
        (None, _) => Err(Error::ProtocolBug("CopyData message was not begun".into())),
        (Some(_), _) => Err(Error::InvalidUsage(format!(
            "message length {content_length} exceeds the server limit {LARGE_MESSAGE_LIMIT_FROM_CLIENT}"
        ))),
    }
}

/// Write a CopyDone message.
pub fn write_copy_done(buf: &mut Vec<u8>) {
    buf.push(super::msg_type::COPY_DONE);
    buf.extend_from_slice(&4_i32.to_be_bytes());
}

/// Write a CopyFail message.
pub fn write_copy_fail(buf: &mut Vec<u8>, error_message: &str) -> Result<()> {
    super::reject_nul_byte(error_message, "CopyFail message")?;
    let mut msg = MessageBuilder::new(buf, super::msg_type::COPY_FAIL)?;
    msg.write_cstr(error_message);
    msg.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_data() {
        let mut buf = Vec::new();
        write_copy_data(&mut buf, b"hello\tworld\n").unwrap();

        assert_eq!(buf[0], b'd');
        let len = i32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]);
        assert_eq!(len as usize, buf.len() - 1);
    }

    #[test]
    fn copy_done() {
        let mut buf = Vec::new();
        write_copy_done(&mut buf);

        assert_eq!(buf.len(), 5);
        assert_eq!(buf[0], b'c');
        assert_eq!(&buf[1..5], &4_i32.to_be_bytes());
    }

    #[test]
    fn copy_fail() {
        let mut buf = Vec::new();
        write_copy_fail(&mut buf, "error occurred").unwrap();

        assert_eq!(buf[0], b'f');
    }

    #[test]
    fn copy_fail_rejects_nul_byte() {
        let mut buf = vec![1, 2, 3];
        let err = write_copy_fail(&mut buf, "bad\0message").unwrap_err();
        assert!(
            matches!(&err, Error::InvalidUsage(message) if message == "NUL byte in CopyFail message"),
            "{err}"
        );
        assert_eq!(buf, [1, 2, 3]);
    }
}
