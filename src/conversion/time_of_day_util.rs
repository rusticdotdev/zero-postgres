#[cfg(test)]
#[path = "time_of_day_util_tests.rs"]
mod tests;

pub(super) struct TimeOfDay {
    pub(super) hour: u32,
    pub(super) minute: u32,
    pub(super) second: u32,
    pub(super) microsecond: u32,
}

pub(super) fn number2(tens: u8, ones: u8) -> Option<u32> {
    (tens.is_ascii_digit() && ones.is_ascii_digit())
        .then(|| u32::from(tens - b'0') * 10 + u32::from(ones - b'0'))
}

pub(super) fn sexagesimal(tens: u8, ones: u8) -> Option<u32> {
    number2(tens, ones).filter(|&value| value < 60)
}

pub(super) fn digit_count(bytes: &[u8], max: usize) -> usize {
    bytes
        .iter()
        .take(max + 1)
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(bytes.len().min(max + 1))
}

pub(super) fn decimal(digits: &[u8]) -> u32 {
    digits
        .iter()
        .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'))
}

pub(super) fn parse_time_of_day(bytes: &[u8]) -> Option<(TimeOfDay, &[u8])> {
    let [
        hour_tens,
        hour_ones,
        b':',
        minute_tens,
        minute_ones,
        b':',
        second_tens,
        second_ones,
        rest @ ..,
    ] = bytes
    else {
        return None;
    };
    let (microsecond, rest) = match rest {
        [b'.', rest @ ..] => {
            let fraction_len = digit_count(rest, 6);
            if !(1..=6).contains(&fraction_len) {
                return None;
            }
            let (fraction, rest) = rest.split_at(fraction_len);
            (
                decimal(fraction) * 10_u32.pow(6 - fraction_len as u32),
                rest,
            )
        }
        _ => (0, rest),
    };
    Some((
        TimeOfDay {
            hour: number2(*hour_tens, *hour_ones)?,
            minute: sexagesimal(*minute_tens, *minute_ones)?,
            second: sexagesimal(*second_tens, *second_ones)?,
            microsecond,
        },
        rest,
    ))
}
