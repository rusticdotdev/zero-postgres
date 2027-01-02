use super::*;
use crate::error::Error;

#[test]
fn copy_response_reads_overall_format_then_counted_column_formats() {
    for (format, code) in [(FormatCode::Text, 0), (FormatCode::Binary, 1)] {
        for column_count in 0..=2u8 {
            let mut payload = vec![code, 0, column_count];
            for _ in 0..column_count {
                payload.extend_from_slice(&[0, code]);
            }

            let response = CopyResponse::parse(&payload).unwrap();
            assert_eq!(response.format, format);
            assert_eq!(response.is_binary(), format == FormatCode::Binary);
            assert_eq!(
                response.column_formats,
                vec![format; usize::from(column_count)]
            );

            for length in 0..payload.len() {
                let result = CopyResponse::parse(&payload[..length]);
                assert!(
                    matches!(result, Err(Error::ProtocolBug(_))),
                    "{length} bytes of {payload:?}: {result:?}"
                );
            }
        }
    }
}
