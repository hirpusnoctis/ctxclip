//! Small glob matcher for ctxclip include/exclude rules.
//!
//! This module implements the tiny pattern language used by `--include`,
//! `--exclude`, and `.ctxclip` rules. It is deliberately smaller than
//! `.gitignore`, shell globs, or regexes.
//!
//! Supported features:
//!
//! - exact relative paths: `README.md`
//! - basename wildcards: `*.lock`
//! - segment wildcards: `src/*.rs`
//! - recursive path wildcards: `src/**/*.rs`
//! - single-character wildcards: `file?.rs`
//! - directory-like patterns ending in `/`: `target/`
//!
//! Not supported:
//!
//! - character classes like `[abc]`;
//! - brace expansion like `{rs,ts}`;
//! - negation with `!`;
//! - escaping rules;
//! - full `.gitignore` semantics.
//!
//! Git ignore behavior is handled separately by the `ignore` crate. This module
//! is only for ctxclip's lightweight explicit include/exclude rules.

use std::collections::HashMap;

use crate::pathutil::normalize_path_string;

/// Return whether `path` matches `pattern`.
///
/// Both values are normalized before matching:
///
/// - backslashes become `/`;
/// - leading `./` is removed;
/// - duplicate slashes are collapsed;
/// - leading slashes are removed so patterns remain relative to the scan root.
///
/// Important bare-pattern rule:
///
/// - `README.md` matches only `README.md`;
/// - `*.md` matches a basename anywhere, such as `docs/intro.md`.
///
/// That mirrors the behavior users usually expect from ignore-style patterns
/// without making exact filenames unexpectedly recursive.
pub fn matches(pattern: &str, path: &str) -> bool {
    let pattern = normalize_pattern(pattern);
    let path = normalize_candidate(path);

    if is_root_pattern(&pattern) {
        return path == ".";
    }

    if is_bare_pattern(&pattern) {
        return matches_bare_pattern(&pattern, &path);
    }

    matches_path_pattern(&pattern, &path)
}

/// Return whether any pattern in `patterns` matches `path`.
pub fn matches_any(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|pattern| matches(pattern, path))
}

/// Normalize a user-supplied pattern.
///
/// Directory-like patterns ending in `/` are expanded to recursive patterns.
/// For example:
///
/// - `target/` becomes `target/**`;
/// - `packages/api/` becomes `packages/api/**`.
fn normalize_pattern(pattern: &str) -> String {
    let raw = pattern.trim();
    let had_trailing_slash = raw.ends_with('/') || raw.ends_with('\\');

    let mut normalized = normalize_path_string(raw);
    normalized = strip_leading_slashes(normalized);

    if had_trailing_slash {
        normalize_directory_pattern(normalized)
    } else {
        normalized
    }
}

/// Normalize a candidate path before matching.
fn normalize_candidate(path: &str) -> String {
    let normalized = normalize_path_string(path);
    let normalized = strip_leading_slashes(normalized);

    strip_trailing_slashes(normalized)
}

/// Remove leading slashes so matching is always relative to the selected root.
fn strip_leading_slashes(mut value: String) -> String {
    while value.starts_with('/') {
        value = value[1..].to_string();
    }

    value
}

/// Remove trailing slashes, except for the special root-ish value.
fn strip_trailing_slashes(mut value: String) -> String {
    while value.len() > 1 && value.ends_with('/') {
        value.pop();
    }

    value
}

/// Convert a directory pattern into a recursive subtree pattern.
fn normalize_directory_pattern(mut pattern: String) -> String {
    while pattern.ends_with('/') {
        pattern.pop();
    }

    if pattern.is_empty() {
        "**".to_string()
    } else {
        format!("{pattern}/**")
    }
}

/// Return whether a normalized pattern represents the scan root.
fn is_root_pattern(pattern: &str) -> bool {
    pattern == "." || pattern.is_empty()
}

/// Return whether a pattern has no path separators.
///
/// Bare patterns need special handling because wildcard and non-wildcard forms
/// intentionally behave differently.
fn is_bare_pattern(pattern: &str) -> bool {
    !pattern.contains('/')
}

/// Match a pattern that has no `/`.
///
/// Exact bare patterns stay exact:
///
/// - `README.md` does not match `docs/README.md`.
///
/// Wildcard bare patterns match the basename anywhere:
///
/// - `*.lock` matches `Cargo.lock`;
/// - `*.lock` also matches `crates/api/Cargo.lock`.
fn matches_bare_pattern(pattern: &str, path: &str) -> bool {
    if has_wildcards(pattern) {
        let basename = path.rsplit('/').next().unwrap_or(path);
        segment_matches(pattern, basename)
    } else {
        pattern == path
    }
}

/// Match a slash-containing pattern against a normalized path.
fn matches_path_pattern(pattern: &str, path: &str) -> bool {
    let pattern_segments = split_path(pattern);
    let path_segments = split_path(path);

    let mut memo = HashMap::new();

    matches_segments(&pattern_segments, 0, &path_segments, 0, &mut memo)
}

/// Split a normalized path into non-empty path segments.
fn split_path(value: &str) -> Vec<&str> {
    value.split('/').filter(|part| !part.is_empty()).collect()
}

/// Recursive segment matcher with memoization.
///
/// `**` is the only token that can consume multiple path segments. It has two
/// choices at every position:
///
/// 1. consume zero segments and move to the next pattern segment;
/// 2. consume one path segment and stay on the same pattern segment.
///
/// Without memoization, patterns with multiple `**` segments can create a large
/// amount of repeated work. The `(pattern_index, path_index)` cache keeps the
/// runtime predictable for real-world include/exclude lists.
fn matches_segments<'a>(
    pattern: &[&'a str],
    pattern_index: usize,
    path: &[&'a str],
    path_index: usize,
    memo: &mut HashMap<(usize, usize), bool>,
) -> bool {
    if let Some(result) = memo.get(&(pattern_index, path_index)) {
        return *result;
    }

    let result = match pattern.get(pattern_index) {
        None => path_index == path.len(),
        Some(&"**") => matches_double_star(pattern, pattern_index, path, path_index, memo),
        Some(segment_pattern) => {
            path_index < path.len()
                && segment_matches(segment_pattern, path[path_index])
                && matches_segments(pattern, pattern_index + 1, path, path_index + 1, memo)
        }
    };

    memo.insert((pattern_index, path_index), result);
    result
}

/// Match a recursive `**` segment.
fn matches_double_star<'a>(
    pattern: &[&'a str],
    pattern_index: usize,
    path: &[&'a str],
    path_index: usize,
    memo: &mut HashMap<(usize, usize), bool>,
) -> bool {
    let consume_zero_segments =
        matches_segments(pattern, pattern_index + 1, path, path_index, memo);

    let consume_one_segment = path_index < path.len()
        && matches_segments(pattern, pattern_index, path, path_index + 1, memo);

    consume_zero_segments || consume_one_segment
}

/// Match one path segment against a small wildcard pattern.
///
/// Supported segment wildcards:
///
/// - `*` matches zero or more characters inside the segment;
/// - `?` matches exactly one character inside the segment.
///
/// This function never sees `/`, so `*` cannot cross directories. Recursive
/// directory matching is handled only by `**` in [`matches_segments`].
fn segment_matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();

    let mut table = MatchTable::new(pattern.len(), text.len());
    table.set(0, 0, true);

    // A leading run of `*` can match an empty string.
    for pattern_index in 1..=pattern.len() {
        if pattern[pattern_index - 1] == '*' {
            let previous = table.get(pattern_index - 1, 0);
            table.set(pattern_index, 0, previous);
        }
    }

    for pattern_index in 1..=pattern.len() {
        for text_index in 1..=text.len() {
            let matched = match pattern[pattern_index - 1] {
                '*' => {
                    // `*` either consumes no character from `text`, or consumes
                    // one character and remains active for the next one.
                    table.get(pattern_index - 1, text_index)
                        || table.get(pattern_index, text_index - 1)
                }
                '?' => table.get(pattern_index - 1, text_index - 1),
                ch => ch == text[text_index - 1] && table.get(pattern_index - 1, text_index - 1),
            };

            table.set(pattern_index, text_index, matched);
        }
    }

    table.get(pattern.len(), text.len())
}

/// Tiny row-major dynamic-programming table used by [`segment_matches`].
///
/// A `Vec<bool>` is enough here and avoids the visual noise of nested vectors.
/// The table dimensions are `(pattern_len + 1) * (text_len + 1)`.
struct MatchTable {
    width: usize,
    cells: Vec<bool>,
}

impl MatchTable {
    fn new(pattern_len: usize, text_len: usize) -> Self {
        let width = text_len + 1;
        let height = pattern_len + 1;

        Self {
            width,
            cells: vec![false; width * height],
        }
    }

    fn get(&self, pattern_index: usize, text_index: usize) -> bool {
        self.cells[self.offset(pattern_index, text_index)]
    }

    fn set(&mut self, pattern_index: usize, text_index: usize, value: bool) {
        let offset = self.offset(pattern_index, text_index);
        self.cells[offset] = value;
    }

    fn offset(&self, pattern_index: usize, text_index: usize) -> usize {
        pattern_index * self.width + text_index
    }
}

/// Return whether a segment pattern contains wildcard characters.
fn has_wildcards(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_paths() {
        assert!(matches("README.md", "README.md"));
        assert!(!matches("README.md", "README.txt"));
        assert!(!matches("README.md", "docs/README.md"));
    }

    #[test]
    fn matches_single_segment_wildcards() {
        assert!(matches("*.lock", "Cargo.lock"));
        assert!(matches("*.lock", "nested/Cargo.lock"));
        assert!(matches("file?.rs", "file1.rs"));
        assert!(!matches("file?.rs", "file10.rs"));
    }

    #[test]
    fn matches_double_star_paths() {
        assert!(matches("src/**/*.rs", "src/main.rs"));
        assert!(matches("src/**/*.rs", "src/bin/tool/main.rs"));
        assert!(matches("**/*.md", "README.md"));
        assert!(matches("**/*.md", "docs/guide/intro.md"));
    }

    #[test]
    fn matches_directory_like_patterns() {
        assert!(matches("target/", "target"));
        assert!(matches("target/", "target/debug/app"));
        assert!(matches("node_modules/**", "node_modules"));
        assert!(matches("node_modules/**", "node_modules/pkg/index.js"));
    }

    #[test]
    fn does_not_cross_segments_with_single_star() {
        assert!(!matches("src/*.rs", "src/bin/main.rs"));
        assert!(matches("src/*.rs", "src/lib.rs"));
    }

    #[test]
    fn normalizes_windows_separators() {
        assert!(matches("src/**/*.rs", r"src\bin\main.rs"));
        assert!(matches(r"src\*.rs", "src/lib.rs"));
    }

    #[test]
    fn strips_leading_current_directory() {
        assert!(matches("./src/*.rs", "src/lib.rs"));
        assert!(matches("src/*.rs", "./src/lib.rs"));
    }

    #[test]
    fn treats_bare_exact_patterns_as_root_relative() {
        assert!(matches("Cargo.toml", "Cargo.toml"));
        assert!(!matches("Cargo.toml", "crates/app/Cargo.toml"));
    }

    #[test]
    fn treats_bare_wildcard_patterns_as_basename_matches() {
        assert!(matches("*.toml", "Cargo.toml"));
        assert!(matches("*.toml", "crates/app/Cargo.toml"));
    }
}
