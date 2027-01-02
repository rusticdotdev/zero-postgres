use std::io::{Read, Write};
use std::os::unix::net::UnixStream as StdUnixStream;

use super::*;

const LARGER_THAN_SOCKET_BUFFERS: usize = 8 * 1024 * 1024;

fn stream_pair() -> std::io::Result<(Stream, StdUnixStream)> {
    let (client, server) = StdUnixStream::pair()?;
    client.set_nonblocking(true)?;
    Ok((
        Stream::unix(UnixStream::from_std(client)?, ClientTimeout::default()),
        server,
    ))
}

#[tokio::test]
async fn flush_writes_discarding_reads_does_not_deadlock_with_a_peer_blocked_on_writing() {
    let mut buffer_set = BufferSet::default();
    let (mut stream, mut server) = stream_pair().unwrap();
    let writes = vec![b'w'; LARGER_THAN_SOCKET_BUFFERS];
    buffer_set.write_buffer.bytes.extend_from_slice(&writes);
    let server = std::thread::spawn(move || {
        server
            .write_all(&vec![b'r'; LARGER_THAN_SOCKET_BUFFERS])
            .unwrap();
        let mut received = vec![0; LARGER_THAN_SOCKET_BUFFERS];
        server.read_exact(&mut received).unwrap();
        received
    });

    stream
        .flush_writes_discarding_reads(&mut buffer_set)
        .await
        .unwrap();

    assert!(buffer_set.read_buffer.unread().is_empty());
    assert!(server.join().unwrap() == writes);
}

#[tokio::test]
async fn flush_writes_discarding_reads_fails_when_the_peer_closes_before_receiving_all_writes() {
    let mut buffer_set = BufferSet::default();
    let (mut stream, mut server) = stream_pair().unwrap();
    buffer_set
        .write_buffer
        .bytes
        .resize(LARGER_THAN_SOCKET_BUFFERS, b'w');
    let server = std::thread::spawn(move || server.read_exact(&mut [0]).unwrap());

    let result = stream.flush_writes_discarding_reads(&mut buffer_set).await;

    assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
    server.join().unwrap();
}
