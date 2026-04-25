//! `.ctxclip` configuration parsing.
//!
//! ctxclip deliberately uses a tiny INI-like config format instead of TOML.
//! The project is a small CLI utility, and the config needs only a handful of
//! simple `key = value` entries. Avoiding a full parser keeps the dependency
//! surface small and makes the accepted grammar very easy to explain.
//!
//! Supported syntax:
//!
//! ```ini
//! extensions = rs, md, toml
//! include = README.md
//! include = src/**/*.rs
//! exclude = target/**
//! tree = true
//! ```
//!
//! Design choices:
//!
//! - blank lines are ignored;
//! - comments are recognized only when the trimmed line starts with `#`;
//! - each non-empty line must be `key = value`;
//! - `include` and `exclude` are repeatable;
//! - unknown keys produce warnings instead of hard failures.
//!
//! Unknown keys are intentionally non-fatal. This makes config files more
//! forward-compatible: if one teammate upgrades ctxclip and adds a new option,
//! older binaries can still use the rest of the file while surfacing a warning.

use std::fs;
use std::path::Path;

use crate::error::{CtxclipError, Result};
use crate::filters::parse_extensions;
use crate::formatter::OutputFormat;
use crate::size::parse_size;

/// Raw settings loaded from `.ctxclip`.
///
/// Most fields are optional because absence is meaningful during merge. For
/// example, `respect_gitignore = false` is different from omitting the key:
///
/// - omitted: let CLI/defaults decide;
/// - explicit false: config is expressing a real preference.
///
/// Repeated list-like keys such as `include` and `exclude` are plain vectors
/// because an empty vector naturally means "no rules configured".
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub extensions: Option<Vec<String>>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_file_size: Option<u64>,
    pub format: Option<OutputFormat>,
    pub tree: Option<bool>,
    pub tokens: Option<bool>,
    pub summary: Option<bool>,
    pub respect_gitignore: Option<bool>,
    pub default_excludes: Option<bool>,
    pub markitdown: Option<bool>,
    pub require_markitdown: Option<bool>,
    pub markitdown_bin: Option<String>,
    pub document_extensions: Option<Vec<String>>,
    pub converted_max_size: Option<u64>,
    pub skip_documents: Option<bool>,

    /// Non-fatal config issues collected while parsing.
    ///
    /// At the moment this is mostly used for unknown keys. The parser keeps
    /// going so valid settings still apply, and `main` can print warnings once
    /// the final settings are assembled.
    pub warnings: Vec<String>,
}

/// Load `.ctxclip` from `root` if it exists.
///
/// Missing config is not an error. The caller can pass the returned `None` into
/// the merge layer, where built-in defaults will fill the gaps.
pub fn load_config(root: &Path) -> Result<Option<Config>> {
    let path = root.join(".ctxclip");

    if !path.exists() {
        return Ok(None);
    }

    let contents = fs::read_to_string(&path)
        .map_err(|source| CtxclipError::io(format!("cannot read {}", path.display()), source))?;

    parse_config(&contents, &path.display().to_string()).map(Some)
}

/// Parse `.ctxclip` contents.
///
/// `source` is only used for diagnostics. Passing the path instead of hardcoding
/// `.ctxclip` makes tests clearer and keeps error messages useful if this parser
/// is ever reused for generated/example configs.
pub fn parse_config(contents: &str, source: &str) -> Result<Config> {
    let mut config = Config::default();

    for (index, raw_line) in contents.lines().enumerate() {
        let line_number = index + 1;

        let Some(entry) = parse_line(raw_line, source, line_number)? else {
            continue;
        };

        apply_entry(&mut config, source, line_number, entry.key, entry.value)?;
    }

    Ok(config)
}

/// A parsed `key = value` line before semantic validation.
struct ConfigEntry<'a> {
    key: &'a str,
    value: &'a str,
}

/// Parse a single physical line from `.ctxclip`.
///
/// Comments are intentionally recognized only at the beginning of a trimmed
/// line. Inline comments are not supported because they create ambiguity for
/// glob patterns and paths that may legitimately contain `#`.
fn parse_line<'a>(
    raw_line: &'a str,
    source: &str,
    line_number: usize,
) -> Result<Option<ConfigEntry<'a>>> {
    let line = raw_line.trim();

    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }

    let Some((raw_key, raw_value)) = line.split_once('=') else {
        return Err(config_error(
            source,
            line_number,
            "expected `key = value`".to_string(),
        ));
    };

    let key = raw_key.trim();
    let value = raw_value.trim();

    if key.is_empty() {
        return Err(config_error(
            source,
            line_number,
            "config key cannot be empty".to_string(),
        ));
    }

    Ok(Some(ConfigEntry { key, value }))
}

/// Apply one parsed config entry to the accumulating [`Config`].
///
/// This function is the only place where config keys are mapped to fields. That
/// makes adding a new `.ctxclip` key straightforward:
///
/// 1. add a field to [`Config`];
/// 2. add a match arm here;
/// 3. add merge behavior in `cli.rs`;
/// 4. add tests and README docs.
fn apply_entry(
    config: &mut Config,
    source: &str,
    line_number: usize,
    key: &str,
    value: &str,
) -> Result<()> {
    match key {
        "extensions" => {
            config.extensions = Some(parse_extension_list(source, line_number, key, value)?);
        }

        // `include` and `exclude` are repeatable because glob lists are much
        // easier to review one per line than packed into one comma-separated
        // value. Order is preserved even though matching does not currently
        // depend on it; preserving user intent is useful for dry-run output and
        // future diagnostics.
        "include" => config
            .include
            .push(require_value(source, line_number, key, value)?),
        "exclude" => config
            .exclude
            .push(require_value(source, line_number, key, value)?),

        "max_file_size" => {
            config.max_file_size = Some(parse_size_value(source, line_number, key, value)?);
        }
        "format" => {
            config.format = Some(parse_format(source, line_number, value)?);
        }

        "tree" => config.tree = Some(parse_bool_value(source, line_number, key, value)?),
        "tokens" => config.tokens = Some(parse_bool_value(source, line_number, key, value)?),
        "summary" => config.summary = Some(parse_bool_value(source, line_number, key, value)?),
        "respect_gitignore" => {
            config.respect_gitignore = Some(parse_bool_value(source, line_number, key, value)?);
        }
        "default_excludes" => {
            config.default_excludes = Some(parse_bool_value(source, line_number, key, value)?);
        }

        // Document conversion options. These mirror the CLI flags but remain
        // optional here so the merge layer can apply CLI > config > default.
        "markitdown" => {
            config.markitdown = Some(parse_bool_value(source, line_number, key, value)?);
        }
        "require_markitdown" => {
            config.require_markitdown = Some(parse_bool_value(source, line_number, key, value)?);
        }
        "markitdown_bin" => {
            config.markitdown_bin = Some(require_value(source, line_number, key, value)?);
        }
        "document_extensions" => {
            config.document_extensions =
                Some(parse_extension_list(source, line_number, key, value)?);
        }
        "converted_max_size" => {
            config.converted_max_size = Some(parse_size_value(source, line_number, key, value)?);
        }
        "skip_documents" => {
            config.skip_documents = Some(parse_bool_value(source, line_number, key, value)?);
        }

        unknown => {
            warn_unknown_key(config, source, line_number, unknown);
        }
    }

    Ok(())
}

/// Require a non-empty raw string value.
fn require_value(source: &str, line_number: usize, key: &str, value: &str) -> Result<String> {
    if value.is_empty() {
        Err(config_error(
            source,
            line_number,
            format!("`{key}` requires a value"),
        ))
    } else {
        Ok(value.to_string())
    }
}

/// Parse a comma-separated extension list.
///
/// This is used both for normal source extensions and document extensions.
/// `parse_extensions` owns normalization rules such as trimming dots and sorting.
fn parse_extension_list(
    source: &str,
    line_number: usize,
    key: &str,
    value: &str,
) -> Result<Vec<String>> {
    parse_extensions(value)
        .map_err(|message| config_error(source, line_number, format!("invalid {key}: {message}")))
}

/// Parse a size value such as `1024`, `256kb`, or `2mb`.
fn parse_size_value(source: &str, line_number: usize, key: &str, value: &str) -> Result<u64> {
    parse_size(value)
        .map_err(|message| config_error(source, line_number, format!("invalid {key}: {message}")))
}

/// Parse an output format value.
fn parse_format(source: &str, line_number: usize, value: &str) -> Result<OutputFormat> {
    OutputFormat::parse(value).map_err(|message| config_error(source, line_number, message))
}

/// Parse a strict boolean.
///
/// Only `true` and `false` are accepted. Values such as `yes`, `no`, `1`, and
/// `0` are intentionally rejected to keep the config format obvious and
/// consistent with the README examples.
fn parse_bool_value(source: &str, line_number: usize, key: &str, value: &str) -> Result<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(config_error(
            source,
            line_number,
            format!("`{key}` must be true or false"),
        )),
    }
}

/// Record a non-fatal unknown-key warning.
fn warn_unknown_key(config: &mut Config, source: &str, line_number: usize, key: &str) {
    config.warnings.push(format!(
        "{source}:{line_number}: unknown config key `{key}` ignored"
    ));
}

/// Build a config parser error with consistent source/line information.
fn config_error(source: &str, line_number: usize, message: String) -> CtxclipError {
    CtxclipError::Config {
        path: source.to_string(),
        line: line_number,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::converter::{DEFAULT_CONVERTED_MAX_SIZE, DEFAULT_MARKITDOWN_BIN};

    #[test]
    fn parses_config_file() {
        let config = parse_config(
            r#"
# ctxclip
extensions = rs, toml, md
include = README.md
include = src/**/*.rs
exclude = target/**
max_file_size = 256kb
format = plain
tree = true
tokens = false
summary = true
respect_gitignore = false
default_excludes = true
markitdown = true
require_markitdown = false
markitdown_bin = markitdown
document_extensions = pdf, docx, pptx, xlsx, html, csv
converted_max_size = 2mb
skip_documents = false
"#,
            ".ctxclip",
        )
        .unwrap();

        assert_eq!(
            config.extensions.unwrap(),
            vec!["md".to_string(), "rs".to_string(), "toml".to_string()]
        );
        assert_eq!(config.include, vec!["README.md", "src/**/*.rs"]);
        assert_eq!(config.exclude, vec!["target/**"]);
        assert_eq!(config.max_file_size, Some(256 * 1024));
        assert_eq!(config.format, Some(OutputFormat::Plain));
        assert_eq!(config.tree, Some(true));
        assert_eq!(config.tokens, Some(false));
        assert_eq!(config.summary, Some(true));
        assert_eq!(config.respect_gitignore, Some(false));
        assert_eq!(config.default_excludes, Some(true));
        assert_eq!(config.markitdown, Some(true));
        assert_eq!(config.require_markitdown, Some(false));
        assert_eq!(
            config.markitdown_bin.as_deref(),
            Some(DEFAULT_MARKITDOWN_BIN)
        );
        assert_eq!(
            config.document_extensions.unwrap(),
            vec![
                "csv".to_string(),
                "docx".to_string(),
                "html".to_string(),
                "pdf".to_string(),
                "pptx".to_string(),
                "xlsx".to_string(),
            ]
        );
        assert_eq!(config.converted_max_size, Some(DEFAULT_CONVERTED_MAX_SIZE));
        assert_eq!(config.skip_documents, Some(false));
    }

    #[test]
    fn ignores_blank_lines_and_full_line_comments() {
        let config = parse_config(
            r#"

# comment
include = README.md

"#,
            ".ctxclip",
        )
        .unwrap();

        assert_eq!(config.include, vec!["README.md"]);
    }

    #[test]
    fn keeps_hash_characters_inside_values() {
        let config = parse_config("include = docs/#draft.md\n", ".ctxclip").unwrap();
        assert_eq!(config.include, vec!["docs/#draft.md"]);
    }

    #[test]
    fn warns_on_unknown_keys() {
        let config = parse_config("mystery = yes\n", ".ctxclip").unwrap();

        assert_eq!(config.warnings.len(), 1);
        assert!(config.warnings[0].contains("unknown config key `mystery`"));
    }

    #[test]
    fn reports_invalid_config_with_line_number() {
        let error = parse_config("tree maybe\n", ".ctxclip").unwrap_err();
        assert!(error.to_string().contains(".ctxclip:1"));
    }

    #[test]
    fn rejects_empty_keys() {
        let error = parse_config(" = value\n", ".ctxclip").unwrap_err();
        assert!(error.to_string().contains("config key cannot be empty"));
    }

    #[test]
    fn rejects_empty_required_values() {
        let error = parse_config("include = \n", ".ctxclip").unwrap_err();
        assert!(error.to_string().contains("`include` requires a value"));
    }

    #[test]
    fn rejects_non_boolean_values() {
        let error = parse_config("tree = yes\n", ".ctxclip").unwrap_err();
        assert!(error.to_string().contains("`tree` must be true or false"));
    }
}
