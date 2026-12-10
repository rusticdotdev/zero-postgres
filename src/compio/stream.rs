//! Async stream abstraction for compio with read buffering.

use std::future::poll_fn;
use std::ops::ControlFlow;
use std::pin::{Pin, pin};
use std::task::Poll;

use compio::buf::{BufResult, IntoInner, IoBuf, IoBufMut};
use compio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use compio::net::TcpStream;
#[cfg(unix)]
use compio::net::UnixStream;

#[cfg(feature = "compio-tls")]
use compio::tls::TlsStream;

use crate::buffer_set::BufferSet;
use crate::error::{Error, Result};

const READ_BUF_CAPACITY: usize = 8192;

enum StreamInner {
    Tcp(TcpStream),
    #[cfg(feature = "compio-tls")]
    Tls(Box<TlsStream<TcpStream>>),
    #[cfg(unix)]
    Unix(UnixStream),
}

/// Buffered async stream for compio.
///
/// Wraps the raw socket with a userspace read buffer to amortize io_uring
/// submissions. Without buffering, every `read_u8` / `read_exact(4)` /
/// `read_exact(payload)` would each be a separate io_uring submission
/// (3 per PostgreSQL message). With buffering, a single read fills the
/// buffer and subsequent message parses are served from memory.
pub struct Stream {
    inner: StreamInner,
    read_buf: Vec<u8>,
    read_pos: usize,
    #[cfg(feature = "compio-tls")]
    tls_server_end_point: Option<Vec<u8>>,
}

#[derive(Default)]
pub struct PendingWrite {
    write_pos: usize,
    flush_pending: bool,
    in_flight: Option<Pin<Box<dyn Future<Output = BufResult<(), Vec<u8>>>>>>,
    spare_buffer: Vec<u8>,
}

impl Stream {
    pub fn tcp(stream: TcpStream) -> Self {
        Self {
            inner: StreamInner::Tcp(stream),
            read_buf: Vec::with_capacity(READ_BUF_CAPACITY),
            read_pos: 0,
            #[cfg(feature = "compio-tls")]
            tls_server_end_point: None,
        }
    }

    #[cfg(unix)]
    pub fn unix(stream: UnixStream) -> Self {
        Self {
            inner: StreamInner::Unix(stream),
            read_buf: Vec::with_capacity(READ_BUF_CAPACITY),
            read_pos: 0,
            #[cfg(feature = "compio-tls")]
            tls_server_end_point: None,
        }
    }

    /// Upgrade a TCP stream to TLS.
    ///
    /// Returns an error if this is not a TCP stream or if the TLS handshake fails.
    #[cfg(feature = "compio-tls")]
    pub async fn upgrade_to_tls(
        self,
        host: &str,
        config: std::sync::Arc<rustls::ClientConfig>,
    ) -> Result<Self> {
        let unread_len = self.available();
        match self.inner {
            StreamInner::Tcp(tcp_stream) => {
                if unread_len != 0 {
                    return Err(crate::error::Error::ProtocolBug(
                        "Received unencrypted data after the SSL response".into(),
                    ));
                }
                let connector = futures_rustls::TlsConnector::from(config);
                let tls_stream = connector
                    .connect(
                        crate::tls::server_name(host)?,
                        Box::pin(compio::io::compat::AsyncStream::new(tcp_stream)),
                    )
                    .await
                    .map_err(crate::tls::handshake_error)?;
                let (_, connection) = tls_stream.get_ref();
                let tls_server_end_point = connection
                    .peer_certificates()
                    .and_then(|certificates| certificates.first())
                    .and_then(crate::tls::tls_server_end_point);
                // Start with a fresh read buffer after TLS handshake;
                // any pre-TLS buffered bytes are invalid in the TLS context.
                Ok(Self {
                    inner: StreamInner::Tls(Box::new(TlsStream::from(tls_stream))),
                    read_buf: Vec::with_capacity(READ_BUF_CAPACITY),
                    read_pos: 0,
                    tls_server_end_point,
                })
            }
            StreamInner::Tls(_) => Err(crate::error::Error::ProtocolBug(
                "Stream is already TLS".into(),
            )),
            #[cfg(unix)]
            StreamInner::Unix(_) => Err(crate::error::Error::ProtocolBug(
                "Cannot upgrade Unix socket to TLS".into(),
            )),
        }
    }

    #[cfg(feature = "compio-tls")]
    pub fn take_tls_server_end_point(&mut self) -> Option<Vec<u8>> {
        self.tls_server_end_point.take()
    }

    // --- Buffered read internals ---

    /// Bytes available in the read buffer.
    fn available(&self) -> usize {
        self.read_buf.len() - self.read_pos
    }

    /// Compact the buffer and read more data from the socket.
    async fn fill_buf(&mut self) -> std::io::Result<()> {
        // Compact: move unconsumed data to front
        if self.read_pos > 0 {
            let valid = self.available();
            self.read_buf
                .copy_within(self.read_pos..self.read_pos + valid, 0);
            self.read_buf.truncate(valid);
            self.read_pos = 0;
        }

        // Read from socket. compio reads from buf.len() to buf.capacity(),
        // so with len=valid and cap=8192 it fills the remaining space.
        let buf = std::mem::take(&mut self.read_buf);
        let BufResult(result, buf) = self.read_raw(buf.uninit()).await;
        self.read_buf = buf.into_inner();
        let n = result?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed",
            ));
        }
        Ok(())
    }

    /// Ensure at least `n` bytes are available in the read buffer.
    async fn ensure(&mut self, n: usize) -> std::io::Result<()> {
        while self.available() < n {
            self.fill_buf().await?;
        }
        Ok(())
    }

    // --- Public read API ---

    pub async fn read_u8(&mut self) -> std::io::Result<u8> {
        self.ensure(1).await?;
        let byte = self.read_buf[self.read_pos];
        self.read_pos += 1;
        Ok(byte)
    }

    /// Read a PostgreSQL message into the buffer set.
    ///
    /// Reads the 5-byte header (type byte + 4-byte length) from the read
    /// buffer, then copies the payload. For small messages the payload is
    /// served entirely from the buffer with no additional syscalls.
    pub async fn read_message(
        &mut self,
        buffer_set: &mut crate::buffer_set::BufferSet,
        max_length: Option<usize>,
    ) -> crate::error::Result<()> {
        // Read 5-byte header from buffer
        self.ensure(5).await?;
        buffer_set.type_byte = self.read_buf[self.read_pos];
        let (len_bytes, _) = self.read_buf[self.read_pos + 1..]
            .split_first_chunk::<4>()
            .ok_or_else(|| {
                crate::error::Error::ProtocolBug("protocol: header shorter than 5 bytes".into())
            })?;
        let payload_len = payload_length(*len_bytes, max_length)?;
        self.read_pos += 5;

        if payload_len == 0 {
            buffer_set.read_buffer.clear();
            return Ok(());
        }

        buffer_set.read_buffer.clear();
        buffer_set.read_buffer.reserve(payload_len);

        // Copy what we already have from the read buffer
        let from_buf = self.available().min(payload_len);
        buffer_set
            .read_buffer
            .extend_from_slice(&self.read_buf[self.read_pos..self.read_pos + from_buf]);
        self.read_pos += from_buf;

        let remaining = payload_len - from_buf;
        if remaining > 0 {
            // Large payload: read the rest directly from the socket
            let buf = std::mem::take(&mut buffer_set.read_buffer);
            let BufResult(res, slice) = self.read_exact_raw(buf.slice(from_buf..payload_len)).await;
            buffer_set.read_buffer = slice.into_inner();
            res?;
        }

        Ok(())
    }

    pub async fn read_message_while_writing(
        &mut self,
        buffer_set: &mut BufferSet,
        pending_write: &mut PendingWrite,
    ) -> Result<()> {
        if !pending_write.has_unsent(&buffer_set.write_buffer) {
            return self.read_message(buffer_set, None).await;
        }
        match &mut self.inner {
            StreamInner::Tcp(r) => {
                let socket = r.clone();
                self.read_message_while_writing_to(socket, buffer_set, pending_write)
                    .await
            }
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(r) => {
                read_tls_message_while_writing(
                    r,
                    &mut self.read_buf,
                    &mut self.read_pos,
                    buffer_set,
                    pending_write,
                )
                .await
            }
            #[cfg(unix)]
            StreamInner::Unix(r) => {
                let socket = r.clone();
                self.read_message_while_writing_to(socket, buffer_set, pending_write)
                    .await
            }
        }
    }

    async fn read_message_while_writing_to<S: AsyncWrite + Clone + 'static>(
        &mut self,
        socket: S,
        buffer_set: &mut BufferSet,
        pending_write: &mut PendingWrite,
    ) -> Result<()> {
        pending_write.start(&socket, &mut buffer_set.write_buffer);
        let mut write_buffer = std::mem::take(&mut buffer_set.write_buffer);
        let result = {
            let mut read = pin!(self.read_message(buffer_set, None));
            loop {
                let Some(in_flight) = pending_write.in_flight.as_mut() else {
                    break read.await;
                };
                let polled = poll_fn(|cx| match read.as_mut().poll(cx) {
                    Poll::Ready(result) => Poll::Ready(ControlFlow::Break(result)),
                    Poll::Pending => in_flight.as_mut().poll(cx).map(ControlFlow::Continue),
                })
                .await;
                match polled {
                    ControlFlow::Break(result) => break result,
                    ControlFlow::Continue(BufResult(sent, sent_buffer)) => {
                        pending_write.in_flight = None;
                        match sent {
                            Ok(()) => {
                                pending_write.send_next(&socket, sent_buffer, &mut write_buffer)
                            }
                            Err(error) => break Err(error.into()),
                        }
                    }
                }
            }
        };
        buffer_set.write_buffer = write_buffer;
        result
    }

    pub async fn finish_writing(
        &mut self,
        buffer_set: &mut BufferSet,
        pending_write: &mut PendingWrite,
    ) -> Result<()> {
        match &mut self.inner {
            StreamInner::Tcp(r) => pending_write.finish(r, &mut buffer_set.write_buffer).await,
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(r) => {
                let write_buffer = &mut buffer_set.write_buffer;
                let tls: &mut TlsStream<TcpStream> = r;
                futures_util::AsyncWriteExt::write_all(
                    tls,
                    &write_buffer[pending_write.write_pos..],
                )
                .await?;
                futures_util::AsyncWriteExt::flush(tls).await?;
                write_buffer.clear();
                pending_write.write_pos = 0;
                pending_write.flush_pending = false;
                Ok(())
            }
            #[cfg(unix)]
            StreamInner::Unix(r) => pending_write.finish(r, &mut buffer_set.write_buffer).await,
        }
    }

    // --- Raw (unbuffered) I/O ---

    /// Read whatever is available from the socket (non-blocking style).
    async fn read_raw<B: IoBufMut>(&mut self, buf: B) -> BufResult<usize, B> {
        match &mut self.inner {
            StreamInner::Tcp(r) => r.read(buf).await,
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(r) => r.read(buf).await,
            #[cfg(unix)]
            StreamInner::Unix(r) => r.read(buf).await,
        }
    }

    /// Read exactly the requested bytes from the socket.
    async fn read_exact_raw<B: IoBufMut>(&mut self, buf: B) -> BufResult<(), B> {
        match &mut self.inner {
            StreamInner::Tcp(r) => r.read_exact(buf).await,
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(r) => r.read_exact(buf).await,
            #[cfg(unix)]
            StreamInner::Unix(r) => r.read_exact(buf).await,
        }
    }

    // --- Write API (pass-through, no buffering needed) ---

    pub async fn write_all_owned(&mut self, buf: Vec<u8>) -> BufResult<(), Vec<u8>> {
        match &mut self.inner {
            StreamInner::Tcp(r) => r.write_all(buf).await,
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(r) => r.write_all(buf).await,
            #[cfg(unix)]
            StreamInner::Unix(r) => r.write_all(buf).await,
        }
    }

    pub async fn flush(&mut self) -> std::io::Result<()> {
        match &mut self.inner {
            StreamInner::Tcp(r) => r.flush().await,
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(r) => r.flush().await,
            #[cfg(unix)]
            StreamInner::Unix(r) => r.flush().await,
        }
    }

    // --- Misc ---

    pub fn is_tcp_loopback(&self) -> bool {
        match &self.inner {
            StreamInner::Tcp(r) => r
                .peer_addr()
                .map(|addr| addr.ip().is_loopback())
                .unwrap_or(false),
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(_) => false,
            #[cfg(unix)]
            StreamInner::Unix(_) => false,
        }
    }
}

impl PendingWrite {
    pub fn has_unsent(&self, write_buffer: &[u8]) -> bool {
        self.in_flight.is_some() || self.flush_pending || self.write_pos < write_buffer.len()
    }

    fn start<S: AsyncWrite + Clone + 'static>(&mut self, socket: &S, write_buffer: &mut Vec<u8>) {
        if self.in_flight.is_none() {
            let spare_buffer = std::mem::take(&mut self.spare_buffer);
            self.send_next(socket, spare_buffer, write_buffer);
        }
    }

    fn send_next<S: AsyncWrite + Clone + 'static>(
        &mut self,
        socket: &S,
        mut sent_buffer: Vec<u8>,
        write_buffer: &mut Vec<u8>,
    ) {
        sent_buffer.clear();
        let unsent = std::mem::replace(write_buffer, sent_buffer);
        match unsent.is_empty() {
            true => self.spare_buffer = unsent,
            false => self.in_flight = Some(send_all(socket.clone(), unsent)),
        }
    }

    async fn finish<S: AsyncWrite + Clone + 'static>(
        &mut self,
        socket: &S,
        write_buffer: &mut Vec<u8>,
    ) -> Result<()> {
        self.start(socket, write_buffer);
        while let Some(in_flight) = self.in_flight.take() {
            let BufResult(sent, sent_buffer) = in_flight.await;
            sent?;
            self.send_next(socket, sent_buffer, write_buffer);
        }
        Ok(())
    }
}

fn send_all<S: AsyncWrite + 'static>(
    mut socket: S,
    buffer: Vec<u8>,
) -> Pin<Box<dyn Future<Output = BufResult<(), Vec<u8>>>>> {
    Box::pin(async move { socket.write_all(buffer).await })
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

#[cfg(feature = "compio-tls")]
async fn read_tls_message_while_writing(
    tls: &mut TlsStream<TcpStream>,
    read_buf: &mut Vec<u8>,
    read_pos: &mut usize,
    buffer_set: &mut BufferSet,
    pending_write: &mut PendingWrite,
) -> Result<()> {
    let BufferSet {
        read_buffer,
        write_buffer,
        type_byte,
        ..
    } = buffer_set;
    let (mut reader, mut writer) = futures_util::AsyncReadExt::split(tls);
    let mut read = pin!(read_tls_message(
        &mut reader,
        read_buf,
        read_pos,
        type_byte,
        read_buffer
    ));
    let result = loop {
        let write_pending = pending_write.write_pos < write_buffer.len();
        if !write_pending && !pending_write.flush_pending {
            break read.await;
        }
        let unsent = &write_buffer[pending_write.write_pos..];
        let polled = poll_fn(|cx| match read.as_mut().poll(cx) {
            Poll::Ready(result) => Poll::Ready(ControlFlow::Break(result)),
            Poll::Pending => match write_pending {
                true => futures_util::AsyncWrite::poll_write(Pin::new(&mut writer), cx, unsent)
                    .map(|sent| ControlFlow::Continue(sent.map(Some))),
                false => futures_util::AsyncWrite::poll_flush(Pin::new(&mut writer), cx)
                    .map(|flushed| ControlFlow::Continue(flushed.map(|()| None))),
            },
        })
        .await;
        match polled {
            ControlFlow::Break(result) => break result,
            ControlFlow::Continue(Ok(Some(0))) => {
                break Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into());
            }
            ControlFlow::Continue(Ok(Some(written))) => {
                pending_write.write_pos += written;
                pending_write.flush_pending = true;
            }
            ControlFlow::Continue(Ok(None)) => pending_write.flush_pending = false,
            ControlFlow::Continue(Err(error)) => break Err(error.into()),
        }
    };
    if pending_write.write_pos == write_buffer.len() {
        write_buffer.clear();
        pending_write.write_pos = 0;
    }
    result
}

#[cfg(feature = "compio-tls")]
async fn read_tls_message<R: futures_util::AsyncRead + Unpin>(
    reader: &mut R,
    read_buf: &mut Vec<u8>,
    read_pos: &mut usize,
    type_byte: &mut u8,
    read_buffer: &mut Vec<u8>,
) -> Result<()> {
    while read_buf.len() - *read_pos < 5 {
        fill_tls_buf(reader, read_buf, read_pos).await?;
    }
    let [header_type_byte, length_bytes @ ..] = *read_buf[*read_pos..]
        .first_chunk::<5>()
        .ok_or_else(|| Error::ProtocolBug("protocol: header shorter than 5 bytes".into()))?;
    let payload_len = payload_length(length_bytes, None)?;
    *type_byte = header_type_byte;
    *read_pos += 5;

    read_buffer.clear();
    read_buffer.reserve(payload_len);
    let from_buf = (read_buf.len() - *read_pos).min(payload_len);
    read_buffer.extend_from_slice(&read_buf[*read_pos..*read_pos + from_buf]);
    *read_pos += from_buf;
    read_buffer.resize(payload_len, 0);
    futures_util::AsyncReadExt::read_exact(reader, &mut read_buffer[from_buf..]).await?;
    Ok(())
}

#[cfg(feature = "compio-tls")]
async fn fill_tls_buf<R: futures_util::AsyncRead + Unpin>(
    reader: &mut R,
    read_buf: &mut Vec<u8>,
    read_pos: &mut usize,
) -> std::io::Result<()> {
    read_buf.drain(..*read_pos);
    *read_pos = 0;
    let filled = read_buf.len();
    read_buf.resize(read_buf.capacity(), 0);
    let read = futures_util::AsyncReadExt::read(reader, &mut read_buf[filled..]).await;
    read_buf.truncate(filled + read.as_ref().map_or(0, |received| *received));
    match read? {
        0 => Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "connection closed",
        )),
        _ => Ok(()),
    }
}
