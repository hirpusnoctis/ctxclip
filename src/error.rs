//! User-facing error type and exit-code mapping.
//!
//! ctxclip is a command-line tool, so its errors should be short, concrete, and
//! actionable. This module keeps that user-facing contract in one place instead
//! of scattering `eprintln!` strings and `std::process::exit` codes throughout
//! the codebase.
//!
//! Exit-code contract:
//!
//! - `0`: success
//! - `1`: operational/runtime failure
//! - `2`: invalid CLI usage or invalid config
//! - `3`: no files matched the selected filters
//!
//! The variants intentionally describe *where* the error belongs from a user's
//! perspective, not necessarily the exact Rust subsystem that produced it. For
//! example, clipboard and conversion errors may both come from child processes,
//! but they deserve different messages and troubleshooting suggestions.

use std::error::Error;
use std::fmt;
use std::io;

/// Result alias used throughout ctxclip.
pub type Result<T> = std::result::Result<T, CtxclipError>;

/// Top-level error type for all user-visible ctxclip failures.
#[derive(Debug)]
pub enum CtxclipError {
    /// Invalid command-line usage.
    ///
    /// Examples:
    ///
    /// - unknown option;
    /// - invalid size value;
    /// - invalid output format;
    /// - root path does not exist.
    Usage(String),

    /// Invalid `.ctxclip` configuration.
    ///
    /// Config errors carry file and line information because users usually want
    /// to jump directly to the broken setting.
    Config {
        path: String,
        line: usize,
        message: String,
    },

    /// Filesystem or IO failure with contextual action text.
    ///
    /// The `action` should describe what ctxclip was trying to do, for example
    /// `cannot read /path/.ctxclip` or `cannot save context.md`.
    Io { action: String, source: io::Error },

    /// Clipboard integration failed.
    ///
    /// Clipboard failures are kept separate from generic IO because they usually
    /// need CLI-specific guidance such as trying `--stdout` or `--save`.
    Clipboard(String),

    /// Document conversion failed.
    ///
    /// This is used for hard conversion failures, especially when the user asked
    /// for required MarkItDown conversion. Non-required conversion failures can
    /// be represented in scan stats instead of aborting the whole run.
    Conversion(String),

    /// The scan completed successfully, but no files matched.
    ///
    /// This is distinct from a runtime error: it often means filters were too
    /// narrow or excludes were too broad.
    NoMatches(String),
}

impl CtxclipError {
    /// Create an IO error with user-facing context.
    ///
    /// Prefer this constructor over building [`CtxclipError::Io`] directly so
    /// call sites stay concise and error messages remain consistently shaped.
    pub fn io(action: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            action: action.into(),
            source,
        }
    }

    /// Return the process exit code associated with this error.
    ///
    /// Keeping this mapping on the error type makes `main` simple:
    ///
    /// ```ignore
    /// eprintln!("ctxclip: {error}");
    /// std::process::exit(error.exit_code());
    /// ```
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) | Self::Config { .. } => 2,
            Self::NoMatches(_) => 3,
            Self::Io { .. } | Self::Clipboard(_) | Self::Conversion(_) => 1,
        }
    }
}

impl fmt::Display for CtxclipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) => f.write_str(message),
            Self::Config {
                path,
                line,
                message,
            } => write!(f, "{path}:{line}: {message}"),
            Self::Io { action, source } => write!(f, "{action}: {source}"),
            Self::Clipboard(message) => f.write_str(message),
            Self::Conversion(message) => f.write_str(message),
            Self::NoMatches(message) => f.write_str(message),
        }
    }
}

impl Error for CtxclipError {
    /// Preserve the underlying IO source when there is one.
    ///
    /// Most ctxclip errors are already user-facing strings, but IO errors carry
    /// a real [`io::Error`] that can be useful to callers, tests, or future
    /// richer diagnostics.
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
