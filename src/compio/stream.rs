//! Async stream abstraction for compio.

#[cfg(all(test, unix))]
#[path = "stream_tests.rs"]
mod tests;

use std::future::poll_fn;
use std::io::ErrorKind;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use compio::buf::{BufResult, IntoInner, IoBufExt, IoBufMutExt, Slice, Uninit};
use compio::driver::op::{BufResultExt, Recv, RecvFlags, Send, SendFlags};
use compio::driver::{SharedFd, ToSharedFd};
#[cfg(unix)]
use compio::net::UnixStream;
use compio::net::{SocketWithState, TcpStream};
use compio::runtime::{Submit, submit};

use crate::buffer_pool::{BufferPool, PooledBuffer};
use crate::buffer_set::{BufferSet, ReadBuffer, WriteBuffer};
use crate::error::Result;
#[cfg(feature = "compio-tls")]
use crate::tls::TlsStream;

#[cfg(not(any(windows, target_vendor = "apple")))]
const SEND_FLAGS: SendFlags = SendFlags::NOSIGNAL;
#[cfg(any(windows, target_vendor = "apple"))]
const SEND_FLAGS: SendFlags = SendFlags::empty();

enum StreamInner {
    Tcp(TcpStream),
    #[cfg(feature = "compio-tls")]
    Tls(Box<TlsStream<TcpStream>>),
    #[cfg(unix)]
    Unix(UnixStream),
}

#[derive(Default)]
struct PendingOps {
    recv: Option<Submit<Recv<Uninit<PooledBuffer<Vec<u8>>>, SharedFd<SocketWithState>>>>,
    send: Option<Submit<Send<Slice<PooledBuffer<Vec<u8>>>, SharedFd<SocketWithState>>>>,
}

pub struct Stream {
    inner: StreamInner,
    pending_ops: PendingOps,
}

impl Stream {
    pub fn tcp(stream: TcpStream) -> Self {
        Self {
            inner: StreamInner::Tcp(stream),
            pending_ops: PendingOps::default(),
        }
    }

    #[cfg(unix)]
    pub fn unix(stream: UnixStream) -> Self {
        Self {
            inner: StreamInner::Unix(stream),
            pending_ops: PendingOps::default(),
        }
    }

    /// Upgrade a TCP stream to TLS.
    ///
    /// Returns an error if this is not a TCP stream or if the TLS handshake fails.
    #[cfg(feature = "compio-tls")]
    pub async fn upgrade_to_tls(
        self,
        host: &str,
        config: Arc<rustls::ClientConfig>,
        buffer_set: &mut PooledBuffer<BufferSet>,
    ) -> Result<Self> {
        match self.inner {
            StreamInner::Tcp(stream) => {
                let mut pending_ops = self.pending_ops;
                let (pool, buffer_set) = buffer_set.pool_and_buffer();
                buffer_set.ciphertext_read.refill(pool);
                let mut tls = Box::new(TlsStream::new(
                    stream,
                    host,
                    config,
                    &mut buffer_set.ciphertext_read,
                )?);
                tls.handshake(&mut pending_ops, pool, buffer_set).await?;
                Ok(Self {
                    inner: StreamInner::Tls(tls),
                    pending_ops,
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
    pub fn tls_server_end_point(&self) -> Option<Vec<u8>> {
        match &self.inner {
            StreamInner::Tls(tls) => tls.tls_server_end_point(),
            StreamInner::Tcp(_) => None,
            #[cfg(unix)]
            StreamInner::Unix(_) => None,
        }
    }

    pub async fn read_u8(&mut self, buffer_set: &mut PooledBuffer<BufferSet>) -> Result<u8> {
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
        buffer_set: &mut PooledBuffer<BufferSet>,
        max_length: Option<u32>,
        expects_message: bool,
    ) -> Result<bool> {
        loop {
            let has_unsent = buffer_set.has_unsent() || self.pending_ops.send.is_some();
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

    pub async fn flush(&mut self, buffer_set: &mut PooledBuffer<BufferSet>) -> Result<()> {
        while buffer_set.has_unsent() || self.pending_ops.send.is_some() {
            self.write_or_read(buffer_set).await?;
        }
        Ok(())
    }

    async fn write_or_read(&mut self, buffer_set: &mut PooledBuffer<BufferSet>) -> Result<()> {
        let pending_ops = &mut self.pending_ops;
        let (pool, buffer_set) = buffer_set.pool_and_buffer();
        match &mut self.inner {
            StreamInner::Tcp(stream) => Ok(pending_ops
                .write_or_read_socket(
                    stream,
                    pool,
                    &mut buffer_set.read_buffer,
                    &mut buffer_set.write_buffer,
                    &mut buffer_set.spare_buffer,
                )
                .await?),
            #[cfg(feature = "compio-tls")]
            StreamInner::Tls(tls) => tls.write_or_read(pending_ops, pool, buffer_set).await,
            #[cfg(unix)]
            StreamInner::Unix(stream) => Ok(pending_ops
                .write_or_read_socket(
                    stream,
                    pool,
                    &mut buffer_set.read_buffer,
                    &mut buffer_set.write_buffer,
                    &mut buffer_set.spare_buffer,
                )
                .await?),
        }
    }
}

impl PendingOps {
    async fn write_or_read_socket(
        &mut self,
        stream: &impl ToSharedFd<SocketWithState>,
        pool: &Arc<BufferPool>,
        read_buffer: &mut ReadBuffer,
        write_buffer: &mut WriteBuffer,
        spare_buffer: &mut Vec<u8>,
    ) -> std::io::Result<()> {
        poll_fn(|cx| {
            let sent = self.poll_send(cx, stream, pool, write_buffer, spare_buffer)?;
            let received = self.poll_recv(cx, stream, pool, read_buffer)?;
            match (sent, received) {
                (Poll::Pending, Poll::Pending) => Poll::Pending,
                (Poll::Ready(()), _) | (_, Poll::Ready(())) => Poll::Ready(Ok(())),
            }
        })
        .await
    }

    fn poll_send(
        &mut self,
        cx: &mut Context<'_>,
        stream: &impl ToSharedFd<SocketWithState>,
        pool: &Arc<BufferPool>,
        write_buffer: &mut WriteBuffer,
        spare_buffer: &mut Vec<u8>,
    ) -> Poll<std::io::Result<()>> {
        let mut progress = Poll::Pending;
        loop {
            let send = match &mut self.send {
                Some(send) => send,
                None if write_buffer.is_empty() => return progress.map(Ok),
                None => {
                    let (bytes, write_pos) = write_buffer.take(spare_buffer, pool);
                    self.send
                        .insert(Self::submit_send(stream, bytes.slice(write_pos..)))
                }
            };
            let BufResult(sent, op) = std::task::ready!(Pin::new(send).poll(cx));
            self.send = None;
            let unsent = op.into_inner();
            let write_pos = match sent? {
                0 => return Poll::Ready(Err(ErrorKind::WriteZero.into())),
                sent => unsent.begin() + sent,
            };
            let mut bytes = unsent.into_inner();
            match write_pos < bytes.len() {
                true => self.send = Some(Self::submit_send(stream, bytes.slice(write_pos..))),
                false => {
                    bytes.clear();
                    *spare_buffer = std::mem::take(&mut *bytes);
                    progress = Poll::Ready(());
                }
            }
        }
    }

    fn poll_recv(
        &mut self,
        cx: &mut Context<'_>,
        stream: &impl ToSharedFd<SocketWithState>,
        pool: &Arc<BufferPool>,
        read_buffer: &mut ReadBuffer,
    ) -> Poll<std::io::Result<()>> {
        let recv = self.recv.get_or_insert_with(|| {
            submit(Recv::new(
                stream.to_shared_fd(),
                read_buffer.take(pool).uninit(),
                RecvFlags::empty(),
            ))
        });
        let result = std::task::ready!(Pin::new(recv).poll(cx)).into_inner();
        self.recv = None;
        // SAFETY: the kernel initialized the number of bytes it returned.
        let BufResult(received, buffer) = unsafe { result.map_advanced() };
        read_buffer.restore(buffer.into_inner());
        match received? {
            0 => Poll::Ready(Err(ErrorKind::UnexpectedEof.into())),
            _ => Poll::Ready(Ok(())),
        }
    }

    fn submit_send(
        stream: &impl ToSharedFd<SocketWithState>,
        unsent: Slice<PooledBuffer<Vec<u8>>>,
    ) -> Submit<Send<Slice<PooledBuffer<Vec<u8>>>, SharedFd<SocketWithState>>> {
        submit(Send::new(stream.to_shared_fd(), unsent, SEND_FLAGS))
    }
}

#[cfg(feature = "compio-tls")]
impl TlsStream<TcpStream> {
    async fn handshake(
        &mut self,
        pending_ops: &mut PendingOps,
        pool: &Arc<BufferPool>,
        buffer_set: &mut BufferSet,
    ) -> Result<()> {
        while self.is_handshaking() {
            self.write_or_read(pending_ops, pool, buffer_set).await?;
        }
        Ok(())
    }

    async fn write_or_read(
        &mut self,
        pending_ops: &mut PendingOps,
        pool: &Arc<BufferPool>,
        buffer_set: &mut BufferSet,
    ) -> Result<()> {
        self.step(buffer_set)?;
        pending_ops
            .write_or_read_socket(
                &self.stream,
                pool,
                &mut buffer_set.ciphertext_read,
                &mut buffer_set.ciphertext_write,
                &mut buffer_set.spare_buffer,
            )
            .await?;
        self.step(buffer_set)
    }
}
