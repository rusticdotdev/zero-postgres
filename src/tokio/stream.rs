//! Async stream abstraction for tokio.

use std::io::ErrorKind;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;

use crate::buffer_set::{BufferSet, ReadBuffer, WriteBuffer};
use crate::error::Result;
#[cfg(feature = "tokio-tls")]
use crate::tls::TlsStream;

pub enum Stream {
    Tcp(TcpStream),
    #[cfg(feature = "tokio-tls")]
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
    #[cfg(feature = "tokio-tls")]
    pub async fn upgrade_to_tls(
        self,
        host: &str,
        config: std::sync::Arc<rustls::ClientConfig>,
    ) -> Result<Self> {
        match self {
            Stream::Tcp(stream) => {
                let mut tls = Box::new(TlsStream::new(stream, host, config)?);
                tls.handshake().await?;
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

    #[cfg(feature = "tokio-tls")]
    pub fn tls_server_end_point(&self) -> Option<Vec<u8>> {
        match self {
            Stream::Tls(tls) => tls.tls_server_end_point(),
            Stream::Tcp(_) => None,
            #[cfg(unix)]
            Stream::Unix(_) => None,
        }
    }

    pub async fn read_u8(&mut self, buffer_set: &mut BufferSet) -> Result<u8> {
        loop {
            match buffer_set.take_u8() {
                Some(byte) => return Ok(byte),
                None => {
                    self.write_or_read(&mut buffer_set.read_buffer, &mut buffer_set.write_buffer)
                        .await?
                }
            }
        }
    }

    /// Read a PostgreSQL message into the buffer set.
    pub async fn read_message(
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
                    self.write_or_read(&mut buffer_set.read_buffer, &mut buffer_set.write_buffer)
                        .await?
                }
            }
        }
    }

    pub async fn flush(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        while !buffer_set.write_buffer.is_empty() || self.has_pending_write() {
            self.write_or_read(&mut buffer_set.read_buffer, &mut buffer_set.write_buffer)
                .await?;
        }
        Ok(())
    }

    fn has_pending_write(&self) -> bool {
        match self {
            Stream::Tcp(_) => false,
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(tls) => tls.has_pending_write(),
            #[cfg(unix)]
            Stream::Unix(_) => false,
        }
    }

    async fn write_or_read(
        &mut self,
        read_buffer: &mut ReadBuffer,
        write_buffer: &mut WriteBuffer,
    ) -> Result<()> {
        match self {
            Stream::Tcp(stream) => {
                Ok(Self::write_or_read_socket(stream.split(), read_buffer, write_buffer).await?)
            }
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(tls) => tls.write_or_read(read_buffer, write_buffer).await,
            #[cfg(unix)]
            Stream::Unix(stream) => {
                Ok(Self::write_or_read_socket(stream.split(), read_buffer, write_buffer).await?)
            }
        }
    }

    async fn write_or_read_socket(
        (mut reader, mut writer): (impl AsyncRead + Unpin, impl AsyncWrite + Unpin),
        read_buffer: &mut ReadBuffer,
        write_buffer: &mut WriteBuffer,
    ) -> std::io::Result<()> {
        let unsent = write_buffer.unsent();
        let sent = tokio::select! {
            biased;
            sent = writer.write(unsent), if !unsent.is_empty() => match sent? {
                0 => return Err(ErrorKind::WriteZero.into()),
                sent => sent,
            },
            received = reader.read_buf(read_buffer.reserve_spare_capacity()) => match received? {
                0 => return Err(ErrorKind::UnexpectedEof.into()),
                _ => 0,
            },
        };
        write_buffer.advance(sent);
        Ok(())
    }
}

#[cfg(feature = "tokio-tls")]
impl TlsStream<TcpStream> {
    async fn handshake(&mut self) -> Result<()> {
        let mut plaintext_read = ReadBuffer::default();
        let mut plaintext_write = WriteBuffer::default();
        while self.is_handshaking() {
            self.write_or_read(&mut plaintext_read, &mut plaintext_write)
                .await?;
        }
        Ok(())
    }

    async fn write_or_read(
        &mut self,
        plaintext_read: &mut ReadBuffer,
        plaintext_write: &mut WriteBuffer,
    ) -> Result<()> {
        self.step(plaintext_read, plaintext_write)?;
        Stream::write_or_read_socket(
            self.stream.split(),
            &mut self.ciphertext_read,
            &mut self.ciphertext_write,
        )
        .await?;
        self.step(plaintext_read, plaintext_write)
    }
}
