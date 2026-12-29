use crate::error::Error;

pub(crate) fn merge_error<E: From<Error>>(error1: E, error2: Error) -> E {
    match error2.is_connection_broken() {
        true => error2.into(),
        false => error1,
    }
}
