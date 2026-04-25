//! Command-line parsing and runtime settings resolution.
//!
//! This module has one very specific job: translate "user intent" into a single
//! explicit [`Settings`] value that the rest of the application can consume
//! without caring where each option originally came from.
//!
//! There are three layers involved:
//!
//! 1. **Raw CLI arguments** parsed by `clap`.
//! 2. **Validated CLI options** with strings converted into domain types.
//! 3. **Final runtime settings** after merging CLI options, `.ctxclip`, and
//!    built-in defaults.
//!
//! Keeping those layers separate makes the rest of the pipeline simpler. The
//! scanner, formatter, converter, and output code should never need to know
//! about CLI precedence rules, config-file quirks, or typo aliases.

use std::path::PathBuf;

use clap::{ArgAction, Parser};

use crate::config::Config;
use crate::converter::ConversionOptions;
use crate::error::{CtxclipError, Result};
use crate::filters::{parse_extensions, DEFAULT_MAX_FILE_SIZE};
use crate::formatter::OutputFormat;
use crate::size::parse_size;

/// Raw command-line shape as understood by `clap`.
///
/// This struct intentionally keeps most values as strings. At this stage we are
/// only describing the CLI surface: flag names, help text, conflicts, aliases,
/// and whether an option can be repeated.
///
/// Semantic validation happens later in [`RawCliArgs::try_into_options`], where
/// values such as `rs,md,toml`, `256kb`, or `markdown` are converted into proper
/// ctxclip domain types.
#[derive(Parser, Debug)]
#[command(
    name = "ctxclip",
    version,
    about = "Copy curated project files into your clipboard as clean, AI-ready context.",
    long_about = "ctxclip collects curated project files, formats them as AI-ready context, and sends the result to your clipboard, stdout, or a file.",
    override_usage = "ctxclip [ROOT] [OPTIONS]",
    after_help = "Examples:\n  ctxclip\n  ctxclip ./backend --extensions rs,toml,md\n  ctxclip --dry-run\n  ctxclip --markitdown --extensions rs,md,pdf,docx\n  ctxclip --save context.md --summary --tokens",
    arg_required_else_help = false
)]
struct RawCliArgs {
    /// Optional project root. When omitted, `main` resolves this as `.`.
    #[arg(value_name = "ROOT", help = "Project root to scan")]
    root: Option<String>,

    /// Extension allow-list.
    ///
    /// The visible alias intentionally supports the common misspelling
    /// `--extentions`. It costs almost nothing and makes the tool friendlier
    /// during quick terminal usage.
    #[arg(
        long,
        visible_alias = "extentions",
        value_name = "LIST",
        help = "Include only extensions, e.g. rs,md,toml"
    )]
    extensions: Option<String>,

    /// Include globs are repeatable.
    ///
    /// They are later interpreted as an allow-list: if at least one include is
    /// present, a file must match one of them to be considered.
    #[arg(
        long,
        value_name = "PATTERN",
        action = ArgAction::Append,
        help = "Include only paths matching this glob-like pattern"
    )]
    include: Vec<String>,

    /// Exclude globs are repeatable and always additive.
    ///
    /// Excludes are treated as safety rules: CLI excludes are added on top of
    /// config excludes instead of replacing them.
    #[arg(
        long,
        value_name = "PATTERN",
        action = ArgAction::Append,
        help = "Exclude paths matching this glob-like pattern"
    )]
    exclude: Vec<String>,

    /// Print the generated context instead of writing to the clipboard.
    #[arg(long, conflicts_with = "save", help = "Print context to stdout")]
    stdout: bool,

    /// Show selected files without reading their full contents.
    ///
    /// This is useful for tuning `.ctxclip`, include/exclude rules, or extension
    /// filters before producing a large context block.
    #[arg(long, help = "Show selected files without reading full contents")]
    dry_run: bool,

    /// Save the generated context to a file.
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with = "stdout",
        help = "Write context to a file"
    )]
    save: Option<PathBuf>,

    /// Output formatter. Parsed later into [`OutputFormat`].
    #[arg(long, value_name = "markdown|xml|plain", help = "Output format")]
    format: Option<String>,

    /// Add a compact list of included files at the top of the context.
    #[arg(long, help = "Include a compact file list at the top")]
    tree: bool,

    /// Print operation statistics after the run.
    #[arg(long, help = "Print operation statistics")]
    summary: bool,

    /// Estimate token count using a cheap `chars / 4` approximation.
    #[arg(long, help = "Estimate tokens with chars / 4")]
    tokens: bool,

    /// Source file size limit. Parsed later by [`parse_size`].
    #[arg(long, value_name = "SIZE", help = "Skip source files larger than SIZE")]
    max_file_size: Option<String>,

    /// Disable automatic `.ctxclip` loading.
    #[arg(long, help = "Ignore .ctxclip")]
    no_config: bool,

    /// Disable ctxclip's built-in low-signal excludes.
    #[arg(long, help = "Disable built-in excludes")]
    no_default_excludes: bool,

    /// Explicitly enable Git ignore support.
    ///
    /// This conflicts with `--no-respect-gitignore`; the resulting pair is later
    /// normalized into `Option<bool>` so the merge layer can distinguish
    /// "unset" from "set to true/false".
    #[arg(
        long,
        conflicts_with = "no_respect_gitignore",
        help = "Respect .gitignore, .git/info/exclude, and global Git ignore rules"
    )]
    respect_gitignore: bool,

    /// Explicitly disable Git ignore support.
    #[arg(
        long,
        conflicts_with = "respect_gitignore",
        help = "Ignore Git ignore rules"
    )]
    no_respect_gitignore: bool,

    /// Enable MarkItDown document conversion.
    #[arg(
        long,
        conflicts_with = "no_markitdown",
        help = "Convert supported documents with MarkItDown"
    )]
    markitdown: bool,

    /// Disable MarkItDown document conversion.
    #[arg(
        long,
        conflicts_with = "markitdown",
        help = "Disable MarkItDown conversion"
    )]
    no_markitdown: bool,

    /// Fail the run if selected documents cannot be converted.
    #[arg(long, help = "Fail if selected documents cannot be converted")]
    require_markitdown: bool,

    /// Custom MarkItDown executable path or command name.
    #[arg(long, value_name = "PATH_OR_COMMAND", help = "MarkItDown executable")]
    markitdown_bin: Option<String>,

    /// Document extension allow-list for conversion.
    #[arg(
        long,
        value_name = "LIST",
        help = "Document extensions eligible for conversion"
    )]
    document_extensions: Option<String>,

    /// Maximum converted Markdown size per document.
    #[arg(
        long,
        value_name = "SIZE",
        help = "Maximum converted Markdown size per file"
    )]
    converted_max_size: Option<String>,

    /// Skip document-like files entirely.
    #[arg(long, help = "Skip document-like files entirely")]
    skip_documents: bool,

    /// Create a starter `.ctxclip` file and exit.
    #[arg(long, help = "Create a starter .ctxclip in ROOT")]
    init: bool,
}

/// Validated command-line options.
///
/// This is the normalized form of [`RawCliArgs`]. At this layer:
///
/// - comma-separated extension lists are already parsed and normalized;
/// - sizes are already converted to bytes;
/// - output format strings are already parsed;
/// - boolean flag pairs are represented as tri-state `Option<bool>` values.
///
/// `CliOptions` still does **not** represent final runtime behavior because
/// `.ctxclip` and defaults have not been merged yet.
#[derive(Clone, Debug, Default)]
pub struct CliOptions {
    pub root: Option<String>,
    pub extensions: Option<Vec<String>>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub stdout: bool,
    pub dry_run: bool,
    pub save: Option<PathBuf>,
    pub format: Option<OutputFormat>,
    pub tree: bool,
    pub summary: bool,
    pub tokens: bool,
    pub max_file_size: Option<u64>,
    pub no_config: bool,
    pub no_default_excludes: bool,
    pub respect_gitignore: Option<bool>,
    pub markitdown: Option<bool>,
    pub require_markitdown: bool,
    pub markitdown_bin: Option<String>,
    pub document_extensions: Option<Vec<String>>,
    pub converted_max_size: Option<u64>,
    pub skip_documents: bool,
    pub init: bool,
}

/// Where the generated context should be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    Clipboard,
    Stdout,
    File(PathBuf),
}

impl Destination {
    /// Human-readable destination label used by summaries.
    pub fn label(&self) -> String {
        match self {
            Destination::Clipboard => "clipboard".to_string(),
            Destination::Stdout => "stdout".to_string(),
            Destination::File(path) => format!("file: {}", path.display()),
        }
    }
}

/// Final runtime settings after CLI/config/default merge.
///
/// Past this point the rest of the program should not need to know where a
/// value came from. That keeps `main`, the scanner, and the converter focused
/// on doing work instead of re-implementing precedence rules.
///
/// The merge policy is intentionally centralized in this module. That makes it
/// much easier to reason about precedence when new options are added.
#[derive(Clone, Debug)]
pub struct Settings {
    pub root: PathBuf,
    pub root_label: String,
    pub extensions: Option<Vec<String>>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub default_excludes: bool,
    pub respect_gitignore: bool,
    pub max_file_size: u64,
    pub format: OutputFormat,
    pub tree: bool,
    pub summary: bool,
    pub tokens: bool,
    pub dry_run: bool,
    pub destination: Destination,
    pub conversion: ConversionOptions,
    pub warnings: Vec<String>,
}

/// Parse real process arguments.
///
/// `clap` already knows how to print polished help, version, and usage errors.
/// For the actual binary we let it own that UX and exit with the right code.
/// Tests use [`parse_args`] instead so they can inspect errors directly.
pub fn parse_env_args() -> Result<CliOptions> {
    RawCliArgs::try_parse()
        .unwrap_or_else(|error| error.exit())
        .try_into_options()
}

/// Parse an arbitrary argument list.
///
/// This helper exists only for tests. It prepends the binary name because
/// `clap::Parser::try_parse_from` expects argv-style input.
#[cfg(test)]
pub fn parse_args<I, T>(args: I) -> Result<CliOptions>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let argv = std::iter::once(std::ffi::OsString::from("ctxclip"))
        .chain(args.into_iter().map(Into::into));

    RawCliArgs::try_parse_from(argv)
        .map_err(|error| CtxclipError::Usage(error.to_string()))
        .and_then(RawCliArgs::try_into_options)
}

impl RawCliArgs {
    /// Convert raw clap values into validated ctxclip options.
    ///
    /// The guiding rule here is: keep `clap` responsible for syntax and this
    /// method responsible for ctxclip semantics. For example, `clap` tells us
    /// that `--max-file-size` has a value; `parse_size` decides whether `256kb`
    /// is meaningful for ctxclip.
    fn try_into_options(self) -> Result<CliOptions> {
        Ok(CliOptions {
            root: self.root,
            extensions: parse_optional_extensions("--extensions", self.extensions.as_deref())?,
            include: self.include,
            exclude: self.exclude,
            stdout: self.stdout,
            dry_run: self.dry_run,
            save: self.save,
            format: parse_optional_format(self.format.as_deref())?,
            tree: self.tree,
            summary: self.summary,
            tokens: self.tokens,
            max_file_size: parse_optional_size("--max-file-size", self.max_file_size.as_deref())?,
            no_config: self.no_config,
            no_default_excludes: self.no_default_excludes,
            respect_gitignore: bool_pair_to_option(
                self.respect_gitignore,
                self.no_respect_gitignore,
            ),
            markitdown: bool_pair_to_option(self.markitdown, self.no_markitdown),
            require_markitdown: self.require_markitdown,
            markitdown_bin: self.markitdown_bin,
            document_extensions: parse_optional_extensions(
                "--document-extensions",
                self.document_extensions.as_deref(),
            )?,
            converted_max_size: parse_optional_size(
                "--converted-max-size",
                self.converted_max_size.as_deref(),
            )?,
            skip_documents: self.skip_documents,
            init: self.init,
        })
    }
}

/// Merge validated CLI options, optional `.ctxclip`, and built-in defaults.
///
/// Precedence rules are intentionally explicit:
///
/// - scalar/singleton values are resolved as `CLI > config > default`;
/// - CLI `include` replaces config `include` when provided;
/// - CLI `exclude` is added to config `exclude`;
/// - CLI enable-only flags such as `--tree` can turn features on, but not off;
/// - negative flags such as `--no-default-excludes` override config/defaults.
///
/// The result is a self-contained [`Settings`] value suitable for the rest of
/// the application pipeline.
pub fn merge_options(
    root: PathBuf,
    root_label: String,
    cli: CliOptions,
    config: Option<Config>,
) -> Result<Settings> {
    let config = config.unwrap_or_default();

    // Config parsing can produce non-fatal warnings, for example unknown keys.
    // Keep them attached to final settings so `main` can report them in one
    // place before executing the run.
    let mut warnings = config.warnings.clone();

    let max_file_size = cli
        .max_file_size
        .or(config.max_file_size)
        .unwrap_or(DEFAULT_MAX_FILE_SIZE);

    if max_file_size == 0 {
        warnings.push("max_file_size is 0; no non-empty files will be included".to_string());
    }

    Ok(Settings {
        root,
        root_label,
        extensions: merge_option(cli.extensions.clone(), config.extensions.clone()),
        include: merge_include_rules(&cli, &config),
        exclude: merge_exclude_rules(&cli, &config),
        default_excludes: merge_default_excludes(&cli, &config),
        respect_gitignore: merge_respect_gitignore(&cli, &config),
        max_file_size,
        format: merge_option(cli.format, config.format).unwrap_or(OutputFormat::Markdown),
        tree: merge_enable_only_flag(cli.tree, config.tree),
        summary: merge_enable_only_flag(cli.summary, config.summary),
        tokens: merge_enable_only_flag(cli.tokens, config.tokens),
        dry_run: cli.dry_run,
        destination: resolve_destination(&cli),
        conversion: merge_conversion_options(&cli, &config),
        warnings,
    })
}

/// Parse an optional comma-separated extension list.
fn parse_optional_extensions(flag: &str, value: Option<&str>) -> Result<Option<Vec<String>>> {
    value
        .map(parse_extensions)
        .transpose()
        .map_err(|message| CtxclipError::Usage(format!("invalid {flag} value: {message}")))
}

/// Parse an optional size value such as `1024`, `256kb`, or `2mb`.
fn parse_optional_size(flag: &str, value: Option<&str>) -> Result<Option<u64>> {
    value
        .map(parse_size)
        .transpose()
        .map_err(|message| CtxclipError::Usage(format!("invalid {flag} value: {message}")))
}

/// Parse an optional output format.
fn parse_optional_format(value: Option<&str>) -> Result<Option<OutputFormat>> {
    value
        .map(OutputFormat::parse)
        .transpose()
        .map_err(CtxclipError::Usage)
}

/// Convert a mutually-exclusive positive/negative flag pair into a tri-state.
///
/// `None` means "the CLI did not express an opinion", which lets the config file
/// or default value win later.
fn bool_pair_to_option(enabled: bool, disabled: bool) -> Option<bool> {
    if enabled {
        Some(true)
    } else if disabled {
        Some(false)
    } else {
        None
    }
}

/// Generic helper for `CLI > config` option precedence.
fn merge_option<T>(cli: Option<T>, config: Option<T>) -> Option<T> {
    cli.or(config)
}

/// Merge include rules.
///
/// Includes are an allow-list. If the user provides CLI includes, they usually
/// want to narrow this specific run, not append to the project's default
/// selection. For that reason CLI includes replace config includes.
fn merge_include_rules(cli: &CliOptions, config: &Config) -> Vec<String> {
    if cli.include.is_empty() {
        config.include.clone()
    } else {
        cli.include.clone()
    }
}

/// Merge exclude rules.
///
/// Excludes are safety rules. Adding one from the CLI should not accidentally
/// remove exclusions from `.ctxclip`, so CLI excludes are appended.
fn merge_exclude_rules(cli: &CliOptions, config: &Config) -> Vec<String> {
    let mut exclude = config.exclude.clone();
    exclude.extend(cli.exclude.iter().cloned());
    exclude
}

/// Resolve whether built-in excludes should be applied.
///
/// The negative CLI flag wins because it is explicit and operational: when a
/// user asks for `--no-default-excludes`, they are intentionally asking for
/// maximum manual control over that run.
fn merge_default_excludes(cli: &CliOptions, config: &Config) -> bool {
    if cli.no_default_excludes {
        false
    } else {
        config.default_excludes.unwrap_or(true)
    }
}

/// Resolve Git ignore behavior.
///
/// `respect_gitignore` is stored as `Option<bool>` in [`CliOptions`] so we can
/// distinguish no CLI opinion from an explicit `--respect-gitignore` or
/// `--no-respect-gitignore`.
fn merge_respect_gitignore(cli: &CliOptions, config: &Config) -> bool {
    cli.respect_gitignore
        .or(config.respect_gitignore)
        .unwrap_or(true)
}

/// Merge an enable-only CLI flag with an optional config value.
///
/// Flags such as `--tree`, `--summary`, and `--tokens` are intentionally
/// additive. The config can enable them by default, and the CLI can enable them
/// for one run. There is currently no CLI-level negative form for these because
/// ad-hoc usage usually wants more visibility, not less.
fn merge_enable_only_flag(cli_enabled: bool, config_value: Option<bool>) -> bool {
    config_value.unwrap_or(false) || cli_enabled
}

/// Resolve the output destination.
///
/// `clap` already enforces that `--stdout` and `--save` cannot be used together,
/// so this function only has to apply the normal priority order.
fn resolve_destination(cli: &CliOptions) -> Destination {
    if cli.stdout {
        Destination::Stdout
    } else if let Some(path) = &cli.save {
        Destination::File(path.clone())
    } else {
        Destination::Clipboard
    }
}

/// Merge all document-conversion settings.
///
/// Conversion settings travel together through scanning and conversion, so they
/// are grouped into [`ConversionOptions`] instead of being spread across
/// [`Settings`]. That keeps the document-conversion surface easy to pass around
/// and easy to extend later.
fn merge_conversion_options(cli: &CliOptions, config: &Config) -> ConversionOptions {
    let defaults = ConversionOptions::default();

    ConversionOptions {
        markitdown: cli
            .markitdown
            .or(config.markitdown)
            .unwrap_or(defaults.markitdown),

        // `--require-markitdown` is an enable-only CLI flag. If set, it should
        // always win over config because it changes failures from "skip and
        // report" into "stop the run".
        require_markitdown: if cli.require_markitdown {
            true
        } else {
            config
                .require_markitdown
                .unwrap_or(defaults.require_markitdown)
        },

        markitdown_bin: cli
            .markitdown_bin
            .clone()
            .or_else(|| config.markitdown_bin.clone())
            .unwrap_or(defaults.markitdown_bin),

        document_extensions: cli
            .document_extensions
            .clone()
            .or_else(|| config.document_extensions.clone())
            .unwrap_or(defaults.document_extensions),

        converted_max_size: cli
            .converted_max_size
            .or(config.converted_max_size)
            .unwrap_or(defaults.converted_max_size),

        // Same idea as `require_markitdown`: the CLI can force document skipping
        // for a single run even if the project config normally enables document
        // conversion.
        skip_documents: if cli.skip_documents {
            true
        } else {
            config.skip_documents.unwrap_or(defaults.skip_documents)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parses_typo_alias_for_extensions() {
        let parsed = parse_args(args(&["--extentions", "rs,md"])).unwrap();
        assert_eq!(
            parsed.extensions.unwrap(),
            vec!["md".to_string(), "rs".to_string()]
        );
    }

    #[test]
    fn clap_reports_missing_option_values() {
        let error = parse_args(args(&["--extensions"])).unwrap_err();
        assert!(error.to_string().contains("a value is required"));
    }

    #[test]
    fn parses_markitdown_options() {
        let parsed = parse_args(args(&[
            "--markitdown",
            "--require-markitdown",
            "--markitdown-bin",
            "/tmp/markitdown",
            "--document-extensions",
            "pdf,docx",
            "--converted-max-size",
            "3mb",
            "--skip-documents",
        ]))
        .unwrap();

        assert_eq!(parsed.markitdown, Some(true));
        assert!(parsed.require_markitdown);
        assert_eq!(parsed.markitdown_bin.as_deref(), Some("/tmp/markitdown"));
        assert_eq!(
            parsed.document_extensions.unwrap(),
            vec!["docx".to_string(), "pdf".to_string()]
        );
        assert_eq!(parsed.converted_max_size, Some(3 * 1024 * 1024));
        assert!(parsed.skip_documents);
    }

    #[test]
    fn rejects_conflicting_destinations() {
        let error = parse_args(args(&["--stdout", "--save", "context.md"])).unwrap_err();
        assert!(error.to_string().contains("cannot be used"));
    }

    #[test]
    fn cli_include_overrides_config_include() {
        let cli = CliOptions {
            include: vec!["src/**/*.rs".to_string()],
            ..CliOptions::default()
        };
        let config = Config {
            include: vec!["README.md".to_string()],
            ..Config::default()
        };

        let settings =
            merge_options(PathBuf::from("."), ".".to_string(), cli, Some(config)).unwrap();

        assert_eq!(settings.include, vec!["src/**/*.rs"]);
    }

    #[test]
    fn cli_exclude_adds_to_config_exclude() {
        let cli = CliOptions {
            exclude: vec!["src/generated/**".to_string()],
            ..CliOptions::default()
        };
        let config = Config {
            exclude: vec!["target/**".to_string()],
            ..Config::default()
        };

        let settings =
            merge_options(PathBuf::from("."), ".".to_string(), cli, Some(config)).unwrap();

        assert_eq!(settings.exclude, vec!["target/**", "src/generated/**"]);
    }

    #[test]
    fn cli_overrides_config_extensions_and_format() {
        let cli = CliOptions {
            extensions: Some(vec!["rs".to_string()]),
            format: Some(OutputFormat::Xml),
            ..CliOptions::default()
        };
        let config = Config {
            extensions: Some(vec!["md".to_string()]),
            format: Some(OutputFormat::Plain),
            ..Config::default()
        };

        let settings =
            merge_options(PathBuf::from("."), ".".to_string(), cli, Some(config)).unwrap();

        assert_eq!(settings.extensions.unwrap(), vec!["rs"]);
        assert_eq!(settings.format, OutputFormat::Xml);
    }

    #[test]
    fn negative_flags_override_config() {
        let cli = CliOptions {
            no_default_excludes: true,
            respect_gitignore: Some(false),
            ..CliOptions::default()
        };
        let config = Config {
            default_excludes: Some(true),
            respect_gitignore: Some(true),
            ..Config::default()
        };

        let settings =
            merge_options(PathBuf::from("."), ".".to_string(), cli, Some(config)).unwrap();

        assert!(!settings.default_excludes);
        assert!(!settings.respect_gitignore);
    }

    #[test]
    fn cli_markitdown_settings_override_config() {
        let cli = CliOptions {
            markitdown: Some(false),
            require_markitdown: true,
            markitdown_bin: Some("custom-md".to_string()),
            document_extensions: Some(vec!["pdf".to_string()]),
            converted_max_size: Some(512),
            skip_documents: true,
            ..CliOptions::default()
        };
        let config = Config {
            markitdown: Some(true),
            require_markitdown: Some(false),
            markitdown_bin: Some("markitdown-from-config".to_string()),
            document_extensions: Some(vec!["docx".to_string()]),
            converted_max_size: Some(1024),
            skip_documents: Some(false),
            ..Config::default()
        };

        let settings =
            merge_options(PathBuf::from("."), ".".to_string(), cli, Some(config)).unwrap();

        assert!(!settings.conversion.markitdown);
        assert!(settings.conversion.require_markitdown);
        assert_eq!(settings.conversion.markitdown_bin, "custom-md");
        assert_eq!(settings.conversion.document_extensions, vec!["pdf"]);
        assert_eq!(settings.conversion.converted_max_size, 512);
        assert!(settings.conversion.skip_documents);
    }
}
