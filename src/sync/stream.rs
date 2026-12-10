use std::io::{BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(feature = "sync-tls")]
use std::sync::Arc;

use rustix::event::{PollFd, PollFlags, poll};
#[cfg(feature = "sync-tls")]
use rustls::{ClientConnection, StreamOwned};

use crate::buffer_set::BufferSet;
use crate::error::{Error, Result};

pub enum Stream {
    Tcp(BufReader<TcpStream>),
    #[cfg(feature = "sync-tls")]
    Tls(BufReader<Box<StreamOwned<ClientConnection, TcpStream>>>),
    #[cfg(unix)]
    Unix(BufReader<UnixStream>),
}

impl Stream {
    pub fn tcp(stream: TcpStream) -> Self {
        Self::Tcp(BufReader::new(stream))
    }

    #[cfg(unix)]
    pub fn unix(stream: UnixStream) -> Self {
        Self::Unix(BufReader::new(stream))
    }

    /// Upgrade a TCP stream to TLS.
    ///
    /// Returns an error if this is not a TCP stream or if the TLS handshake fails.
    #[cfg(feature = "sync-tls")]
    pub fn upgrade_to_tls(self, host: &str, config: Arc<rustls::ClientConfig>) -> Result<Self> {
        match self {
            Stream::Tcp(buf_reader) => {
                if !buf_reader.buffer().is_empty() {
                    return Err(crate::error::Error::ProtocolBug(
                        "Received unencrypted data after the SSL response".into(),
                    ));
                }
                let mut tcp_stream = buf_reader.into_inner();
                let mut conn = ClientConnection::new(config, crate::tls::server_name(host)?)?;
                // Finish the handshake now so that TLS errors surface here instead of
                // on the first query.
                while conn.is_handshaking() {
                    conn.complete_io(&mut tcp_stream)
                        .map_err(crate::tls::handshake_error)?;
                }
                Ok(Stream::Tls(BufReader::new(Box::new(StreamOwned::new(
                    conn, tcp_stream,
                )))))
            }
            Stream::Tls(_) => Err(crate::error::Error::ProtocolBug(
                "Stream is already TLS".into(),
            )),
            #[cfg(unix)]
            Stream::Unix(_) => Err(crate::error::Error::ProtocolBug(
                "Cannot upgrade Unix socket to TLS".into(),
            )),
        }
    }

    #[cfg(feature = "sync-tls")]
    pub fn tls_server_end_point(&self) -> Option<Vec<u8>> {
        match self {
            Stream::Tls(buf_reader) => crate::tls::tls_server_end_point(
                buf_reader.get_ref().conn.peer_certificates()?.first()?,
            ),
            Stream::Tcp(_) => None,
            #[cfg(unix)]
            Stream::Unix(_) => None,
        }
    }

    pub fn read_u8(&mut self) -> std::io::Result<u8> {
        let mut buf = [0u8; 1];
        let n = match self {
            Stream::Tcp(r) => r.read(&mut buf),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => r.read(&mut buf),
            #[cfg(unix)]
            Stream::Unix(r) => r.read(&mut buf),
        }?;
        if n == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        Ok(buf[0])
    }

    /// Read a PostgreSQL message into the buffer set.
    pub fn read_message(
        &mut self,
        buffer_set: &mut BufferSet,
        max_length: Option<usize>,
    ) -> Result<()> {
        buffer_set.type_byte = self.read_u8()?;

        let mut length_bytes = [0u8; 4];
        self.read_exact(&mut length_bytes)?;
        let payload_len = payload_length(length_bytes, max_length)?;
        buffer_set.read_buffer.clear();
        buffer_set.read_buffer.resize(payload_len, 0);
        self.read_exact(&mut buffer_set.read_buffer)?;

        Ok(())
    }

    pub fn read_message_while_writing(
        &mut self,
        buffer_set: &mut BufferSet,
        write_pos: &mut usize,
    ) -> Result<()> {
        if !self.has_unsent(&buffer_set.write_buffer, *write_pos) {
            return self.read_message(buffer_set, None);
        }
        let BufferSet {
            read_buffer,
            write_buffer,
            type_byte,
            ..
        } = buffer_set;
        self.set_nonblocking(true)?;
        let result = self.read_message_nonblocking(type_byte, read_buffer, write_buffer, write_pos);
        let restored = self.set_nonblocking(false);
        if *write_pos == write_buffer.len() {
            write_buffer.clear();
            *write_pos = 0;
        }
        result?;
        restored?;
        Ok(())
    }

    fn read_message_nonblocking(
        &mut self,
        type_byte: &mut u8,
        read_buffer: &mut Vec<u8>,
        write_buffer: &[u8],
        write_pos: &mut usize,
    ) -> Result<()> {
        let mut header = [0u8; 5];
        self.read_exact_while_writing(&mut header, write_buffer, write_pos)?;
        let [header_type_byte, length_bytes @ ..] = header;
        let payload_len = payload_length(length_bytes, None)?;
        *type_byte = header_type_byte;
        read_buffer.clear();
        read_buffer.resize(payload_len, 0);
        self.read_exact_while_writing(read_buffer, write_buffer, write_pos)
    }

    fn read_exact_while_writing(
        &mut self,
        dst: &mut [u8],
        write_buffer: &[u8],
        write_pos: &mut usize,
    ) -> Result<()> {
        let mut filled = 0;
        while filled < dst.len() {
            let sent = match self.has_unsent(write_buffer, *write_pos) {
                true => self.try_write(write_buffer, write_pos)?,
                false => false,
            };
            match (sent, self.try_read(&mut dst[filled..])?) {
                (_, Some(received)) => filled += received,
                (true, None) => {}
                (false, None) => self.wait(self.has_unsent(write_buffer, *write_pos))?,
            }
        }
        Ok(())
    }

    fn has_unsent(&self, write_buffer: &[u8], write_pos: usize) -> bool {
        write_pos < write_buffer.len() || self.tls_wants_write()
    }

    fn tls_wants_write(&self) -> bool {
        match self {
            Stream::Tcp(_) => false,
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => r.get_ref().conn.wants_write(),
            #[cfg(unix)]
            Stream::Unix(_) => false,
        }
    }

    fn set_nonblocking(&self, nonblocking: bool) -> std::io::Result<()> {
        match self {
            Stream::Tcp(r) => r.get_ref().set_nonblocking(nonblocking),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => r.get_ref().sock.set_nonblocking(nonblocking),
            #[cfg(unix)]
            Stream::Unix(r) => r.get_ref().set_nonblocking(nonblocking),
        }
    }

    fn try_read(&mut self, dst: &mut [u8]) -> Result<Option<usize>> {
        let read = match self {
            Stream::Tcp(r) => r.read(dst),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => match r.buffer().is_empty() {
                true => read_tls_plaintext(r.get_mut(), dst),
                false => r.read(dst),
            },
            #[cfg(unix)]
            Stream::Unix(r) => r.read(dst),
        };
        match read {
            Ok(0) => Err(std::io::Error::from(ErrorKind::UnexpectedEof).into()),
            Ok(received) => Ok(Some(received)),
            Err(error) if is_would_block(&error) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn try_write(&mut self, write_buffer: &[u8], write_pos: &mut usize) -> Result<bool> {
        let unsent = &write_buffer[*write_pos..];
        match self {
            Stream::Tcp(r) => write_to_socket(r.get_mut(), unsent, write_pos),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => write_tls(r.get_mut(), unsent, write_pos),
            #[cfg(unix)]
            Stream::Unix(r) => write_to_socket(r.get_mut(), unsent, write_pos),
        }
    }

    fn wait(&self, writable: bool) -> std::io::Result<()> {
        let flags = match writable {
            true => PollFlags::IN | PollFlags::OUT,
            false => PollFlags::IN,
        };
        let polled = match self {
            Stream::Tcp(r) => poll(&mut [PollFd::new(r.get_ref(), flags)], None),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => poll(&mut [PollFd::new(&r.get_ref().sock, flags)], None),
            #[cfg(unix)]
            Stream::Unix(r) => poll(&mut [PollFd::new(r.get_ref(), flags)], None),
        };
        match polled {
            Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
            Err(errno) => Err(errno.into()),
        }
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> std::io::Result<()> {
        match self {
            Stream::Tcp(r) => r.read_exact(buf),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => r.read_exact(buf),
            #[cfg(unix)]
            Stream::Unix(r) => r.read_exact(buf),
        }
    }

    pub fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        match self {
            Stream::Tcp(r) => r.get_mut().write_all(buf),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => r.get_mut().write_all(buf),
            #[cfg(unix)]
            Stream::Unix(r) => r.get_mut().write_all(buf),
        }
    }

    /// TlsStream writing is buffered
    pub fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Tcp(r) => r.get_mut().flush(),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(r) => r.get_mut().flush(),
            #[cfg(unix)]
            Stream::Unix(r) => r.get_mut().flush(),
        }
    }

    pub fn is_tcp_loopback(&self) -> bool {
        match self {
            Self::Tcp(r) => r
                .get_ref()
                .peer_addr()
                .map(|addr| addr.ip().is_loopback())
                .unwrap_or(false),
            #[cfg(feature = "sync-tls")]
            Self::Tls(r) => r
                .get_ref()
                .get_ref()
                .peer_addr()
                .map(|addr| addr.ip().is_loopback())
                .unwrap_or(false),
            #[cfg(unix)]
            Self::Unix(_) => false,
        }
    }
}

fn payload_length(length_bytes: [u8; 4], max_length: Option<usize>) -> Result<usize> {
    let length = u32::from_be_bytes(length_bytes) as usize;
    match max_length {
        _ if length < 4 => Err(Error::ProtocolBug(format!(
            "message length {length} is shorter than its own 4-byte length field"
        ))),
        Some(max_length) if length > max_length => Err(Error::ProtocolBug(format!(
            "message length {length} exceeds the limit of {max_length}"
        ))),
        _ => Ok(length - 4),
    }
}

fn is_would_block(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

fn write_to_socket<W: Write>(socket: &mut W, unsent: &[u8], write_pos: &mut usize) -> Result<bool> {
    match socket.write(unsent) {
        Ok(0) => Err(std::io::Error::from(ErrorKind::WriteZero).into()),
        Ok(written) => {
            *write_pos += written;
            Ok(true)
        }
        Err(error) if is_would_block(&error) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(feature = "sync-tls")]
fn read_tls_plaintext(
    tls: &mut StreamOwned<ClientConnection, TcpStream>,
    dst: &mut [u8],
) -> std::io::Result<usize> {
    match tls.conn.reader().read(dst) {
        Err(error) if error.kind() == ErrorKind::WouldBlock => {
            match tls.conn.read_tls(&mut tls.sock)? {
                0 => Err(ErrorKind::UnexpectedEof.into()),
                _ => {
                    tls.conn.process_new_packets().map_err(|tls_error| {
                        std::io::Error::new(ErrorKind::InvalidData, tls_error)
                    })?;
                    tls.conn.reader().read(dst)
                }
            }
        }
        read => read,
    }
}

#[cfg(feature = "sync-tls")]
fn write_tls(
    tls: &mut StreamOwned<ClientConnection, TcpStream>,
    unsent: &[u8],
    write_pos: &mut usize,
) -> Result<bool> {
    let accepted = tls.conn.writer().write(unsent)?;
    *write_pos += accepted;
    let mut pushed = false;
    while tls.conn.wants_write() {
        match tls.conn.write_tls(&mut tls.sock) {
            Ok(0) => return Err(std::io::Error::from(ErrorKind::WriteZero).into()),
            Ok(_) => pushed = true,
            Err(error) if is_would_block(&error) => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(accepted > 0 || pushed)
}
