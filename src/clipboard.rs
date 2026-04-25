//! Clipboard integration.
//!
//! `ctxclip` intentionally avoids a native clipboard dependency. Clipboard
//! crates are convenient, but they often pull platform-specific backends,
//! optional system libraries, or extra build complexity. For this project,
//! calling the platform clipboard command is small, predictable, and easy to
//! reason about.
//!
//! Supported backends:
//!
//! - macOS: `pbcopy`
//! - Windows: `clip`
//! - Linux/Unix: `wl-copy`, then `xclip`, then `xsel`
//!
//! The generated context is written to the child process through stdin. We never
//! execute through a shell, so the context text cannot be interpreted as shell
//! syntax, even if it contains quotes, backticks, redirects, or arbitrary code.

use std::io::Write;
use std::process::{Command, Stdio};

use crate::error::{CtxclipError, Result};

/// Copy `text` to the system clipboard.
///
/// The function tries each platform-appropriate backend in order. Missing
/// backends are ignored so Linux users can have any one of `wl-copy`, `xclip`,
/// or `xsel` installed. Backends that exist but fail are remembered and reported
/// if no later backend succeeds.
///
/// This gives a good user experience:
///
/// - if no clipboard command exists, the error says so;
/// - if a command exists but fails, the error includes its stderr/status;
/// - the user always gets a practical fallback suggestion.
pub fn copy_to_clipboard(text: &str) -> Result<()> {
    let mut failures = Vec::new();

    for backend in clipboard_backends() {
        match backend.copy(text) {
            Ok(()) => return Ok(()),
            Err(BackendError::Unavailable) => {
                // A missing binary is normal during fallback probing. For
                // example, many Linux systems have `xclip` but not `wl-copy`.
            }
            Err(BackendError::Failed(message)) => failures.push(message),
        }
    }

    Err(CtxclipError::Clipboard(format!(
        "{}. Try --stdout or --save <file>.",
        clipboard_failure_message(&failures)
    )))
}

/// A single clipboard command candidate.
///
/// The command and its arguments are static because the supported backends are
/// fixed at compile time per target OS. Keeping this as a tiny struct makes the
/// fallback loop read naturally and keeps command execution isolated.
#[derive(Clone, Copy, Debug)]
struct ClipboardBackend {
    command: &'static str,
    args: &'static [&'static str],
}

impl ClipboardBackend {
    /// Try to copy text using this backend.
    ///
    /// We spawn the process directly with [`Command`], pipe the context to stdin,
    /// discard stdout, and capture stderr. Capturing stderr is useful because
    /// tools such as `xclip` can fail with actionable messages when no display
    /// server is available.
    fn copy(self, text: &str) -> std::result::Result<(), BackendError> {
        let mut child = self.spawn()?;

        write_clipboard_payload(&mut child, self.command, text)?;

        let output = child
            .wait_with_output()
            .map_err(|error| BackendError::failed(self.command, error))?;

        if output.status.success() {
            Ok(())
        } else {
            Err(BackendError::Failed(format_process_failure(
                self.command,
                output.status,
                &output.stderr,
            )))
        }
    }

    /// Start the clipboard command.
    ///
    /// `NotFound` is treated specially because it means "try the next backend",
    /// not "the installation is broken".
    fn spawn(self) -> std::result::Result<std::process::Child, BackendError> {
        Command::new(self.command)
            .args(self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    BackendError::Unavailable
                } else {
                    BackendError::failed(self.command, error)
                }
            })
    }
}

/// Clipboard backends to try for the current target.
///
/// On Linux/Unix we prefer `wl-copy` first because Wayland is increasingly the
/// default on modern desktops. `xclip` and `xsel` remain useful fallbacks for
/// X11 environments and older setups.
fn clipboard_backends() -> &'static [ClipboardBackend] {
    #[cfg(target_os = "macos")]
    {
        &[ClipboardBackend {
            command: "pbcopy",
            args: &[],
        }]
    }

    #[cfg(target_os = "windows")]
    {
        &[ClipboardBackend {
            command: "clip",
            args: &[],
        }]
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        &[
            ClipboardBackend {
                command: "wl-copy",
                args: &[],
            },
            ClipboardBackend {
                command: "xclip",
                args: &["-selection", "clipboard"],
            },
            ClipboardBackend {
                command: "xsel",
                args: &["--clipboard", "--input"],
            },
        ]
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", unix)))]
    {
        &[]
    }
}

/// Internal error used while probing clipboard backends.
///
/// This stays separate from [`CtxclipError`] because fallback probing needs more
/// nuance than the public error type:
///
/// - `Unavailable` means the command was not installed, so we should try the
///   next backend silently.
/// - `Failed` means the command existed but could not complete, so we should
///   remember the reason for the final error message.
#[derive(Debug)]
enum BackendError {
    Unavailable,
    Failed(String),
}

impl BackendError {
    fn failed(command: &str, error: impl std::fmt::Display) -> Self {
        Self::Failed(format!("{command}: {error}"))
    }
}

/// Write the generated context to the clipboard process.
///
/// In normal circumstances stdin is always present because we requested
/// `Stdio::piped()` when spawning the child. The `if let` keeps the function
/// defensive and avoids panicking if that ever changes.
fn write_clipboard_payload(
    child: &mut std::process::Child,
    command: &str,
    text: &str,
) -> std::result::Result<(), BackendError> {
    if let Some(stdin) = child.stdin.as_mut() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|error| BackendError::failed(command, error))?;
    }

    Ok(())
}

/// Build a helpful error message for a process that exited unsuccessfully.
fn format_process_failure(
    command: &str,
    status: std::process::ExitStatus,
    stderr: &[u8],
) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let reason = stderr.trim();

    if reason.is_empty() {
        format!("{command} exited with {status}")
    } else {
        format!("{command}: {reason}")
    }
}

/// Convert collected backend failures into one user-facing explanation.
fn clipboard_failure_message(failures: &[String]) -> String {
    if failures.is_empty() {
        "no clipboard backend found".to_string()
    } else {
        format!("clipboard backends failed: {}", failures.join("; "))
    }
}
