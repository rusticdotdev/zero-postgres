//! Async stream abstraction for tokio.

#[cfg(all(test, unix))]
#[path = "stream_tests.rs"]
mod tests;

use std::io::ErrorKind;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;

use crate::buffer_set::{BufferSet, ReadBuffer, WriteBuffer};
use crate::error::{Error, Result};
use crate::opts::ClientTimeout;
#[cfg(feature = "tokio-tls")]
use crate::tls::TlsStream;

use super::conn::socket_timeout;

enum StreamInner {
    Tcp(TcpStream),
    #[cfg(feature = "tokio-tls")]
    Tls(Box<TlsStream<TcpStream>>),
    #[cfg(unix)]
    Unix(UnixStream),
}

pub struct Stream {
    inner: StreamInner,
    client_timeout: ClientTimeout,
}

impl Stream {
    pub fn tcp(stream: TcpStream, client_timeout: ClientTimeout) -> Self {
        Self {
            inner: StreamInner::Tcp(stream),
            client_timeout,
        }
    }

    #[cfg(unix)]
    pub fn unix(stream: UnixStream, client_timeout: ClientTimeout) -> Self {
        Self {
            inner: StreamInner::Unix(stream),
            client_timeout,
        }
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
        match self.inner {
            StreamInner::Tcp(stream) => {
                let mut tls = Box::new(TlsStream::new(
                    stream,
                    host,
                    config,
                    &mut buffer_set.ciphertext_read,
                )?);
                tls.handshake(buffer_set, &self.client_timeout).await?;
                Ok(Self {
                    inner: StreamInner::Tls(tls),
                    client_timeout: self.client_timeout,
                })
            }
            StreamInner::Tls(_) => Err(Error::ProtocolBug("Stream is already TLS".into())),
            #[cfg(unix)]
            StreamInner::Unix(_) => Err(Error::ProtocolBug(
                "Cannot upgrade Unix socket to TLS".into(),
            )),
        }
    }

    #[cfg(feature = "tokio-tls")]
    pub fn tls_server_end_point(&self) -> Option<Vec<u8>> {
        match &self.inner {
            StreamInner::Tls(tls) => tls.tls_server_end_point(),
            StreamInner::Tcp(_) => None,
            #[cfg(unix)]
            StreamInner::Unix(_) => None,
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

    pub async fn flush_writes_discarding_reads(
        &mut self,
        buffer_set: &mut BufferSet,
    ) -> Result<()> {
        while buffer_set.has_unsent() {
            self.write_or_read(buffer_set).await?;
            buffer_set.read_buffer.clear();
        }
        Ok(())
    }

    async fn write_or_read(&mut self, buffer_set: &mut BufferSet) -> Result<()> {
        match &mut self.inner {
            StreamInner::Tcp(stream) => {
                Self::write_or_read_socket(
                    stream.split(),
                    &mut buffer_set.read_buffer,
                    &mut buffer_set.write_buffer,
                    &self.client_timeout,
                )
                .await
            }
            #[cfg(feature = "tokio-tls")]
            StreamInner::Tls(tls) => tls.write_or_read(buffer_set, &self.client_timeout).await,
            #[cfg(unix)]
            StreamInner::Unix(stream) => {
                Self::write_or_read_socket(
                    stream.split(),
                    &mut buffer_set.read_buffer,
                    &mut buffer_set.write_buffer,
                    &self.client_timeout,
                )
                .await
            }
        }
    }

    async fn write_or_read_socket(
        (mut reader, mut writer): (impl AsyncRead + Unpin, impl AsyncWrite + Unpin),
        read_buffer: &mut ReadBuffer,
        write_buffer: &mut WriteBuffer,
        client_timeout: &ClientTimeout,
    ) -> Result<()> {
        let unsent = write_buffer.unsent();
        let socket_timeout_ms = match unsent.is_empty() {
            true => client_timeout.socket_read_ms,
            false => client_timeout.socket_write_ms,
        };
        let sent = socket_timeout(socket_timeout_ms, async {
            tokio::select! {
                biased;
                sent = writer.write(unsent), if !unsent.is_empty() => match sent? {
                    0 => Err(Error::Network(ErrorKind::WriteZero.into())),
                    sent => Ok(sent),
                },
                received = reader.read_buf(read_buffer.reserve_spare_capacity()) => match received? {
                    0 => Err(Error::Network(ErrorKind::UnexpectedEof.into())),
                    _ => Ok(0),
                },
            }
        })
        .await?;
        write_buffer.advance(sent);
        Ok(())
    }
}

#[cfg(feature = "tokio-tls")]
impl TlsStream<TcpStream> {
    async fn handshake(
        &mut self,
        buffer_set: &mut BufferSet,
        client_timeout: &ClientTimeout,
    ) -> Result<()> {
        while self.is_handshaking() {
            self.write_or_read(buffer_set, client_timeout).await?;
        }
        Ok(())
    }

    async fn write_or_read(
        &mut self,
        buffer_set: &mut BufferSet,
        client_timeout: &ClientTimeout,
    ) -> Result<()> {
        self.step(buffer_set)?;
        Stream::write_or_read_socket(
            self.stream.split(),
            &mut buffer_set.ciphertext_read,
            &mut buffer_set.ciphertext_write,
            client_timeout,
        )
        .await?;
        self.step(buffer_set)
    }
}
