//! Async stream abstraction for tokio.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;

#[cfg(feature = "tokio-tls")]
use tokio_rustls::client::TlsStream;

use crate::buffer_set::BufferSet;
use crate::error::{Error, Result};

pub enum Stream {
    Tcp(BufReader<TcpStream>),
    #[cfg(feature = "tokio-tls")]
    Tls(BufReader<Box<TlsStream<TcpStream>>>),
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
    #[cfg(feature = "tokio-tls")]
    pub async fn upgrade_to_tls(
        self,
        host: &str,
        config: std::sync::Arc<rustls::ClientConfig>,
    ) -> Result<Self> {
        match self {
            Stream::Tcp(buf_reader) => {
                if !buf_reader.buffer().is_empty() {
                    return Err(crate::error::Error::ProtocolBug(
                        "Received unencrypted data after the SSL response".into(),
                    ));
                }
                let tcp_stream = buf_reader.into_inner();
                let connector = tokio_rustls::TlsConnector::from(config);
                let tls_stream = connector
                    .connect(crate::tls::server_name(host)?, tcp_stream)
                    .await
                    .map_err(crate::tls::handshake_error)?;
                Ok(Stream::Tls(BufReader::new(Box::new(tls_stream))))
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
            Stream::Tls(buf_reader) => {
                let (_, connection) = buf_reader.get_ref().get_ref();
                crate::tls::tls_server_end_point(connection.peer_certificates()?.first()?)
            }
            Stream::Tcp(_) => None,
            #[cfg(unix)]
            Stream::Unix(_) => None,
        }
    }

    pub async fn read_u8(&mut self) -> std::io::Result<u8> {
        match self {
            Stream::Tcp(r) => r.read_u8().await,
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(r) => r.read_u8().await,
            #[cfg(unix)]
            Stream::Unix(r) => r.read_u8().await,
        }
    }

    /// Read a PostgreSQL message into the buffer set.
    pub async fn read_message(
        &mut self,
        buffer_set: &mut BufferSet,
        max_length: Option<usize>,
    ) -> Result<()> {
        let BufferSet {
            read_buffer,
            type_byte,
            ..
        } = buffer_set;
        match self {
            Stream::Tcp(r) => read_message(r, type_byte, read_buffer, max_length).await,
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(r) => read_message(r, type_byte, read_buffer, max_length).await,
            #[cfg(unix)]
            Stream::Unix(r) => read_message(r, type_byte, read_buffer, max_length).await,
        }
    }

    pub async fn read_message_while_writing(
        &mut self,
        buffer_set: &mut BufferSet,
        write_pos: &mut usize,
    ) -> Result<()> {
        match self {
            Stream::Tcp(r) => read_message_while_writing(r, buffer_set, write_pos, false).await,
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(r) => {
                let flush_pending = r.get_ref().get_ref().1.wants_write();
                read_message_while_writing(r, buffer_set, write_pos, flush_pending).await
            }
            #[cfg(unix)]
            Stream::Unix(r) => read_message_while_writing(r, buffer_set, write_pos, false).await,
        }
    }

    pub async fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        match self {
            Stream::Tcp(r) => r.get_mut().write_all(buf).await,
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(r) => r.get_mut().write_all(buf).await,
            #[cfg(unix)]
            Stream::Unix(r) => r.get_mut().write_all(buf).await,
        }
    }

    pub async fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Tcp(r) => r.get_mut().flush().await,
            #[cfg(feature = "tokio-tls")]
            Stream::Tls(r) => r.get_mut().flush().await,
            #[cfg(unix)]
            Stream::Unix(r) => r.get_mut().flush().await,
        }
    }

    pub fn is_tcp_loopback(&self) -> bool {
        match self {
            Self::Tcp(r) => r
                .get_ref()
                .peer_addr()
                .map(|addr| addr.ip().is_loopback())
                .unwrap_or(false),
            #[cfg(feature = "tokio-tls")]
            Self::Tls(r) => r
                .get_ref() // &Box<TlsStream<TcpStream>> (tokio_rustls)
                .get_ref() // (&TcpStream, &ClientConnection)
                .0
                .peer_addr()
                .map(|addr| addr.ip().is_loopback())
                .unwrap_or(false),
            #[cfg(unix)]
            Self::Unix(_) => false,
        }
    }
}

async fn read_message<R: AsyncRead + Unpin>(
    reader: &mut R,
    type_byte: &mut u8,
    read_buffer: &mut Vec<u8>,
    max_length: Option<usize>,
) -> Result<()> {
    *type_byte = reader.read_u8().await?;

    let mut length_bytes = [0u8; 4];
    reader.read_exact(&mut length_bytes).await?;
    let length = u32::from_be_bytes(length_bytes) as usize;
    if length < 4 {
        return Err(Error::ProtocolBug(format!(
            "message length {length} is shorter than its own 4-byte length field"
        )));
    }
    if let Some(max_length) = max_length
        && length > max_length
    {
        return Err(Error::ProtocolBug(format!(
            "message length {length} exceeds the limit of {max_length}"
        )));
    }

    let payload_len = length - 4;
    read_buffer.clear();
    read_buffer.resize(payload_len, 0);
    reader.read_exact(read_buffer).await?;

    Ok(())
}

async fn read_message_while_writing<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    buffer_set: &mut BufferSet,
    write_pos: &mut usize,
    mut flush_pending: bool,
) -> Result<()> {
    let BufferSet {
        read_buffer,
        write_buffer,
        type_byte,
        ..
    } = buffer_set;
    if *write_pos == write_buffer.len() && !flush_pending {
        return read_message(stream, type_byte, read_buffer, None).await;
    }
    let (mut reader, mut writer) = tokio::io::split(stream);
    let read = read_message(&mut reader, type_byte, read_buffer, None);
    tokio::pin!(read);
    let result = loop {
        let write_pending = *write_pos < write_buffer.len();
        if !write_pending && !flush_pending {
            break read.await;
        }
        let unsent = &write_buffer[*write_pos..];
        let send = async {
            match write_pending {
                true => writer.write(unsent).await.map(Some),
                false => writer.flush().await.map(|()| None),
            }
        };
        tokio::select! {
            result = &mut read => break result,
            sent = send => match sent? {
                Some(0) => return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into()),
                Some(written) => {
                    *write_pos += written;
                    flush_pending = true;
                }
                None => flush_pending = false,
            },
        }
    };
    if *write_pos == write_buffer.len() {
        write_buffer.clear();
        *write_pos = 0;
    }
    result
}
