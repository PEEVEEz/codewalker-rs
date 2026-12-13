use std::fmt;

/// Common error type for parsing game files.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unexpected end of data: needed {needed} bytes at offset {offset:#x}, have {len}")]
    Eof {
        offset: u64,
        needed: usize,
        len: usize,
    },
    #[error("invalid pointer {0:#x}")]
    BadPointer(u64),
    #[error("invalid magic: expected {expected}, found {found:#010x}")]
    BadMagic { expected: &'static str, found: u32 },
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("invalid data: {0}")]
    Invalid(String),
    #[error("decryption keys are not loaded")]
    NoKeys,
    #[error("{context}: {source}")]
    Context {
        context: String,
        #[source]
        source: Box<Error>,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn invalid(msg: impl fmt::Display) -> Self {
        Error::Invalid(msg.to_string())
    }
    pub fn unsupported(msg: impl fmt::Display) -> Self {
        Error::Unsupported(msg.to_string())
    }
}

/// Extension to attach context to errors: `.context("reading drawable")?`.
pub trait ResultExt<T> {
    fn context(self, ctx: impl fmt::Display) -> Result<T>;
}

impl<T> ResultExt<T> for Result<T> {
    fn context(self, ctx: impl fmt::Display) -> Result<T> {
        self.map_err(|e| Error::Context {
            context: ctx.to_string(),
            source: Box::new(e),
        })
    }
}
