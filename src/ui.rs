//! Terminal presentation helpers.
//!
//! ctxclip is a CLI tool, so the output should be pleasant to read without
//! making the core logic depend on ANSI styling, terminal width, Unicode box
//! drawing, or layout decisions.
//!
//! This module keeps terminal presentation in one place:
//!
//! - colors are enabled only for real terminals;
//! - `NO_COLOR` is respected;
//! - stdout/stderr are styled independently;
//! - core modules can return plain data and let this module format it;
//! - layout avoids box-drawing characters because they often render poorly with
//!   different fonts, terminals, locales, or ANSI color sequences.
//!
//! The goal is a modern, minimal terminal UI: readable, quiet, and predictable.

use std::env;
use std::io::{self, IsTerminal};

/// Default width used for compact rows.
///
/// This is not a hard terminal-width assumption. It is only used to keep file
/// rows reasonably aligned when the path is short enough.
const FILE_PATH_COLUMN_WIDTH: usize = 44;

/// Streams can have different terminal/color behavior.
///
/// For example, stdout may be redirected to a file while stderr is still a TTY.
/// Keeping this explicit lets callers choose the correct styling context.
#[derive(Clone, Copy, Debug)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Small ANSI styling helper.
///
/// `Style` is intentionally tiny and copyable. It does not store theme state,
/// terminal dimensions, or output buffers. Its only job is deciding whether ANSI
/// color is allowed and wrapping text when it is.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    color: bool,
}

/// Semantic badge type used by dry-run and summary rows.
#[derive(Clone, Copy, Debug)]
pub enum BadgeKind {
    Good,
    Info,
    Warn,
}

impl Style {
    /// Create a style configuration for a specific output stream.
    ///
    /// Color is enabled only when:
    ///
    /// - the selected stream is a terminal;
    /// - the `NO_COLOR` environment variable is not set.
    ///
    /// This keeps redirected output clean and follows the common `NO_COLOR`
    /// convention.
    pub fn for_stream(stream: Stream) -> Self {
        let is_terminal = match stream {
            Stream::Stdout => io::stdout().is_terminal(),
            Stream::Stderr => io::stderr().is_terminal(),
        };

        Self {
            color: is_terminal && env::var_os("NO_COLOR").is_none(),
        }
    }

    /// Style a primary title.
    pub fn title(&self, text: &str) -> String {
        self.paint(text, "1;36")
    }

    /// Style a section heading.
    pub fn section(&self, text: &str) -> String {
        self.paint(text, "1")
    }

    /// Style a successful status line.
    pub fn success(&self, text: &str) -> String {
        format!("{} {}", self.paint("ok", "1;32"), text)
    }

    /// Style a warning status line.
    pub fn warning(&self, text: &str) -> String {
        format!("{} {}", self.paint("warning:", "1;33"), text)
    }

    /// Style an error status line.
    pub fn error(&self, text: &str) -> String {
        format!("{} {}", self.paint("error:", "1;31"), text)
    }

    /// Style secondary/de-emphasized text.
    pub fn muted(&self, text: &str) -> String {
        self.paint(text, "2")
    }

    /// Style a compact semantic badge such as `[read]` or `[skip]`.
    pub fn badge(&self, text: &str, kind: BadgeKind) -> String {
        let code = match kind {
            BadgeKind::Good => "1;32",
            BadgeKind::Info => "1;36",
            BadgeKind::Warn => "1;33",
        };

        self.paint(&format!("[{text}]"), code)
    }

    /// Wrap text in an ANSI escape sequence when color is enabled.
    fn paint(&self, text: &str, code: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }
}

/// Format a small key/value panel.
///
/// This intentionally does **not** use Unicode borders. Border-style panels look
/// nice in screenshots but are fragile in real terminals, especially when ANSI
/// escape sequences, non-monospace fonts, patched fonts, or copy/paste are
/// involved.
///
/// Output shape:
///
/// ```text
/// ctxclip
///   Root         .
///   Files        12
/// ```
pub fn panel(style: &Style, title: &str, rows: &[(&str, String)]) -> String {
    let mut output = String::new();

    output.push_str(&style.title(title));
    output.push('\n');

    for (label, value) in rows {
        output.push_str(&kv(label, value));
        output.push('\n');
    }

    output
}

/// Format a section heading.
///
/// Kept intentionally minimal: no box drawing, no heavy separators.
pub fn section(style: &Style, text: &str) -> String {
    format!("{} {}", style.paint("==>", "1;36"), style.section(text))
}

/// Format a key/value row.
///
/// The label column is fixed-width so small summaries remain easy to scan.
pub fn kv(label: &str, value: impl AsRef<str>) -> String {
    format!("  {:<22} {}", label, value.as_ref())
}

/// Format a two-column row.
///
/// This is useful for summaries where the left side is a counter name and the
/// right side is a value.
pub fn table_row(left: impl AsRef<str>, right: impl AsRef<str>) -> String {
    format!("  {:<30} {}", left.as_ref(), right.as_ref())
}

/// Format a dry-run file row.
///
/// ANSI sequences make normal `format!("{:<44}", value)` unreliable if applied
/// to the padded value itself. To keep alignment stable, only the badge/detail
/// are styled; the path is padded as plain visible text.
pub fn file_row(
    style: &Style,
    badge: &str,
    badge_kind: BadgeKind,
    path: &str,
    detail: impl AsRef<str>,
) -> String {
    format!(
        "  {}  {} {}",
        style.badge(badge, badge_kind),
        pad_right(path, FILE_PATH_COLUMN_WIDTH),
        style.muted(detail.as_ref())
    )
}

/// Pad visible text to a minimum character width.
///
/// This counts Unicode scalar values, not terminal display cells. That is good
/// enough for project paths, which are normally ASCII-ish. More importantly, it
/// avoids mixing ANSI escape sequences into width calculations.
fn pad_right(value: &str, width: usize) -> String {
    let visible_len = value.chars().count();

    if visible_len >= width {
        value.to_string()
    } else {
        format!("{}{}", value, " ".repeat(width - visible_len))
    }
}
