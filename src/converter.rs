//! Optional document conversion.
//!
//! ctxclip is primarily a fast source/context collector. It should not embed a
//! full document-processing stack inside the Rust binary: native parsers for
//! PDFs, Office files, spreadsheets, presentations, and ebooks would add a lot
//! of complexity for a feature that is useful but optional.
//!
//! Instead, document conversion is handled through a small process boundary
//! around Microsoft MarkItDown. When enabled, selected document files are passed
//! to the `markitdown` executable and its Markdown output becomes the file
//! content inserted into the generated context.
//!
//! This gives us a good trade-off:
//!
//! - ctxclip stays small and fast for normal source-code workflows;
//! - document conversion is available when the user wants it;
//! - MarkItDown can evolve independently from ctxclip;
//! - missing Python/MarkItDown dependencies do not break normal usage.
//!
//! Security note:
//!
//! MarkItDown is executed directly with [`std::process::Command`]. We never use a
//! shell, so file paths cannot be interpreted as shell syntax.

use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;

/// Default per-file limit for converted Markdown output.
///
/// `--max-file-size` limits the input document size before conversion. Converted
/// output needs a separate limit because compact binary documents can expand
/// into very large Markdown text. Keeping this bounded prevents a single
/// document from unexpectedly producing an enormous prompt.
pub const DEFAULT_CONVERTED_MAX_SIZE: u64 = 2 * 1024 * 1024;

/// Default executable name used when the user enables MarkItDown without
/// providing `--markitdown-bin`.
pub const DEFAULT_MARKITDOWN_BIN: &str = "markitdown";

/// Document extensions eligible for MarkItDown conversion by default.
///
/// Some of these formats are technically text-like, such as HTML, CSV, JSON, and
/// XML. They are still listed here because MarkItDown can sometimes normalize
/// them into Markdown that is more useful for LLM context. When conversion is
/// disabled, the scanner can still read valid UTF-8 files directly as text.
pub const DEFAULT_DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "docx", "pptx", "xlsx", "xls", "html", "htm", "csv", "json", "xml", "epub", "rtf",
    "odt", "ods", "odp",
];

/// Maximum amount of stderr kept from MarkItDown failures.
///
/// We keep stderr bounded because converter errors can sometimes be very noisy.
/// The pipe is still fully drained; this limit only controls how much text is
/// retained for the final error message.
const STDERR_CAPTURE_LIMIT: usize = 8 * 1024;

/// Buffer size used while streaming converter stdout/stderr.
const READ_BUFFER_SIZE: usize = 8 * 1024;

/// User-facing conversion settings after CLI/config/default merge.
///
/// This type intentionally contains only concrete values. By the time a
/// [`ConversionOptions`] reaches the scanner, there should be no remaining
/// precedence logic such as "CLI vs config vs default".
#[derive(Clone, Debug)]
pub struct ConversionOptions {
    /// Whether selected document files should be converted with MarkItDown.
    pub markitdown: bool,

    /// Whether conversion failures should stop the entire run.
    ///
    /// When false, ctxclip can skip failed documents and continue collecting the
    /// rest of the context. When true, missing MarkItDown or failed conversions
    /// become hard errors.
    pub require_markitdown: bool,

    /// Executable path or command name used to invoke MarkItDown.
    pub markitdown_bin: String,

    /// Extensions treated as document-conversion candidates.
    pub document_extensions: Vec<String>,

    /// Maximum allowed Markdown output size for each converted document.
    pub converted_max_size: u64,

    /// Whether document-like files should be skipped entirely.
    pub skip_documents: bool,
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            markitdown: false,
            require_markitdown: false,
            markitdown_bin: DEFAULT_MARKITDOWN_BIN.to_string(),
            document_extensions: DEFAULT_DOCUMENT_EXTENSIONS
                .iter()
                .map(|extension| extension.to_string())
                .collect(),
            converted_max_size: DEFAULT_CONVERTED_MAX_SIZE,
            skip_documents: false,
        }
    }
}

/// Abstraction over document conversion.
///
/// The production implementation is [`MarkitdownConverter`], but the scanner
/// should not need to know whether conversion is backed by a real process, a
/// fake converter in tests, or a future native implementation.
///
/// This seam keeps scanner tests fast and deterministic: they can model
/// availability, conversion failures, and size errors without requiring Python
/// or MarkItDown to be installed on the machine running tests.
pub trait DocumentConverter {
    /// Return whether the converter appears usable.
    fn is_available(&self) -> bool;

    /// Convert `path` into Markdown.
    ///
    /// Implementations must enforce `max_output_size` and return
    /// [`ConversionError::TooLarge`] if the converted content exceeds it.
    fn convert(&self, path: &Path, max_output_size: u64) -> ConversionResult;
}

/// Result type returned by document converters.
pub type ConversionResult = Result<String, ConversionError>;

/// Errors that can happen while converting a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversionError {
    /// The configured converter executable could not be found.
    Unavailable(String),

    /// The converter started but failed.
    Failed(String),

    /// The converter produced more Markdown than the configured limit.
    TooLarge { limit: u64 },

    /// The converter produced bytes that were not valid UTF-8.
    InvalidUtf8,
}

/// Process-backed MarkItDown converter.
///
/// This type is deliberately small. It stores only the executable name/path; all
/// process management is handled in helper functions below so the behavior is
/// easy to test and review.
#[derive(Clone, Debug)]
pub struct MarkitdownConverter {
    bin: String,
}

impl MarkitdownConverter {
    /// Create a converter that invokes `bin`.
    pub fn new(bin: impl Into<String>) -> Self {
        Self { bin: bin.into() }
    }
}

impl DocumentConverter for MarkitdownConverter {
    fn is_available(&self) -> bool {
        probe_markitdown(&self.bin)
    }

    fn convert(&self, path: &Path, max_output_size: u64) -> ConversionResult {
        run_markitdown(&self.bin, path, max_output_size)
    }
}

/// Check whether the MarkItDown executable can be started.
///
/// This is intentionally a lightweight probe. A successful process launch is
/// enough to treat the converter as available. If the executable exists but
/// exits with an error for `--version`, we still return true: the actual
/// conversion path will produce a better file-specific error later.
///
/// Only `NotFound` is considered unavailable.
fn probe_markitdown(bin: &str) -> bool {
    match Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
    }
}

/// Run MarkItDown for one document and return its Markdown output.
///
/// The implementation is careful about process IO:
///
/// - stdout is streamed and bounded by `max_output_size`;
/// - stderr is drained concurrently to avoid deadlocks with chatty converters;
/// - stderr is captured only up to [`STDERR_CAPTURE_LIMIT`] for diagnostics;
/// - the child is killed if output grows beyond the configured limit.
fn run_markitdown(bin: &str, path: &Path, max_output_size: u64) -> ConversionResult {
    let mut child = spawn_markitdown(bin, path)?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ConversionError::Failed("could not capture stdout".to_string()))?;

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ConversionError::Failed("could not capture stderr".to_string()))?;

    // Drain stderr on a helper thread while stdout is read on the main thread.
    // Without this, a converter that writes enough stderr could block because
    // its stderr pipe fills up before stdout is fully consumed.
    let stderr_thread = thread::spawn(move || capture_limited(stderr, STDERR_CAPTURE_LIMIT));

    let stdout_bytes = match read_bounded_stdout(&mut stdout, max_output_size) {
        Ok(stdout) => stdout,
        Err(ConversionError::TooLarge { limit }) => {
            // The process has already produced more content than the user wants.
            // Kill it instead of letting it continue doing work we will discard.
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_thread.join();

            return Err(ConversionError::TooLarge { limit });
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_thread.join();

            return Err(error);
        }
    };

    let status = child
        .wait()
        .map_err(|error| ConversionError::Failed(error.to_string()))?;

    let stderr_bytes = stderr_thread
        .join()
        .unwrap_or_else(|_| b"failed to read converter stderr".to_vec());

    validate_markitdown_result(bin, status, stdout_bytes, stderr_bytes)
}

/// Spawn the external MarkItDown process.
///
/// The document path is passed as a normal argument, not through a shell. That
/// keeps paths safe even when they contain spaces, quotes, dollar signs, or other
/// characters that would be meaningful to a shell.
fn spawn_markitdown(bin: &str, path: &Path) -> Result<std::process::Child, ConversionError> {
    Command::new(bin)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ConversionError::Unavailable(markitdown_missing_message(bin))
            } else {
                ConversionError::Failed(error.to_string())
            }
        })
}

/// Read converter stdout while enforcing a byte limit.
///
/// The returned bytes are not decoded here. Keeping decoding separate makes the
/// function focused on IO and size control; UTF-8 validation happens once the
/// process has completed successfully.
fn read_bounded_stdout<R: Read>(
    stdout: &mut R,
    max_output_size: u64,
) -> Result<Vec<u8>, ConversionError> {
    let max_len = usize::try_from(max_output_size).unwrap_or(usize::MAX);

    let mut output = Vec::new();
    let mut buffer = [0u8; READ_BUFFER_SIZE];

    loop {
        let read = stdout
            .read(&mut buffer)
            .map_err(|error| ConversionError::Failed(error.to_string()))?;

        if read == 0 {
            return Ok(output);
        }

        if output.len().saturating_add(read) > max_len {
            return Err(ConversionError::TooLarge {
                limit: max_output_size,
            });
        }

        output.extend_from_slice(&buffer[..read]);
    }
}

/// Convert process status and captured bytes into a final conversion result.
fn validate_markitdown_result(
    bin: &str,
    status: ExitStatus,
    stdout_bytes: Vec<u8>,
    stderr_bytes: Vec<u8>,
) -> ConversionResult {
    if !status.success() {
        return Err(ConversionError::Failed(markitdown_failure_message(
            bin,
            status,
            &stderr_bytes,
        )));
    }

    String::from_utf8(stdout_bytes).map_err(|_| ConversionError::InvalidUtf8)
}

/// Capture at most `limit` bytes while still draining the entire stream.
///
/// Draining matters more than capturing. The helper keeps reading until EOF so
/// the child process cannot block on a full pipe, but it only retains enough
/// bytes to make the final error useful.
fn capture_limited<R: Read>(mut reader: R, limit: usize) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut buffer = [0u8; READ_BUFFER_SIZE];

    while let Ok(read) = reader.read(&mut buffer) {
        if read == 0 {
            break;
        }

        let remaining = limit.saturating_sub(captured.len());
        if remaining > 0 {
            captured.extend_from_slice(&buffer[..read.min(remaining)]);
        }
    }

    captured
}

/// User-facing message for a missing MarkItDown executable.
fn markitdown_missing_message(bin: &str) -> String {
    format!("`{bin}` was not found. Install it with: pip install 'markitdown[all]'")
}

/// User-facing message for a failed MarkItDown conversion.
fn markitdown_failure_message(bin: &str, status: ExitStatus, stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let reason = stderr.trim();

    if reason.is_empty() {
        conversion_failure_help(&format!("{bin} exited with {status}"))
    } else {
        conversion_failure_help(reason)
    }
}

/// Add a short hint to converter failures.
///
/// Many MarkItDown failures are caused by missing optional readers. The hint is
/// intentionally concise and points users to the all-in install without trying
/// to diagnose every possible document-parser failure.
fn conversion_failure_help(message: &str) -> String {
    format!(
        "{message}. Some document formats require MarkItDown optional readers; try: pip install 'markitdown[all]'"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Test converter used by scanner tests and unit tests.
    ///
    /// This avoids requiring MarkItDown in normal test runs while still letting
    /// us model the behavior the scanner cares about.
    struct FakeConverter {
        available: bool,
        result: ConversionResult,
    }

    impl DocumentConverter for FakeConverter {
        fn is_available(&self) -> bool {
            self.available
        }

        fn convert(&self, _path: &Path, _max_output_size: u64) -> ConversionResult {
            self.result.clone()
        }
    }

    #[test]
    fn conversion_options_have_dependency_free_defaults() {
        let options = ConversionOptions::default();

        assert!(!options.markitdown);
        assert!(!options.require_markitdown);
        assert_eq!(options.markitdown_bin, DEFAULT_MARKITDOWN_BIN);
        assert!(options.document_extensions.contains(&"pdf".to_string()));
        assert_eq!(options.converted_max_size, DEFAULT_CONVERTED_MAX_SIZE);
        assert!(!options.skip_documents);
    }

    #[test]
    fn fake_converter_can_model_size_errors() {
        let converter = FakeConverter {
            available: true,
            result: Err(ConversionError::TooLarge { limit: 4 }),
        };

        assert!(converter.is_available());
        assert_eq!(
            converter.convert(Path::new("doc.pdf"), 4),
            Err(ConversionError::TooLarge { limit: 4 })
        );
    }

    #[test]
    fn bounded_stdout_accepts_content_at_limit() {
        let mut input = &b"abcd"[..];
        let output = read_bounded_stdout(&mut input, 4).unwrap();

        assert_eq!(output, b"abcd");
    }

    #[test]
    fn bounded_stdout_rejects_content_over_limit() {
        let mut input = &b"abcde"[..];
        let error = read_bounded_stdout(&mut input, 4).unwrap_err();

        assert_eq!(error, ConversionError::TooLarge { limit: 4 });
    }

    #[test]
    fn capture_limited_drains_but_keeps_only_limit() {
        let input = &b"abcdefghijklmnopqrstuvwxyz"[..];
        let captured = capture_limited(input, 5);

        assert_eq!(captured, b"abcde");
    }

    #[test]
    fn real_markitdown_smoke_when_available() {
        let Some(bin) = real_markitdown_bin() else {
            eprintln!(
                "skipping real MarkItDown smoke test; set CTXCLIP_MARKITDOWN_BIN or create .venv"
            );
            return;
        };

        let dir = TestDir::new();
        let converter = MarkitdownConverter::new(bin.to_string_lossy().to_string());

        assert!(converter.is_available());

        let html = dir.path.join("sample.html");
        fs::write(&html, "<h1>Hello MarkItDown</h1><p>From ctxclip.</p>").unwrap();

        let converted_html = converter.convert(&html, 1024 * 1024).unwrap();
        assert!(converted_html.contains("Hello MarkItDown"));
        assert!(converted_html.contains("From ctxclip"));

        let pdf = dir.path.join("sample.pdf");
        fs::write(&pdf, minimal_pdf("Hello PDF MarkItDown from ctxclip")).unwrap();

        let converted_pdf = converter.convert(&pdf, 1024 * 1024).unwrap();
        assert!(converted_pdf.contains("Hello PDF MarkItDown from ctxclip"));
    }

    /// Locate a real MarkItDown binary for the optional smoke test.
    ///
    /// Normal test runs do not require MarkItDown. This helper only enables the
    /// smoke test when the user explicitly points to a binary or when the local
    /// project virtualenv created by `scripts/install.sh --with-markitdown`
    /// exists.
    fn real_markitdown_bin() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("CTXCLIP_MARKITDOWN_BIN") {
            let path = PathBuf::from(path);
            if path.exists() {
                return Some(path);
            }
        }

        let local_unix = PathBuf::from(".venv/bin/markitdown");
        if local_unix.exists() {
            return Some(local_unix);
        }

        let local_windows = PathBuf::from(".venv/Scripts/markitdown.exe");
        if local_windows.exists() {
            return Some(local_windows);
        }

        None
    }

    /// Temporary directory that cleans itself up when dropped.
    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new() -> Self {
            let id = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();

            let path = std::env::temp_dir().join(format!("ctxclip-markitdown-test-{id}"));
            fs::create_dir_all(&path).unwrap();

            Self { path }
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    /// Create a very small PDF fixture containing visible text.
    ///
    /// This is intentionally minimal and only used for a smoke test. It avoids
    /// adding a PDF-generation dependency just to verify that MarkItDown can be
    /// invoked when available.
    fn minimal_pdf(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 18 Tf 36 100 Td ({text}) Tj ET\n");

        format!(
            "%PDF-1.4\n\
1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 144] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n\
4 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n\
5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n\
xref\n0 6\n0000000000 65535 f \n\
trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n0\n%%EOF\n",
            stream.len(),
            stream
        )
        .into_bytes()
    }
}
