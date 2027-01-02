//! Extended query protocol backend messages.

use zerocopy::{FromBytes, Immutable, KnownLayout};

use crate::error::Result;
use crate::protocol::backend::protocol_bug;
use crate::protocol::types::Oid;
use zerocopy::byteorder::big_endian::U16 as U16BE;

/// ParameterDescription message header.
#[derive(Debug, Clone, Copy, FromBytes, KnownLayout, Immutable)]
#[repr(C, packed)]
pub struct ParameterDescriptionHead {
    /// Number of parameters
    pub num_params: U16BE,
}

/// ParameterDescription message - describes parameters for a prepared statement.
#[derive(Debug, Clone, Copy)]
pub struct ParameterDescription<'a> {
    /// Parameter type OIDs
    param_oids: &'a [Oid],
}

impl<'a> ParameterDescription<'a> {
    /// Parse a ParameterDescription message from payload bytes.
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let Ok((head, rest)) = ParameterDescriptionHead::ref_from_prefix(payload) else {
            return protocol_bug("ParameterDescription: missing parameter count");
        };
        let Ok((param_oids, _)) =
            <[Oid]>::ref_from_prefix_with_elems(rest, usize::from(head.num_params.get()))
        else {
            return protocol_bug("ParameterDescription: truncated parameter OIDs");
        };

        Ok(Self { param_oids })
    }

    /// Get the number of parameters.
    pub fn len(&self) -> usize {
        self.param_oids.len()
    }

    /// Check if there are no parameters.
    pub fn is_empty(&self) -> bool {
        self.param_oids.is_empty()
    }

    /// Get parameter type OIDs.
    pub fn oids(&self) -> &'a [Oid] {
        self.param_oids
    }

    /// Iterate over parameter type OIDs.
    pub fn iter(&self) -> impl Iterator<Item = &'a Oid> {
        self.param_oids.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::protocol::types::oid;

    fn assert_protocol_bug<T: std::fmt::Debug>(result: Result<T>, expected: &str) {
        assert!(
            matches!(&result, Err(Error::ProtocolBug(message)) if message == expected),
            "expected ProtocolBug({expected:?}), got {result:?}"
        );
    }

    #[test]
    fn parameter_description_parses_oids() {
        let payload = [0, 2, 0, 0, 0, 23, 0, 0, 0, 25];
        let description = ParameterDescription::parse(&payload).unwrap();
        assert_eq!(description.oids(), [oid::INT4, oid::TEXT]);
    }

    #[test]
    fn parameter_description_rejects_missing_parameter_count() {
        for payload in [&[][..], &[0]] {
            assert_protocol_bug(
                ParameterDescription::parse(payload),
                "ParameterDescription: missing parameter count",
            );
        }
    }

    #[test]
    fn parameter_description_rejects_truncated_oids() {
        let payload = [0, 2, 0, 0, 0, 23, 0, 0, 0];
        assert_protocol_bug(
            ParameterDescription::parse(&payload),
            "ParameterDescription: truncated parameter OIDs",
        );
    }
}
