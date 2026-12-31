#[cfg(test)]
#[path = "time_of_day_util_tests.rs"]
mod tests;

#[cfg(any(test, feature = "with-jiff", feature = "with-time"))]
use crate::error::ConversionReason;

#[cfg(any(test, feature = "with-jiff", feature = "with-time"))]
pub(super) const TIME_IS_24: &str = "24:00:00 cannot be decoded as this type";

#[cfg(any(test, feature = "with-jiff", feature = "with-time"))]
pub(super) const TIME_PAST_24: &str = "time is past 24:00:00";

pub(super) struct TimeOfDay {
    pub(super) hour: u8,
    pub(super) minute: u8,
    pub(super) second: u8,
    pub(super) microsecond: u32,
}

pub(super) fn number2(tens: u8, ones: u8) -> Option<u8> {
    (tens.is_ascii_digit() && ones.is_ascii_digit()).then(|| (tens - b'0') * 10 + (ones - b'0'))
}

pub(super) fn sexagesimal(tens: u8, ones: u8) -> Option<u8> {
    number2(tens, ones).filter(|&value| value < 60)
}

pub(super) fn leading_decimal(bytes: &[u8], max_len: usize) -> Option<(u32, usize, &[u8])> {
    let (value, len) = bytes
        .iter()
        .take(max_len + 1)
        .take_while(|byte| byte.is_ascii_digit())
        .fold((0, 0), |(value, len), digit| {
            (value * 10 + u32::from(digit - b'0'), len + 1)
        });
    (1..=max_len)
        .contains(&len)
        .then(|| (value, len, &bytes[len..]))
}

#[cfg(any(test, feature = "with-jiff", feature = "with-time"))]
pub(super) fn parse_time(bytes: &[u8]) -> Result<TimeOfDay, ConversionReason> {
    match parse_time_of_day(bytes) {
        Some((time_of_day @ TimeOfDay { hour: 0..24, .. }, [])) => Ok(time_of_day),
        Some((
            TimeOfDay {
                hour: 24,
                minute: 0,
                second: 0,
                microsecond: 0,
            },
            [],
        )) => Err(ConversionReason::OutOfRange(TIME_IS_24)),
        Some((_, [])) => Err(ConversionReason::OutOfRange(TIME_PAST_24)),
        _ => Err(ConversionReason::Malformed(
            "time text is not in the HH:MM:SS[.ffffff] format",
        )),
    }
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
            let (fraction, fraction_len, rest) = leading_decimal(rest, 6)?;
            (fraction * 10_u32.pow(6 - fraction_len as u32), rest)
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
