//! Filesystem scanning and content loading.
//!
//! This module is the hot path of ctxclip.
//!
//! A repository scan can touch thousands of filesystem entries, so the order of
//! operations matters a lot. The scanner is intentionally structured as a
//! staged pipeline:
//!
//! 1. let the `ignore` crate handle Git ignore rules during traversal;
//! 2. prune ctxclip-excluded directories before descending into them;
//! 3. apply cheap path filters before opening files;
//! 4. apply extension filters before reading metadata/content;
//! 5. check file size before reading or converting;
//! 6. only invoke MarkItDown after a file is definitely selected;
//! 7. only read full contents when not in dry-run mode.
//!
//! The goal is for normal source-code runs to stay fast even in large
//! repositories, while document conversion remains available as an explicit,
//! bounded opt-in.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::str;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::converter::{ConversionError, ConversionOptions, DocumentConverter};
use crate::error::{CtxclipError, Result};
use crate::filters::{extension_matches, file_extension, is_non_text_document_extension};
use crate::formatter::{ContextFile, FileSource};
use crate::gitignore;
use crate::glob;
use crate::pathutil::normalize_relative_path;
use crate::size;

/// Number of bytes read to quickly classify a file as text/binary.
///
/// This is deliberately small. The probe is not meant to fully validate the
/// file; it is a cheap early signal that avoids reading obvious binary files
/// into memory.
const TEXT_PROBE_LIMIT: usize = 8 * 1024;

/// Fully resolved scanning settings.
///
/// The scanner receives plain data instead of CLI/config objects. By the time a
/// value reaches this struct, all precedence rules have already been resolved in
/// `cli.rs`.
///
/// Keeping this type explicit makes the hot path easier to reason about: the
/// scanner can focus on filesystem traversal, filtering, loading, and
/// conversion decisions.
#[derive(Clone, Debug)]
pub struct ScanOptions {
    /// Optional extension allow-list.
    pub extensions: Option<BTreeSet<String>>,

    /// Include glob-like patterns.
    ///
    /// If empty, every non-excluded file is eligible. If non-empty, a file must
    /// match at least one pattern.
    pub include: Vec<String>,

    /// Exclude glob-like patterns from ctxclip defaults, config, and CLI.
    pub exclude: Vec<String>,

    /// Whether Git ignore rules should be respected by the walker.
    pub respect_gitignore: bool,

    /// Maximum source-file size in bytes.
    ///
    /// This is checked before direct reads and before MarkItDown conversion.
    pub max_file_size: u64,

    /// Whether full file contents should be loaded.
    ///
    /// `false` is used by `--dry-run`; in that mode the scanner still follows
    /// the same selection pipeline but avoids expensive reads/conversions.
    pub load_contents: bool,

    /// Document-conversion settings.
    pub conversion: ConversionOptions,
}

/// Counters collected while scanning.
///
/// These stats are user-facing diagnostics, not perfect filesystem telemetry.
/// For example, files ignored by Git are skipped inside the `ignore` walker and
/// are not all individually counted. That is an intentional performance tradeoff.
#[derive(Debug, Default)]
pub struct ScanStats {
    pub visited_files: usize,
    pub included_files: usize,
    pub converted_files: usize,
    pub skipped_files: usize,
    pub skipped_dirs: usize,
    pub skipped_excluded: usize,
    pub skipped_not_included: usize,
    pub skipped_extension: usize,
    pub skipped_too_large: usize,
    pub skipped_binary: usize,
    pub skipped_invalid_utf8: usize,
    pub skipped_io: usize,
    pub skipped_documents: usize,
    pub skipped_conversion_unavailable: usize,
    pub skipped_conversion_failed: usize,
    pub skipped_converted_too_large: usize,
    pub total_bytes: u64,
}

/// Complete scanner output.
#[derive(Debug, Default)]
pub struct ScanResult {
    /// Files that will be formatted into the final context.
    ///
    /// In dry-run mode this still contains selected files with empty contents.
    /// That keeps sorting and inclusion behavior consistent.
    pub files: Vec<ContextFile>,

    /// Per-file decisions shown by `--dry-run`.
    pub dry_run_entries: Vec<DryRunEntry>,

    /// User-facing scan counters.
    pub stats: ScanStats,
}

/// A file-level decision shown by `--dry-run`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DryRunEntry {
    pub relative_path: String,
    pub size: u64,
    pub action: DryRunAction,
}

/// Human-readable dry-run action.
///
/// The enum keeps selection logic separate from presentation. The scanner emits
/// precise decisions, while terminal/UI code can display the action label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DryRunAction {
    ReadText,
    ConvertWithMarkitdown,
    SkippedDocumentDisabled,
    SkippedDocumentsDisabled,
    SkippedConversionUnavailable,
    SkippedConversionFailed(String),
    SkippedTooLarge,
    SkippedConvertedTooLarge,
}

impl DryRunAction {
    pub fn label(&self) -> String {
        match self {
            DryRunAction::ReadText => "read as text".to_string(),
            DryRunAction::ConvertWithMarkitdown => "convert with MarkItDown".to_string(),
            DryRunAction::SkippedDocumentDisabled => {
                "skipped: document conversion disabled".to_string()
            }
            DryRunAction::SkippedDocumentsDisabled => "skipped: documents disabled".to_string(),
            DryRunAction::SkippedConversionUnavailable => {
                "skipped: MarkItDown unavailable".to_string()
            }
            DryRunAction::SkippedConversionFailed(reason) => {
                format!("skipped: conversion failed: {reason}")
            }
            DryRunAction::SkippedTooLarge => "skipped: file too large".to_string(),
            DryRunAction::SkippedConvertedTooLarge => {
                "skipped: converted output too large".to_string()
            }
        }
    }
}

/// Scan `root` according to `options`.
///
/// `converter` is passed as a trait object so tests can provide a fake converter
/// without requiring Python or MarkItDown. The production caller normally passes
/// a `MarkitdownConverter`.
pub fn scan(
    root: &Path,
    options: &ScanOptions,
    converter: &dyn DocumentConverter,
) -> Result<ScanResult> {
    let mut state = ScanState::new(options, converter);

    walk_files(root, &mut state)?;

    sort_result(&mut state.result);
    state.result.stats.included_files = state.result.files.len();

    Ok(state.result)
}

/// Mutable scan state shared across traversal callbacks.
///
/// This keeps `scan` small and gives helper functions one place to update stats,
/// dry-run entries, and included files.
struct ScanState<'a> {
    result: ScanResult,

    /// Cached MarkItDown availability.
    ///
    /// Checking availability may spawn `markitdown --version`; doing that once
    /// per scan is fine, doing it once per PDF is wasteful.
    converter_available: Option<bool>,

    converter: &'a dyn DocumentConverter,
    options: &'a ScanOptions,
}

impl<'a> ScanState<'a> {
    fn new(options: &'a ScanOptions, converter: &'a dyn DocumentConverter) -> Self {
        Self {
            result: ScanResult::default(),
            converter_available: None,
            converter,
            options,
        }
    }

    fn converter_available(&mut self) -> bool {
        *self
            .converter_available
            .get_or_insert_with(|| self.converter.is_available())
    }
}

/// Sort scanner output deterministically.
fn sort_result(result: &mut ScanResult) {
    result
        .files
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));

    result
        .dry_run_entries
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
}

/// Walk files under `root`.
///
/// Git ignore handling is delegated to `gitignore::walk_builder`. ctxclip's own
/// directory excludes are installed as an additional entry filter so large
/// generated folders can be pruned before traversal.
fn walk_files(root: &Path, state: &mut ScanState<'_>) -> Result<()> {
    let mut builder = gitignore::walk_builder(root, state.options.respect_gitignore);
    let pruned_dirs = install_ctxclip_directory_pruner(root, state.options, &mut builder);

    for entry in builder.build() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                // Broad repository scans should be resilient. A permission error
                // or broken filesystem entry should be counted and skipped
                // rather than aborting the entire run.
                state.result.stats.skipped_io += 1;
                continue;
            }
        };

        // The walker yields the root itself. It is not a file candidate.
        if entry.depth() == 0 {
            continue;
        }

        if entry.error().is_some() {
            // The `ignore` crate can attach non-fatal errors to entries, most
            // commonly from malformed ignore files. Count the issue, but still
            // evaluate the entry when possible.
            state.result.stats.skipped_io += 1;
        }

        let Some(relative) = relative_entry_path(root, entry.path(), &mut state.result.stats)
        else {
            continue;
        };

        let Some(file_type) = entry.file_type() else {
            state.result.stats.skipped_files += 1;
            continue;
        };

        if entry.path_is_symlink() {
            state.result.stats.skipped_files += 1;
            continue;
        }

        if file_type.is_dir() {
            continue;
        }

        if !file_type.is_file() {
            state.result.stats.skipped_files += 1;
            continue;
        }

        state.result.stats.visited_files += 1;
        consider_file(root, relative.path, &relative.display, state)?;
    }

    state.result.stats.skipped_dirs += pruned_dirs.load(Ordering::Relaxed);

    Ok(())
}

/// Relative path information for one walker entry.
struct RelativeEntryPath<'a> {
    path: &'a Path,
    display: String,
}

/// Convert an absolute walker path into root-relative path data.
fn relative_entry_path<'a>(
    root: &Path,
    path: &'a Path,
    stats: &mut ScanStats,
) -> Option<RelativeEntryPath<'a>> {
    let relative_path = match path.strip_prefix(root) {
        Ok(path) => path,
        Err(_) => {
            stats.skipped_io += 1;
            return None;
        }
    };

    Some(RelativeEntryPath {
        path: relative_path,
        display: normalize_relative_path(relative_path),
    })
}

/// Install a directory pruner for ctxclip-specific excludes.
///
/// The `ignore` crate handles Git ignore rules. This filter is only for
/// ctxclip's own default/config/CLI excludes.
///
/// Applying this at directory-entry time is important: if `node_modules/` or
/// `target/` is excluded, we do not want to walk every file inside merely to
/// skip them later.
fn install_ctxclip_directory_pruner(
    root: &Path,
    options: &ScanOptions,
    builder: &mut ignore::WalkBuilder,
) -> Arc<AtomicUsize> {
    let root = root.to_path_buf();
    let exclude = options.exclude.clone();

    let pruned_dirs = Arc::new(AtomicUsize::new(0));
    let pruned_dirs_for_filter = Arc::clone(&pruned_dirs);

    builder.filter_entry(move |entry| {
        if entry.depth() == 0 {
            return true;
        }

        let Some(file_type) = entry.file_type() else {
            return true;
        };

        if !file_type.is_dir() {
            return true;
        }

        let Ok(relative_path) = entry.path().strip_prefix(&root) else {
            return true;
        };

        let relative = normalize_relative_path(relative_path);
        let excluded = glob::matches_any(&exclude, &relative);

        if excluded {
            pruned_dirs_for_filter.fetch_add(1, Ordering::Relaxed);
        }

        !excluded
    });

    pruned_dirs
}

/// Evaluate one regular file.
///
/// This function is deliberately organized in stages. Keep cheap checks above
/// expensive ones:
///
/// - string filters before metadata;
/// - metadata before reads/conversion;
/// - conversion only after a file is selected.
fn consider_file(
    root: &Path,
    relative_path: &Path,
    relative: &str,
    state: &mut ScanState<'_>,
) -> Result<()> {
    if should_skip_by_path_rules(relative, state) {
        return Ok(());
    }

    let absolute_path = root.join(relative_path);
    let Some(size) = source_file_size(&absolute_path, &mut state.result.stats) else {
        return Ok(());
    };

    if size > state.options.max_file_size {
        skip_too_large(state, relative, size);
        return Ok(());
    }

    route_selected_file(&absolute_path, relative, size, state)
}

/// Apply all cheap path-level filters.
fn should_skip_by_path_rules(relative: &str, state: &mut ScanState<'_>) -> bool {
    if is_excluded_by_ctxclip(relative, state.options) {
        skip_file(&mut state.result.stats);
        state.result.stats.skipped_excluded += 1;
        return true;
    }

    if !state.options.include.is_empty() && !glob::matches_any(&state.options.include, relative) {
        skip_file(&mut state.result.stats);
        state.result.stats.skipped_not_included += 1;
        return true;
    }

    if let Some(extensions) = &state.options.extensions {
        if !extension_matches(relative, extensions) {
            skip_file(&mut state.result.stats);
            state.result.stats.skipped_extension += 1;
            return true;
        }
    }

    false
}

/// Read file metadata and return the source size.
fn source_file_size(path: &Path, stats: &mut ScanStats) -> Option<u64> {
    match fs::metadata(path) {
        Ok(metadata) => Some(metadata.len()),
        Err(_) => {
            skip_file(stats);
            stats.skipped_io += 1;
            None
        }
    }
}

/// Decide how a selected file should be handled.
fn route_selected_file(
    absolute_path: &Path,
    relative: &str,
    size: u64,
    state: &mut ScanState<'_>,
) -> Result<()> {
    let extension = file_extension(relative);
    let is_document = is_document_candidate(extension.as_deref(), state.options);

    if is_document && state.options.conversion.skip_documents {
        skip_document(
            state,
            relative,
            size,
            DryRunAction::SkippedDocumentsDisabled,
        );
        return Ok(());
    }

    if is_document && state.options.conversion.markitdown {
        return handle_document_conversion(absolute_path, relative, size, state);
    }

    if is_document
        && extension
            .as_deref()
            .map(is_non_text_document_extension)
            .unwrap_or(false)
    {
        skip_document(state, relative, size, DryRunAction::SkippedDocumentDisabled);
        return Ok(());
    }

    handle_text_file(absolute_path, relative, size, state);
    Ok(())
}

/// Convert a selected document with MarkItDown.
fn handle_document_conversion(
    absolute_path: &Path,
    relative: &str,
    size: u64,
    state: &mut ScanState<'_>,
) -> Result<()> {
    if !state.converter_available() {
        return handle_converter_unavailable(state, relative, size);
    }

    if !state.options.load_contents {
        include_converted_dry_run_file(state, relative, size);
        return Ok(());
    }

    match state
        .converter
        .convert(absolute_path, state.options.conversion.converted_max_size)
    {
        Ok(content) => include_converted_content(state, relative, content, size),
        Err(error) => handle_conversion_error(state, relative, size, error)?,
    }

    Ok(())
}

/// Handle unavailable MarkItDown.
fn handle_converter_unavailable(
    state: &mut ScanState<'_>,
    relative: &str,
    size: u64,
) -> Result<()> {
    if state.options.conversion.require_markitdown {
        return Err(CtxclipError::Conversion(format!(
            "MarkItDown is enabled but `{}` was not found.\nInstall it with: pip install 'markitdown[all]'\nOr run with --no-markitdown.",
            state.options.conversion.markitdown_bin
        )));
    }

    skip_conversion_unavailable(state, relative, size);
    Ok(())
}

/// Include a converted document in dry-run mode without running MarkItDown.
fn include_converted_dry_run_file(state: &mut ScanState<'_>, relative: &str, size: u64) {
    include_file(
        state,
        relative,
        String::new(),
        size,
        FileSource::ConvertedMarkdown,
    );

    state.result.stats.converted_files += 1;
    push_dry_run(state, relative, size, DryRunAction::ConvertWithMarkitdown);
}

/// Include converted Markdown, enforcing the configured output limit.
///
/// The real MarkItDown converter already enforces this limit while reading
/// stdout. This check also protects tests/fake converters and any future
/// converter implementation.
fn include_converted_content(
    state: &mut ScanState<'_>,
    relative: &str,
    content: String,
    size: u64,
) {
    if content.len() as u64 > state.options.conversion.converted_max_size {
        let _ = handle_converted_too_large(state, relative, size);
        return;
    }

    include_file(
        state,
        relative,
        content,
        size,
        FileSource::ConvertedMarkdown,
    );

    state.result.stats.converted_files += 1;
}

/// Read a selected file directly as UTF-8 text.
fn handle_text_file(absolute_path: &Path, relative: &str, size: u64, state: &mut ScanState<'_>) {
    match inspect_text_prefix(absolute_path, size) {
        Ok(TextProbe::Text) => {}
        Ok(TextProbe::Binary) => {
            skip_file(&mut state.result.stats);
            state.result.stats.skipped_binary += 1;
            return;
        }
        Ok(TextProbe::InvalidUtf8) => {
            skip_file(&mut state.result.stats);
            state.result.stats.skipped_invalid_utf8 += 1;
            return;
        }
        Err(_) => {
            skip_file(&mut state.result.stats);
            state.result.stats.skipped_io += 1;
            return;
        }
    }

    let content = if state.options.load_contents {
        match fs::read_to_string(absolute_path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                skip_file(&mut state.result.stats);
                state.result.stats.skipped_invalid_utf8 += 1;
                return;
            }
            Err(_) => {
                skip_file(&mut state.result.stats);
                state.result.stats.skipped_io += 1;
                return;
            }
        }
    } else {
        String::new()
    };

    include_file(state, relative, content, size, FileSource::Text);
    push_dry_run(state, relative, size, DryRunAction::ReadText);
}

/// Add a file to the output set.
fn include_file(
    state: &mut ScanState<'_>,
    relative: &str,
    content: String,
    size: u64,
    source: FileSource,
) {
    state.result.stats.total_bytes = state.result.stats.total_bytes.saturating_add(size);

    state.result.files.push(ContextFile {
        relative_path: relative.to_string(),
        content,
        size,
        source,
    });
}

/// Convert a conversion error into either a hard error or a skipped-file stat.
fn handle_conversion_error(
    state: &mut ScanState<'_>,
    relative: &str,
    size: u64,
    error: ConversionError,
) -> Result<()> {
    match error {
        ConversionError::Unavailable(message) => {
            if state.options.conversion.require_markitdown {
                Err(CtxclipError::Conversion(format!(
                    "{relative}: conversion unavailable: {message}"
                )))
            } else {
                skip_conversion_unavailable(state, relative, size);
                Ok(())
            }
        }
        ConversionError::TooLarge { .. } => handle_converted_too_large(state, relative, size),
        ConversionError::Failed(message) => {
            if state.options.conversion.require_markitdown {
                Err(CtxclipError::Conversion(format!(
                    "{relative}: conversion failed: {message}"
                )))
            } else {
                skip_conversion_failed(state, relative, size, message);
                Ok(())
            }
        }
        ConversionError::InvalidUtf8 => {
            let message = "output was not valid UTF-8".to_string();

            if state.options.conversion.require_markitdown {
                Err(CtxclipError::Conversion(format!(
                    "{relative}: conversion output was not valid UTF-8"
                )))
            } else {
                skip_conversion_failed(state, relative, size, message);
                Ok(())
            }
        }
    }
}

/// Handle converted output larger than the configured limit.
fn handle_converted_too_large(state: &mut ScanState<'_>, relative: &str, size: u64) -> Result<()> {
    if state.options.conversion.require_markitdown {
        Err(CtxclipError::Conversion(format!(
            "{relative}: converted output exceeded {}",
            size::format_bytes(state.options.conversion.converted_max_size)
        )))
    } else {
        skip_file(&mut state.result.stats);
        state.result.stats.skipped_converted_too_large += 1;
        push_dry_run(
            state,
            relative,
            size,
            DryRunAction::SkippedConvertedTooLarge,
        );
        Ok(())
    }
}

fn skip_too_large(state: &mut ScanState<'_>, relative: &str, size: u64) {
    skip_file(&mut state.result.stats);
    state.result.stats.skipped_too_large += 1;
    push_dry_run(state, relative, size, DryRunAction::SkippedTooLarge);
}

fn skip_document(state: &mut ScanState<'_>, relative: &str, size: u64, action: DryRunAction) {
    skip_file(&mut state.result.stats);
    state.result.stats.skipped_documents += 1;
    push_dry_run(state, relative, size, action);
}

fn skip_conversion_unavailable(state: &mut ScanState<'_>, relative: &str, size: u64) {
    skip_file(&mut state.result.stats);
    state.result.stats.skipped_conversion_unavailable += 1;

    push_dry_run(
        state,
        relative,
        size,
        DryRunAction::SkippedConversionUnavailable,
    );
}

fn skip_conversion_failed(state: &mut ScanState<'_>, relative: &str, size: u64, reason: String) {
    skip_file(&mut state.result.stats);
    state.result.stats.skipped_conversion_failed += 1;

    push_dry_run(
        state,
        relative,
        size,
        DryRunAction::SkippedConversionFailed(reason),
    );
}

/// Add a dry-run entry only when running in dry-run mode.
fn push_dry_run(state: &mut ScanState<'_>, relative: &str, size: u64, action: DryRunAction) {
    if state.options.load_contents {
        return;
    }

    state.result.dry_run_entries.push(DryRunEntry {
        relative_path: relative.to_string(),
        size,
        action,
    });
}

/// Return whether an extension is eligible for document conversion.
fn is_document_candidate(extension: Option<&str>, options: &ScanOptions) -> bool {
    extension
        .map(|extension| {
            options
                .conversion
                .document_extensions
                .iter()
                .any(|candidate| candidate == extension)
        })
        .unwrap_or(false)
}

fn is_excluded_by_ctxclip(relative: &str, options: &ScanOptions) -> bool {
    glob::matches_any(&options.exclude, relative)
}

fn skip_file(stats: &mut ScanStats) {
    stats.skipped_files += 1;
}

/// Result of the cheap text probe.
enum TextProbe {
    Text,
    Binary,
    InvalidUtf8,
}

/// Inspect a small prefix to decide whether a file is likely text.
///
/// Rules:
///
/// - NUL bytes are treated as a binary signal;
/// - valid UTF-8 prefix means "probably text";
/// - invalid UTF-8 means skip, except when the probe might have ended in the
///   middle of a multi-byte character.
///
/// The final `read_to_string` remains the authority when full contents are
/// actually loaded.
fn inspect_text_prefix(path: &Path, size: u64) -> std::io::Result<TextProbe> {
    let mut file = File::open(path)?;

    let capacity = usize::try_from(size)
        .map(|size| TEXT_PROBE_LIMIT.min(size))
        .unwrap_or(TEXT_PROBE_LIMIT);

    let mut buffer = Vec::with_capacity(capacity);
    let mut limited = file.by_ref().take(TEXT_PROBE_LIMIT as u64);

    limited.read_to_end(&mut buffer)?;

    if buffer.contains(&0) {
        return Ok(TextProbe::Binary);
    }

    match str::from_utf8(&buffer) {
        Ok(_) => Ok(TextProbe::Text),
        Err(error) if error.error_len().is_none() && size > buffer.len() as u64 => {
            Ok(TextProbe::Text)
        }
        Err(_) => Ok(TextProbe::InvalidUtf8),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::ConversionResult;
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[derive(Clone)]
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

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new() -> Self {
            let id = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();

            let path = std::env::temp_dir().join(format!("ctxclip-test-{id}"));
            fs::create_dir_all(&path).unwrap();

            Self { path }
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.path.join(relative);

            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }

            let mut file = File::create(path).unwrap();
            file.write_all(bytes).unwrap();
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn base_options(load_contents: bool) -> ScanOptions {
        ScanOptions {
            extensions: None,
            include: Vec::new(),
            exclude: Vec::new(),
            respect_gitignore: true,
            max_file_size: 1024 * 1024,
            load_contents,
            conversion: ConversionOptions::default(),
        }
    }

    #[test]
    fn skips_documents_when_conversion_is_disabled() {
        let dir = TestDir::new();
        dir.write("docs/spec.pdf", b"%PDF fake");

        let options = base_options(false);
        let converter = FakeConverter {
            available: false,
            result: Ok(String::new()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        assert!(result.files.is_empty());
        assert_eq!(result.stats.skipped_documents, 1);
        assert_eq!(
            result.dry_run_entries[0].action,
            DryRunAction::SkippedDocumentDisabled
        );
    }

    #[test]
    fn skips_documents_when_markitdown_is_unavailable() {
        let dir = TestDir::new();
        dir.write("docs/spec.pdf", b"%PDF fake");

        let mut options = base_options(false);
        options.conversion.markitdown = true;

        let converter = FakeConverter {
            available: false,
            result: Ok(String::new()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        assert_eq!(result.stats.skipped_conversion_unavailable, 1);
        assert_eq!(
            result.dry_run_entries[0].action,
            DryRunAction::SkippedConversionUnavailable
        );
    }

    #[test]
    fn converts_documents_when_markitdown_is_available() {
        let dir = TestDir::new();
        dir.write("docs/spec.pdf", b"%PDF fake");

        let mut options = base_options(true);
        options.conversion.markitdown = true;

        let converter = FakeConverter {
            available: true,
            result: Ok("# Spec".to_string()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        assert_eq!(result.stats.converted_files, 1);
        assert_eq!(result.files[0].source, FileSource::ConvertedMarkdown);
        assert_eq!(result.files[0].content, "# Spec");
    }

    #[test]
    fn enforces_converted_output_limit_even_for_fake_converters() {
        let dir = TestDir::new();
        dir.write("docs/spec.pdf", b"%PDF fake");

        let mut options = base_options(true);
        options.conversion.markitdown = true;
        options.conversion.converted_max_size = 4;

        let converter = FakeConverter {
            available: true,
            result: Ok("too large".to_string()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        assert!(result.files.is_empty());
        assert_eq!(result.stats.skipped_converted_too_large, 1);
    }

    #[test]
    fn selected_text_like_documents_are_read_directly_when_conversion_is_disabled() {
        let dir = TestDir::new();
        dir.write("data/info.json", br#"{"ok":true}"#);

        let options = base_options(true);
        let converter = FakeConverter {
            available: false,
            result: Ok(String::new()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].source, FileSource::Text);
    }

    #[test]
    fn respects_nested_gitignore_and_negation_rules() {
        let dir = TestDir::new();

        dir.write(".gitignore", b"*.log\n!keep.log\nignored_dir/\n");
        dir.write("src/.gitignore", b"generated.rs\n!important/generated.rs\n");
        dir.write("drop.log", b"ignore me");
        dir.write("keep.log", b"keep me");
        dir.write("ignored_dir/file.rs", b"fn ignored() {}");
        dir.write("src/generated.rs", b"fn generated() {}");
        dir.write("src/important/generated.rs", b"fn important() {}");
        dir.write("src/main.rs", b"fn main() {}");

        let mut options = base_options(false);
        options.extensions = Some(extension_set(&["log", "rs"]));

        let converter = FakeConverter {
            available: false,
            result: Ok(String::new()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        let paths: Vec<_> = result
            .files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();

        assert_eq!(
            paths,
            vec!["keep.log", "src/important/generated.rs", "src/main.rs"]
        );
    }

    #[test]
    fn can_disable_gitignore_rules() {
        let dir = TestDir::new();

        dir.write(".gitignore", b"*.log\nignored_dir/\n");
        dir.write("drop.log", b"include me when gitignore is off");
        dir.write("ignored_dir/file.rs", b"fn included() {}");

        let mut options = base_options(false);
        options.respect_gitignore = false;
        options.extensions = Some(extension_set(&["log", "rs"]));

        let converter = FakeConverter {
            available: false,
            result: Ok(String::new()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        let paths: Vec<_> = result
            .files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();

        assert_eq!(paths, vec!["drop.log", "ignored_dir/file.rs"]);
    }

    #[test]
    fn respects_git_info_exclude() {
        let dir = TestDir::new();

        dir.write(".git/info/exclude", b"local-only.txt\n");
        dir.write("local-only.txt", b"machine local");
        dir.write("shared.txt", b"shared");

        let mut options = base_options(false);
        options.extensions = Some(extension_set(&["txt"]));

        let converter = FakeConverter {
            available: false,
            result: Ok(String::new()),
        };

        let result = scan(&dir.path, &options, &converter).unwrap();

        let paths: Vec<_> = result
            .files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();

        assert_eq!(paths, vec!["shared.txt"]);
    }

    fn extension_set(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|value| value.to_string()).collect()
    }
}
