use std::io::ErrorKind;
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(feature = "sync-tls")]
use std::sync::Arc;

use rustix::buffer::spare_capacity;
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fd::AsFd;
use rustix::io::Errno;
use rustix::net::{RecvFlags, SendFlags, recv, send};

use crate::buffer_set::{BufferSet, ReadBuffer, WriteBuffer};
use crate::error::Result;
#[cfg(feature = "sync-tls")]
use crate::tls::TlsStream;

#[cfg(not(any(windows, target_vendor = "apple")))]
const SEND_FLAGS: SendFlags = SendFlags::DONTWAIT.union(SendFlags::NOSIGNAL);
#[cfg(target_vendor = "apple")]
const SEND_FLAGS: SendFlags = SendFlags::DONTWAIT;
#[cfg(windows)]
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
    pub fn upgrade_to_tls(self, host: &str, config: Arc<rustls::ClientConfig>) -> Result<Self> {
        match self {
            Stream::Tcp(stream) => {
                let mut tls = Box::new(TlsStream::new(stream, host, config)?);
                tls.handshake()?;
                Ok(Stream::Tls(tls))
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
                None => {
                    self.write_or_read(&mut buffer_set.read_buffer, &mut buffer_set.write_buffer)?
                }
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
            let has_pending_write = !buffer_set.write_buffer.is_empty() || self.has_pending_write();
            match (
                buffer_set.next_message(max_length)?,
                expects_message || has_pending_write,
            ) {
                (true, _) => return Ok(true),
                (false, false) => return Ok(false),
                (false, true) => {
                    self.write_or_read(&mut buffer_set.read_buffer, &mut buffer_set.write_buffer)?
                }
            }
        }
    }

    pub fn flush(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        while !buffer_set.write_buffer.is_empty() || self.has_pending_write() {
            self.write_or_read(&mut buffer_set.read_buffer, &mut buffer_set.write_buffer)?;
        }
        Ok(())
    }

    fn has_pending_write(&self) -> bool {
        match self {
            Stream::Tcp(_) => false,
            #[cfg(feature = "sync-tls")]
            Stream::Tls(tls) => tls.has_pending_write(),
            #[cfg(unix)]
            Stream::Unix(_) => false,
        }
    }

    fn write_or_read(
        &mut self,
        read_buffer: &mut ReadBuffer,
        write_buffer: &mut WriteBuffer,
    ) -> Result<()> {
        match self {
            Stream::Tcp(stream) => Ok(Self::write_or_read_socket(
                stream,
                read_buffer,
                write_buffer,
            )?),
            #[cfg(feature = "sync-tls")]
            Stream::Tls(tls) => tls.write_or_read(read_buffer, write_buffer),
            #[cfg(unix)]
            Stream::Unix(stream) => Ok(Self::write_or_read_socket(
                stream,
                read_buffer,
                write_buffer,
            )?),
        }
    }

    fn write_or_read_socket(
        stream: &impl AsFd,
        read_buffer: &mut ReadBuffer,
        write_buffer: &mut WriteBuffer,
    ) -> std::io::Result<()> {
        let has_pending_write = !write_buffer.is_empty();
        if has_pending_write {
            match send(stream, write_buffer.unsent(), SEND_FLAGS) {
                Ok(sent) => {
                    write_buffer.advance(sent);
                    return Ok(());
                }
                Err(Errno::INTR) => return Ok(()),
                Err(Errno::WOULDBLOCK) => {}
                Err(errno) => return Err(errno.into()),
            }
        }
        if has_pending_write || cfg!(windows) {
            let interest = match has_pending_write {
                true => PollFlags::IN | PollFlags::OUT,
                false => PollFlags::IN,
            };
            let mut fds = [PollFd::new(stream, interest)];
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(Errno::INTR) => return Ok(()),
                Err(errno) => return Err(errno.into()),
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
            Ok((_, 0)) => Err(ErrorKind::UnexpectedEof.into()),
            Ok(_) | Err(Errno::INTR | Errno::WOULDBLOCK) => Ok(()),
            Err(errno) => Err(errno.into()),
        }
    }
}

#[cfg(feature = "sync-tls")]
impl TlsStream<TcpStream> {
    fn handshake(&mut self) -> Result<()> {
        let mut plaintext_read = ReadBuffer::default();
        let mut plaintext_write = WriteBuffer::default();
        while self.is_handshaking() {
            self.write_or_read(&mut plaintext_read, &mut plaintext_write)?;
        }
        Ok(())
    }

    fn write_or_read(
        &mut self,
        plaintext_read: &mut ReadBuffer,
        plaintext_write: &mut WriteBuffer,
    ) -> Result<()> {
        self.step(plaintext_read, plaintext_write)?;
        Stream::write_or_read_socket(
            &self.stream,
            &mut self.ciphertext_read,
            &mut self.ciphertext_write,
        )?;
        self.step(plaintext_read, plaintext_write)
    }
}
