#[cfg(all(test, unix))]
#[path = "stream_tests.rs"]
mod tests;

use std::io::ErrorKind;
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(feature = "sync-tls")]
use std::sync::Arc;

use rustix::buffer::spare_capacity;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fd::{AsFd, BorrowedFd};
use rustix::io::Errno;
use rustix::net::sockopt::{Timeout, socket_timeout};
use rustix::net::{RecvFlags, SendFlags, recv, send};

use crate::buffer_set::{BufferSet, ReadBuffer, WriteBuffer};
use crate::error::{Error, Result};
#[cfg(feature = "sync-tls")]
use crate::tls::TlsStream;

pub const NEEDS_NONBLOCKING_SOCKET: bool = cfg!(any(windows, target_vendor = "apple"));

#[cfg(not(any(windows, target_vendor = "apple")))]
const SEND_FLAGS: SendFlags = SendFlags::DONTWAIT.union(SendFlags::NOSIGNAL);
#[cfg(any(windows, target_vendor = "apple"))]
const SEND_FLAGS: SendFlags = SendFlags::empty();

pub enum Stream {
    Tcp(TcpStream),
    #[cfg(feature = "sync-tls")]
    Tls(Box<TlsStream<TcpStream>>),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl Stream {
    pub fn tcp(stream: TcpStream) -> Self {
        Self::Tcp(stream)
    }

    #[cfg(unix)]
    pub fn unix(stream: UnixStream) -> Self {
        Self::Unix(stream)
    }

    /// Upgrade a TCP stream to TLS.
    ///
    /// Returns an error if this is not a TCP stream or if the TLS handshake fails.
    #[cfg(feature = "sync-tls")]
    pub fn upgrade_to_tls(
        self,
        host: &str,
        config: Arc<rustls::ClientConfig>,
        buffer_set: &mut BufferSet,
    ) -> Result<Self> {
        match self {
            Stream::Tcp(stream) => {
                let mut tls = Box::new(TlsStream::new(
                    stream,
                    host,
                    config,
                    &mut buffer_set.ciphertext_read,
                )?);
                tls.handshake(buffer_set)?;
                Ok(Stream::Tls(tls))
            }
            Stream::Tls(_) => Err(Error::ProtocolBug("Stream is already TLS".into())),
            #[cfg(unix)]
            Stream::Unix(_) => Err(Error::ProtocolBug(
                "Cannot upgrade Unix socket to TLS".into(),
            )),
        }
    }

    #[cfg(feature = "sync-tls")]
    pub fn tls_server_end_point(&self) -> Option<Vec<u8>> {
        match self {
            Stream::Tls(tls) => tls.tls_server_end_point(),
            Stream::Tcp(_) => None,
            #[cfg(unix)]
            Stream::Unix(_) => None,
        }
    }

    pub fn read_u8(&mut self, buffer_set: &mut BufferSet) -> Result<u8> {
        loop {
            match buffer_set.take_u8() {
                Some(byte) => return Ok(byte),
                None => self.write_or_read(buffer_set)?,
            }
        }
    }

    /// Read a PostgreSQL message into the buffer set.
    pub fn read_message(
        &mut self,
        buffer_set: &mut BufferSet,
        max_length: Option<u32>,
        expects_message: bool,
    ) -> Result<bool> {
        loop {
            let has_unsent = buffer_set.has_unsent();
            match (
                buffer_set.next_message(max_length)?,
                expects_message || has_unsent,
            ) {
                (true, _) => return Ok(true),
                (false, false) => return Ok(false),
                (false, true) => self.write_or_read(buffer_set)?,
            }
        }
    }

    pub fn flush_writes_discarding_reads(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        while buffer_set.has_unsent() {
            self.write_or_read(buffer_set)?;
            buffer_set.read_buffer.clear();
        }
        Ok(())
    }

    fn write_or_read(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        match self {
            Stream::Tcp(stream) => Self::write_or_read_socket(
                stream.as_fd(),
                &mut buffer_set.read_buffer,
                &mut buffer_set.write_buffer,
            ),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(tls) => tls.write_or_read(buffer_set),
            #[cfg(unix)]
            Stream::Unix(stream) => Self::write_or_read_socket(
                stream.as_fd(),
                &mut buffer_set.read_buffer,
                &mut buffer_set.write_buffer,
            ),
        }
    }

    fn write_or_read_socket(
        stream: BorrowedFd<'_>,
        read_buffer: &mut ReadBuffer,
        write_buffer: &mut WriteBuffer,
    ) -> Result<()> {
        let has_pending_write = !write_buffer.is_empty();
        if has_pending_write {
            match send(stream, write_buffer.unsent(), SEND_FLAGS) {
                Ok(sent) => {
                    write_buffer.advance(sent);
                    return Ok(());
                }
                Err(Errno::INTR) => return Ok(()),
                Err(Errno::WOULDBLOCK) => {}
                Err(errno) => return Err(Error::Network(errno.into())),
            }
        }
        if has_pending_write || NEEDS_NONBLOCKING_SOCKET {
            let (interest, timeout) = match has_pending_write {
                true => (PollFlags::IN | PollFlags::OUT, Timeout::Send),
                false => (PollFlags::IN, Timeout::Recv),
            };
            let timeout = socket_timeout(stream, timeout)
                .map_err(std::io::Error::from)?
                .map(|timeout| Timespec {
                    tv_sec: timeout.as_secs().cast_signed(),
                    tv_nsec: timeout.subsec_nanos().cast_signed().into(),
                });
            let mut fds = [PollFd::from_borrowed_fd(stream, interest)];
            match poll(&mut fds, timeout.as_ref()) {
                Ok(0) => return Err(Error::Timeout),
                Ok(_) => {}
                Err(Errno::INTR) => return Ok(()),
                Err(errno) => return Err(Error::Network(errno.into())),
            }
            if fds[0].revents() == PollFlags::OUT {
                return Ok(());
            }
        }
        let received = recv(
            stream,
            spare_capacity(read_buffer.reserve_spare_capacity()),
            RecvFlags::empty(),
        );
        match received {
            Ok((_, 0)) => Err(Error::Network(ErrorKind::UnexpectedEof.into())),
            Err(Errno::WOULDBLOCK) if !NEEDS_NONBLOCKING_SOCKET => Err(Error::Timeout),
            Ok(_) | Err(Errno::INTR | Errno::WOULDBLOCK) => Ok(()),
            Err(errno) => Err(Error::Network(errno.into())),
        }
    }
}

#[cfg(feature = "sync-tls")]
impl TlsStream<TcpStream> {
    fn handshake(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        while self.is_handshaking() {
            self.write_or_read(buffer_set)?;
        }
        Ok(())
    }

    fn write_or_read(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        self.step(buffer_set)?;
        Stream::write_or_read_socket(
            self.stream.as_fd(),
            &mut buffer_set.ciphertext_read,
            &mut buffer_set.ciphertext_write,
        )?;
        self.step(buffer_set)
    }
}
