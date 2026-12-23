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
                tls.handshake(buffer_set).await?;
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
                None => self.write_or_read(buffer_set).await?,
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
            let has_unsent = buffer_set.has_unsent();
            match (
                buffer_set.next_message(max_length)?,
                expects_message || has_unsent,
            ) {
                (true, _) => return Ok(true),
                (false, false) => return Ok(false),
                (false, true) => self.write_or_read(buffer_set).await?,
            }
        }
    }

    pub async fn flush(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        while buffer_set.has_unsent() {
            self.write_or_read(buffer_set).await?;
        }
        Ok(())
    }

    async fn write_or_read(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        match self {
            Stream::Tcp(stream) => Ok(Self::write_or_read_socket(
                stream.split(),
                &mut buffer_set.read_buffer,
                &mut buffer_set.write_buffer,
            )
            .await?),
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(tls) => tls.write_or_read(buffer_set).await,
            #[cfg(unix)]
            Stream::Unix(stream) => Ok(Self::write_or_read_socket(
                stream.split(),
                &mut buffer_set.read_buffer,
                &mut buffer_set.write_buffer,
            )
            .await?),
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
    async fn handshake(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        while self.is_handshaking() {
            self.write_or_read(buffer_set).await?;
        }
        Ok(())
    }

    async fn write_or_read(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        self.step(buffer_set)?;
        Stream::write_or_read_socket(
            self.stream.split(),
            &mut buffer_set.ciphertext_read,
            &mut buffer_set.ciphertext_write,
        )
        .await?;
        self.step(buffer_set)
    }
}
