use std::fmt;

/// Invalid command-line input detected by the CLI rather than the library.
#[derive(Debug)]
pub(super) struct InputError(pub(super) String);

impl fmt::Display for InputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for InputError {}
