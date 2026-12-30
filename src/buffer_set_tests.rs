use super::*;

const PAYLOAD_LENGTH: usize = 1000;

fn data_rows() -> impl Iterator<Item = u8> {
    let mut message = vec![b'D'];
    message.extend_from_slice(&(PAYLOAD_LENGTH as u32 + 4).to_be_bytes());
    message.resize(HEADER_LENGTH + PAYLOAD_LENGTH, b'x');
    message.into_iter().cycle()
}

fn read_and_consume(
    buffer_set: &mut BufferSet,
    socket: &mut impl Iterator<Item = u8>,
    unfilled_length: usize,
) -> usize {
    let bytes = &mut buffer_set.read_buffer.bytes;
    let received_length = bytes.capacity() - bytes.len() - unfilled_length;
    bytes.extend(socket.take(received_length));
    while buffer_set.next_message(None).unwrap() {
        assert_eq!(buffer_set.type_byte, b'D');
        assert_eq!(buffer_set.payload(), [b'x'; PAYLOAD_LENGTH]);
    }
    buffer_set.read_buffer.bytes.capacity()
}

#[test]
fn read_buffer_doubles_after_each_full_read_up_to_the_growth_limit() {
    let mut buffer_set = BufferSet::new();
    let mut socket = data_rows();

    let capacities = [(); 5].map(|()| read_and_consume(&mut buffer_set, &mut socket, 0));

    assert_eq!(
        capacities,
        [16, 32, 64, 64, 64].map(|kibibytes| kibibytes * 1024)
    );
}

#[test]
fn read_buffer_keeps_its_capacity_after_partial_reads() {
    let mut buffer_set = BufferSet::new();
    let mut socket = data_rows();

    let capacities = [(); 5].map(|()| read_and_consume(&mut buffer_set, &mut socket, 1));

    assert_eq!(capacities, [BUFFER_CAPACITY; 5]);
}

#[test]
fn read_buffer_growth_from_an_uneven_capacity_stops_at_the_growth_limit() {
    let mut buffer_set = BufferSet::new();
    buffer_set.read_buffer = ReadBuffer::with_capacity(40_000);

    let capacity = read_and_consume(&mut buffer_set, &mut data_rows(), 0);

    assert_eq!(capacity, READ_BUFFER_GROWTH_LIMIT);
}

#[test]
fn message_longer_than_the_growth_limit_fits_after_one_reservation() {
    let mut buffer_set = BufferSet::new();
    let payload_length = 100_000;
    let bytes = &mut buffer_set.read_buffer.bytes;
    bytes.push(b'D');
    bytes.extend_from_slice(&(payload_length as u32 + 4).to_be_bytes());
    bytes.resize(BUFFER_CAPACITY, b'x');

    assert!(!buffer_set.next_message(None).unwrap());

    let reserved = &mut buffer_set.read_buffer.bytes;
    let reserved_ptr = reserved.as_ptr();
    reserved.resize(HEADER_LENGTH + payload_length, b'x');
    assert_eq!(reserved.as_ptr(), reserved_ptr);
    assert!(buffer_set.next_message(None).unwrap());
    assert_eq!(buffer_set.payload().len(), payload_length);
}
