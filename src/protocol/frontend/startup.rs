//! Startup and termination messages.

use crate::error::{Error, Result};
use crate::protocol::codec::MessageBuilder;

/// Protocol version 3.0 (0x00030000)
pub const PROTOCOL_VERSION_3_0: i32 = 196608;

/// Protocol version 3.2 (0x00030002)
pub const PROTOCOL_VERSION_3_2: i32 = 196610;

/// SSL request code
pub const SSL_REQUEST_CODE: i32 = 80877103;

/// Cancel request code
pub const CANCEL_REQUEST_CODE: i32 = 80877102;

/// Write an SSLRequest message.
///
/// This is sent before StartupMessage to request TLS encryption.
/// Server responds with single byte: 'S' (accepted) or 'N' (rejected).
pub fn write_ssl_request(buf: &mut Vec<u8>) {
    buf.extend_from_slice(&8_i32.to_be_bytes());
    buf.extend_from_slice(&SSL_REQUEST_CODE.to_be_bytes());
}

/// Write a StartupMessage.
///
/// Parameters is a list of (name, value) pairs.
/// Required: "user" - database username
/// Optional: "database", "options", "replication", "client_encoding", etc.
pub fn write_startup<'a>(
    buf: &mut Vec<u8>,
    params: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<()> {
    write_startup_with_version(buf, PROTOCOL_VERSION_3_2, params)
}

/// Write a StartupMessage with a specific protocol version.
pub fn write_startup_with_version<'a>(
    buf: &mut Vec<u8>,
    version: i32,
    params: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<()> {
    let start = buf.len();
    let mut msg = MessageBuilder::new_startup(buf);
    msg.write_i32(version);

    for (name, value) in params {
        if super::contains_nul_byte(value) {
            msg.buf().truncate(start);
            return Err(Error::InvalidOpts(format!(
                "NUL byte in the value of startup parameter {name:?}"
            )));
        }
        msg.write_cstr(name);
        msg.write_cstr(value);
    }

    // Terminator
    msg.write_u8(0);
    msg.finish()
}

/// Write a CancelRequest message.
///
/// This is sent on a NEW connection to cancel a query running on another connection.
/// The server closes the connection immediately with no response.
///
/// In protocol 3.2, the secret key is variable-length (4-256 bytes).
pub fn write_cancel_request(buf: &mut Vec<u8>, pid: u32, secret_key: &[u8]) -> Result<()> {
    let mut msg = MessageBuilder::new_startup(buf);
    msg.write_i32(CANCEL_REQUEST_CODE);
    msg.write_i32(pid as i32);
    msg.write_bytes(secret_key);
    msg.finish()
}

/// Write a Terminate message.
///
/// Sent to cleanly close the connection.
pub fn write_terminate(buf: &mut Vec<u8>) {
    buf.push(super::msg_type::TERMINATE);
    buf.extend_from_slice(&4_i32.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssl_request() {
        let mut buf = Vec::new();
        write_ssl_request(&mut buf);

        assert_eq!(buf.len(), 8);
        assert_eq!(&buf[0..4], &8_i32.to_be_bytes());
        assert_eq!(&buf[4..8], &SSL_REQUEST_CODE.to_be_bytes());
    }

    #[test]
    fn startup() {
        let mut buf = Vec::new();
        write_startup(&mut buf, [("user", "postgres"), ("database", "test")]).unwrap();

        // Check length is at start
        let len = i32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
        assert_eq!(len as usize, buf.len());

        // Check protocol version
        let version = i32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
        assert_eq!(version, PROTOCOL_VERSION_3_2);
    }

    #[test]
    fn startup_bytes() {
        let mut one_param = Vec::new();
        write_startup(&mut one_param, [("user", "alice")]).unwrap();
        let mut one_param_expected = 20_i32.to_be_bytes().to_vec();
        one_param_expected.extend_from_slice(&[0, 3, 0, 2]);
        one_param_expected.extend_from_slice(b"user\0alice\0\0");
        assert_eq!(one_param, one_param_expected);

        let mut two_params = Vec::new();
        write_startup(&mut two_params, [("user", "alice"), ("database", "")]).unwrap();
        let mut two_params_expected = 30_i32.to_be_bytes().to_vec();
        two_params_expected.extend_from_slice(&[0, 3, 0, 2]);
        two_params_expected.extend_from_slice(b"user\0alice\0database\0\0\0");
        assert_eq!(two_params, two_params_expected);
    }

    #[test]
    fn startup_rejects_nul_byte_in_value() {
        let mut buf = b"prefix".to_vec();
        let err = write_startup(&mut buf, [("user", "alice"), ("database", "d\0b")]).unwrap_err();
        assert!(
            matches!(&err, Error::InvalidOpts(message) if message == "NUL byte in the value of startup parameter \"database\""),
            "{err}"
        );
        assert_eq!(buf, b"prefix");
    }

    #[test]
    fn startup_rejects_packet_over_server_limit() {
        let mut accepted = b"prefix".to_vec();
        write_startup(&mut accepted, [("user", "u".repeat(9989).as_str())]).unwrap();
        assert_eq!(&accepted[6..10], &10_004_i32.to_be_bytes());

        let mut rejected = b"prefix".to_vec();
        let err = write_startup(&mut rejected, [("user", "u".repeat(9990).as_str())]).unwrap_err();
        assert!(
            matches!(&err, Error::InvalidUsage(message) if message == "message length 10005 exceeds the server limit 10004"),
            "{err}"
        );
        assert_eq!(rejected, b"prefix");
    }

    #[test]
    fn terminate() {
        let mut buf = Vec::new();
        write_terminate(&mut buf);

        assert_eq!(buf.len(), 5);
        assert_eq!(buf[0], b'X');
        assert_eq!(&buf[1..5], &4_i32.to_be_bytes());
    }
}
