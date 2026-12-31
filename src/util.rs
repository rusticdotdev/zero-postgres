use crate::error::{Error, Result};

pub(crate) fn merge_error<E: From<Error>>(error1: E, error2: Error) -> E {
    match error2.is_connection_broken() {
        true => error2.into(),
        false => error1,
    }
}

pub(crate) fn merge_closure_result<T, E: From<Error>>(
    closure_result: std::result::Result<T, E>,
    library_result: Result<()>,
) -> std::result::Result<T, E> {
    match (closure_result, library_result) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(library_error)) => Err(library_error.into()),
        (Err(closure_error), Ok(()) | Err(Error::ConnectionBroken)) => Err(closure_error),
        (Err(closure_error), Err(library_error)) => Err(merge_error(closure_error, library_error)),
    }
}
