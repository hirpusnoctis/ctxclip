//! Path normalization helpers.
//!
//! ctxclip prints paths inside generated context blocks. Those paths should be
//! stable, readable, and independent from the operating system that produced
//! them.
//!
//! This module intentionally normalizes display/matching paths to a small,
//! predictable convention:
//!
//! - use `/` as the separator;
//! - remove redundant `./` prefixes;
//! - collapse repeated slashes;
//! - keep paths relative to the selected root whenever possible.
//!
//! These helpers are not meant to canonicalize filesystem paths or resolve
//! symlinks. They are for deterministic display and pattern matching.

use std::path::{Component, Path};

/// Normalize a user/path-like string into ctxclip's internal path style.
///
/// This function is used mostly for pattern matching and display labels, where
/// a lightweight string normalization is enough.
///
/// Examples:
///
/// - `./src\\main.rs` becomes `src/main.rs`;
/// - `src//main.rs` becomes `src/main.rs`;
/// - an empty or whitespace-only string becomes `.`.
pub fn normalize_path_string(input: &str) -> String {
    let normalized = input.trim().replace('\\', "/");
    let normalized = strip_current_dir_prefixes(normalized);
    let normalized = collapse_slashes(&normalized);

    if normalized.is_empty() {
        ".".to_string()
    } else {
        normalized
    }
}

/// Normalize a relative [`Path`] into a stable display string.
///
/// Unlike [`normalize_path_string`], this function works from platform path
/// components instead of raw string operations. That makes it a better fit for
/// paths produced by filesystem traversal.
///
/// Absolute path prefixes and root components are ignored because output paths
/// should be relative to the selected scan root.
pub fn normalize_relative_path(path: &Path) -> String {
    let mut parts = Vec::new();

    for component in path.components() {
        match component {
            Component::CurDir => {
                // `.` adds no information to display paths.
            }
            Component::ParentDir => {
                // Preserve `..` instead of resolving it. These helpers are for
                // stable display, not canonicalization.
                parts.push("..".to_string());
            }
            Component::Normal(part) => {
                // `to_string_lossy` keeps the formatter resilient to unusual
                // filenames. A path that cannot be represented perfectly as
                // UTF-8 is still shown in a deterministic, non-panicking way.
                parts.push(part.to_string_lossy().replace('\\', "/"));
            }
            Component::RootDir | Component::Prefix(_) => {
                // The scanner should pass relative paths, but ignoring absolute
                // components makes this helper defensive and keeps output rooted
                // in the ctxclip project context.
            }
        }
    }

    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

/// Build the root label shown in formatted output.
///
/// This is intentionally based on the user's input, not the canonicalized path.
/// If the user runs `ctxclip ./backend`, the context should say `Root: backend`
/// or `Root: ./backend`-normalized, rather than a long absolute path.
///
/// When no root was provided, `.` is the most compact and least surprising
/// label.
pub fn display_root_label(input: Option<&str>) -> String {
    match input {
        None => ".".to_string(),
        Some(raw) => normalize_root_label(raw),
    }
}

/// Remove repeated leading `./` prefixes.
fn strip_current_dir_prefixes(mut value: String) -> String {
    while value.starts_with("./") {
        value = value[2..].to_string();
    }

    value
}

/// Collapse repeated `/` characters into a single `/`.
fn collapse_slashes(value: &str) -> String {
    let mut collapsed = String::with_capacity(value.len());
    let mut previous_was_slash = false;

    for ch in value.chars() {
        if ch == '/' {
            if !previous_was_slash {
                collapsed.push(ch);
            }

            previous_was_slash = true;
        } else {
            collapsed.push(ch);
            previous_was_slash = false;
        }
    }

    collapsed
}

/// Normalize a user-supplied root label for display.
fn normalize_root_label(raw: &str) -> String {
    let mut label = normalize_path_string(raw);

    while label.len() > 1 && label.ends_with('/') {
        label.pop();
    }

    if label == "." {
        ".".to_string()
    } else {
        label
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn normalizes_separators_and_current_dir() {
        assert_eq!(normalize_path_string("./src\\main.rs"), "src/main.rs");
        assert_eq!(normalize_path_string("src//main.rs"), "src/main.rs");
    }

    #[test]
    fn normalizes_empty_strings_to_current_dir() {
        assert_eq!(normalize_path_string(""), ".");
        assert_eq!(normalize_path_string("   "), ".");
    }

    #[test]
    fn strips_repeated_current_dir_prefixes() {
        assert_eq!(normalize_path_string("././src/main.rs"), "src/main.rs");
    }

    #[test]
    fn normalizes_relative_paths() {
        let path = PathBuf::from("src").join("main.rs");

        assert_eq!(normalize_relative_path(&path), "src/main.rs");
    }

    #[test]
    fn preserves_parent_dir_components() {
        let path = PathBuf::from("..").join("shared").join("lib.rs");

        assert_eq!(normalize_relative_path(&path), "../shared/lib.rs");
    }

    #[test]
    fn displays_default_root_as_current_dir() {
        assert_eq!(display_root_label(None), ".");
    }

    #[test]
    fn displays_user_root_without_trailing_slash() {
        assert_eq!(display_root_label(Some("./backend/")), "backend");
        assert_eq!(display_root_label(Some("packages//api/")), "packages/api");
    }
}
