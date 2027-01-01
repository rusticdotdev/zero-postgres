#[inline]
pub(super) fn position_of_byte(bytes: &[u8], is_match: impl Fn(u8) -> bool) -> Option<usize> {
    let (blocks, rest) = bytes.as_chunks::<16>();
    for (index, block) in blocks.iter().enumerate() {
        let matches = u128::from_le_bytes(block.map(|byte| u8::from(is_match(byte))));
        if matches != 0 {
            return Some(index * 16 + matches.trailing_zeros() as usize / 8);
        }
    }
    rest.iter()
        .position(|&byte| is_match(byte))
        .map(|position| blocks.len() * 16 + position)
}
