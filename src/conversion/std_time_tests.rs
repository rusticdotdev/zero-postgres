use super::*;
use crate::conversion::temporal_util::tests::{
    assert_converts_binary_up_to_the_limits, assert_converts_intervals,
    assert_converts_server_values, assert_encodes_out_of_range, assert_encodes_unless_out_of_range,
    assert_precision_loss, assert_rejects_infinity, assert_rejects_other_types_and_lengths,
};
use crate::conversion::{ConnContext, FromWireValue};
use crate::protocol::types::oid;

#[test]
fn interval_conversions() {
    assert_converts_intervals(|interval: Interval| interval, Some);
    assert_rejects_other_types_and_lengths(oid::INTERVAL, &[Interval::default()]);
}

#[test]
fn duration_conversions() {
    assert_converts_intervals(
        |duration: Duration| duration,
        |interval| match interval {
            Interval {
                months: 0,
                days: 0,
                microseconds: microseconds @ 0..,
            } => Some(Duration::from_micros(microseconds.unsigned_abs())),
            _ => None,
        },
    );
    let sub_microsecond = [Duration::from_nanos(1), Duration::new(1, 999)];
    assert_precision_loss(oid::INTERVAL, &sub_microsecond);
    assert_encodes_out_of_range(&Duration::from_micros(i64::MAX as u64 + 1), oid::INTERVAL);
    assert_rejects_other_types_and_lengths(
        oid::INTERVAL,
        &[Duration::from_secs(1), sub_microsecond[0]],
    );
}

#[cfg(windows)]
const SYSTEM_TIME_USECS: core::ops::RangeInclusive<i64> =
    -12_591_158_400_000_000..=909_746_045_285_477_580;
#[cfg(not(windows))]
const SYSTEM_TIME_USECS: core::ops::RangeInclusive<i64> = i64::MIN + 1..=i64::MAX - 1;

#[cfg(windows)]
const SYSTEM_TIME_RESOLUTION: Duration = Duration::from_nanos(100);
#[cfg(not(windows))]
const SYSTEM_TIME_RESOLUTION: Duration = Duration::from_nanos(1);

fn system_time(pg_usecs: i128) -> Option<SystemTime> {
    let unix_usecs = pg_usecs + 946_684_800_000_000;
    let distance = Duration::new(
        (unix_usecs.unsigned_abs() / 1_000_000) as u64,
        (unix_usecs.unsigned_abs() % 1_000_000) as u32 * 1_000,
    );
    if unix_usecs < 0 {
        UNIX_EPOCH.checked_sub(distance)
    } else {
        UNIX_EPOCH.checked_add(distance)
    }
}

#[test]
fn system_time_conversions() {
    assert_converts_server_values::<SystemTime>(oid::TIMESTAMPTZ, SYSTEM_TIME_USECS);
    assert_converts_binary_up_to_the_limits::<SystemTime>(oid::TIMESTAMPTZ, SYSTEM_TIME_USECS);
    assert_rejects_infinity::<SystemTime>(oid::TIMESTAMPTZ);
    let sub_microsecond = [
        UNIX_EPOCH + SYSTEM_TIME_RESOLUTION,
        UNIX_EPOCH - Duration::from_micros(1) - SYSTEM_TIME_RESOLUTION,
    ];
    assert_precision_loss(oid::TIMESTAMPTZ, &sub_microsecond);
    assert_rejects_other_types_and_lengths(oid::TIMESTAMPTZ, &[UNIX_EPOCH, sub_microsecond[0]]);
}

#[test]
fn system_time_is_microseconds_since_2000() {
    let (min, max) = (i128::from(i64::MIN), i128::from(i64::MAX));
    for pg_usecs in [
        min - 1,
        min,
        min + 1,
        -946_684_800_000_001,
        -946_684_800_000_000,
        -946_684_799_999_999,
        -1,
        0,
        758_629_845_123_456,
        max - 1,
        max,
        max + 1,
    ] {
        if let Some(system_time) = system_time(pg_usecs) {
            assert_encodes_unless_out_of_range(&system_time, oid::TIMESTAMPTZ, pg_usecs);
            if pg_usecs > min && pg_usecs < max {
                let binary = (pg_usecs as i64).to_be_bytes();
                assert_eq!(
                    SystemTime::from_binary(oid::TIMESTAMPTZ, &binary, &ConnContext::default())
                        .unwrap(),
                    system_time
                );
            }
        }
    }
}
