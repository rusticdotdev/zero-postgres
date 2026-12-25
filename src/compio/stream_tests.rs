use std::io::{Read, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::time::Duration;

use super::*;

const READY_FOR_QUERY: &[u8] = b"Z\x00\x00\x00\x05I";

fn stream_pair() -> std::io::Result<(Stream, StdUnixStream)> {
    let (client, server) = StdUnixStream::pair()?;
    Ok((
        Stream::unix(UnixStream::from_std(client)?, ClientTimeout::default()),
        server,
    ))
}

async fn returned_buffer(pool: &BufferPool) -> Vec<u8> {
    let mut buffer = Vec::new();
    for _ in 0..100 {
        pool.refill(&mut buffer);
        if buffer.capacity() > 0 {
            break;
        }
        compio::time::sleep(Duration::from_millis(10)).await;
    }
    buffer
}

#[compio::test]
async fn completed_operations_give_their_buffers_back_to_the_buffer_set() {
    let pool = Arc::new(BufferPool::default());
    let mut buffer_set = pool.get_buffer_set();
    let read_ptr = buffer_set.read_buffer.unread().as_ptr();
    let write_ptr = buffer_set.write_buffer.bytes.as_ptr();
    let (mut stream, mut server) = stream_pair().unwrap();

    server.write_all(READY_FOR_QUERY).unwrap();
    buffer_set.write_buffer.bytes.extend_from_slice(b"query");
    stream.flush(&mut buffer_set).await.unwrap();
    assert!(
        stream
            .read_message(&mut buffer_set, None, true)
            .await
            .unwrap()
    );
    let mut sent = [0; 5];
    server.read_exact(&mut sent).unwrap();

    assert_eq!(&sent, b"query");
    assert_eq!(buffer_set.payload(), b"I");
    assert_eq!(buffer_set.payload().as_ptr(), read_ptr.wrapping_add(5));
    assert_eq!(buffer_set.spare_buffer.as_ptr(), write_ptr);
}

#[compio::test]
async fn dropped_stream_returns_the_buffer_of_a_pending_recv_to_the_pool() {
    let pool = Arc::new(BufferPool::default());
    let mut buffer_set = pool.get_buffer_set();
    let read_ptr = buffer_set.read_buffer.unread().as_ptr();
    let (mut stream, _server) = stream_pair().unwrap();

    let read = stream.read_message(&mut buffer_set, None, true);
    compio::time::timeout(Duration::from_millis(10), read)
        .await
        .unwrap_err();
    drop(stream);
    drop(buffer_set);

    let returned = returned_buffer(&pool).await;
    assert_eq!(returned.as_ptr(), read_ptr);
    drop(PooledBuffer::new(Arc::clone(&pool), returned));

    let mut next_buffer_set = pool.get_buffer_set();
    let (mut next_stream, mut next_server) = stream_pair().unwrap();
    next_server.write_all(READY_FOR_QUERY).unwrap();
    assert!(
        next_stream
            .read_message(&mut next_buffer_set, None, true)
            .await
            .unwrap()
    );
    assert_eq!(next_buffer_set.payload().as_ptr(), read_ptr.wrapping_add(5));
}
