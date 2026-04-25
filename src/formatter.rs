//! Output formatting.
//!
//! The scanner produces normalized [`ContextFile`] values. This module is the
//! only place that knows how to turn those values into the final user-facing
//! context block.
//!
//! Keeping formatting separate from traversal is useful because scanning and
//! formatting have very different concerns:
//!
//! - the scanner decides *which* files are included and *how* their content is
//!   obtained;
//! - the formatter decides *how* that content is represented for an AI/chat;
//! - adding a new output format should not require touching filesystem logic.
//!
//! The current formats are intentionally simple:
//!
//! - Markdown: best default for humans and chat tools;
//! - XML: more structured, useful when prompts need explicit file boundaries;
//! - Plain: minimal fallback for tools that do not like Markdown/XML.

use std::fmt;

/// Output format selected by CLI/config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Markdown,
    Xml,
    Plain,
}

impl OutputFormat {
    /// Parse an output format name.
    ///
    /// A few short aliases are accepted because this option is often typed by
    /// hand during quick experiments.
    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "markdown" | "md" => Ok(Self::Markdown),
            "xml" => Ok(Self::Xml),
            "plain" | "text" | "txt" => Ok(Self::Plain),
            value => Err(format!(
                "invalid format `{value}`; expected markdown, xml, or plain"
            )),
        }
    }

    /// Stable lowercase representation used in summaries and config docs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Xml => "xml",
            Self::Plain => "plain",
        }
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One file included in the generated context.
///
/// Paths are expected to be relative to the selected root and normalized with
/// `/` separators before they reach the formatter. The formatter treats them as
/// display strings and does not perform filesystem operations.
#[derive(Clone, Debug)]
pub struct ContextFile {
    pub relative_path: String,
    pub content: String,
    pub size: u64,
    pub source: FileSource,
}

/// How a [`ContextFile`] obtained its content.
///
/// This matters for language selection. A converted PDF should be fenced as
/// Markdown even though its original extension is `.pdf`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSource {
    /// The file was read directly as UTF-8 text.
    Text,

    /// The file was converted to Markdown, for example through MarkItDown.
    ConvertedMarkdown,
}

/// Format a complete project context block.
pub fn format_context(
    root_label: &str,
    files: &[ContextFile],
    format: OutputFormat,
    include_tree: bool,
) -> String {
    match format {
        OutputFormat::Markdown => format_markdown(root_label, files, include_tree),
        OutputFormat::Xml => format_xml(root_label, files, include_tree),
        OutputFormat::Plain => format_plain(root_label, files, include_tree),
    }
}

/// Infer a Markdown code-fence language from a path.
///
/// This is intentionally a lightweight mapping, not a full MIME database. The
/// goal is to improve readability in chat/code renderers without adding another
/// dependency or overfitting every possible extension.
pub fn infer_language(path: &str) -> &'static str {
    let name = path.rsplit('/').next().unwrap_or(path);

    // Dockerfiles are usually extensionless, so they need a filename rule.
    if name == "Dockerfile" || name.starts_with("Dockerfile.") {
        return "dockerfile";
    }

    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());

    match extension.as_deref() {
        Some("rs") => "rust",
        Some("toml") => "toml",
        Some("md") | Some("mdx") => "markdown",
        Some("json") => "json",
        Some("js") | Some("mjs") | Some("cjs") => "javascript",
        Some("ts") => "typescript",
        Some("tsx") => "tsx",
        Some("jsx") => "jsx",
        Some("py") => "python",
        Some("rb") => "ruby",
        Some("go") => "go",
        Some("java") => "java",
        Some("kt") | Some("kts") => "kotlin",
        Some("swift") => "swift",
        Some("c") => "c",
        Some("h") => "c",
        Some("cpp") | Some("cc") | Some("cxx") => "cpp",
        Some("hpp") | Some("hh") | Some("hxx") => "cpp",
        Some("cs") => "csharp",
        Some("php") => "php",
        Some("html") | Some("htm") => "html",
        Some("css") => "css",
        Some("scss") => "scss",
        Some("sass") => "sass",
        Some("yaml") | Some("yml") => "yaml",
        Some("xml") => "xml",
        Some("sh") | Some("bash") => "bash",
        Some("zsh") => "zsh",
        Some("fish") => "fish",
        Some("sql") => "sql",
        Some("graphql") | Some("gql") => "graphql",
        Some("dockerfile") => "dockerfile",
        _ => "text",
    }
}

/// Return a Markdown fence that is safe for `content`.
///
/// Markdown code fences are delimited by a run of backticks. If the content
/// itself contains triple backticks, using a normal ``` fence would prematurely
/// close the block. To avoid that, we use one more backtick than the longest
/// backtick run found in the content, with a minimum fence length of three.
pub fn markdown_fence(content: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;

    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }

    "`".repeat(longest.max(2) + 1)
}

/// Format files as Markdown.
///
/// Markdown is the default because it is readable before and after being pasted
/// into a chat. File boundaries are explicit headings, and contents are fenced
/// code blocks so indentation and special characters are preserved.
fn format_markdown(root_label: &str, files: &[ContextFile], include_tree: bool) -> String {
    let mut output = String::new();

    append_markdown_header(&mut output, root_label, files.len());

    if include_tree {
        append_markdown_tree(&mut output, files);
    }

    for file in files {
        append_markdown_file(&mut output, file);
    }

    output
}

fn append_markdown_header(output: &mut String, root_label: &str, file_count: usize) {
    output.push_str("# Project context\n\n");
    output.push_str(&format!("Root: {root_label}\n"));
    output.push_str(&format!("Files: {file_count}\n\n"));
}

fn append_markdown_tree(output: &mut String, files: &[ContextFile]) {
    output.push_str("---\n\n## Included files\n\n```text\n");

    for file in files {
        output.push_str(&file.relative_path);
        output.push('\n');
    }

    output.push_str("```\n\n");
}

fn append_markdown_file(output: &mut String, file: &ContextFile) {
    output.push_str("---\n\n");
    output.push_str(&format!("## `{}`\n\n", file.relative_path));
    append_markdown_code_block(output, file_language(file), &file.content);
    output.push('\n');
}

fn append_markdown_code_block(output: &mut String, language: &str, content: &str) {
    let fence = markdown_fence(content);

    output.push_str(&fence);
    output.push_str(language);
    output.push('\n');

    output.push_str(content);
    ensure_trailing_newline(output, content);

    output.push_str(&fence);
    output.push('\n');
}

/// Format files as XML.
///
/// XML is useful when a prompt or downstream tool benefits from explicit
/// attributes. File content is wrapped in CDATA so most characters do not need
/// escaping, while the `]]>` sequence is safely split.
fn format_xml(root_label: &str, files: &[ContextFile], include_tree: bool) -> String {
    let mut output = String::new();

    output.push_str(&format!(
        "<context root=\"{}\" files=\"{}\">\n",
        escape_xml_attr(root_label),
        files.len()
    ));

    if include_tree {
        append_xml_tree(&mut output, files);
    }

    for file in files {
        append_xml_file(&mut output, file);
    }

    output.push_str("</context>\n");
    output
}

fn append_xml_tree(output: &mut String, files: &[ContextFile]) {
    output.push_str("  <tree>\n");

    for file in files {
        output.push_str(&format!(
            "    <path>{}</path>\n",
            escape_xml_text(&file.relative_path)
        ));
    }

    output.push_str("  </tree>\n");
}

fn append_xml_file(output: &mut String, file: &ContextFile) {
    output.push_str(&format!(
        "  <file path=\"{}\" language=\"{}\">\n<![CDATA[\n{}",
        escape_xml_attr(&file.relative_path),
        escape_xml_attr(file_language(file)),
        escape_cdata(&file.content)
    ));

    ensure_trailing_newline(output, &file.content);

    output.push_str("]]>\n  </file>\n");
}

/// Format files as plain text.
///
/// This is intentionally minimal. It avoids Markdown/XML syntax and uses simple
/// separators that are still readable by humans and LLMs.
fn format_plain(root_label: &str, files: &[ContextFile], include_tree: bool) -> String {
    let mut output = String::new();

    output.push_str("Project context\n\n");
    output.push_str(&format!("Root: {root_label}\n"));
    output.push_str(&format!("Files: {}\n\n", files.len()));

    if include_tree {
        append_plain_tree(&mut output, files);
    }

    for file in files {
        append_plain_file(&mut output, file);
    }

    output
}

fn append_plain_tree(output: &mut String, files: &[ContextFile]) {
    output.push_str("Included files:\n");

    for file in files {
        output.push_str("- ");
        output.push_str(&file.relative_path);
        output.push('\n');
    }

    output.push('\n');
}

fn append_plain_file(output: &mut String, file: &ContextFile) {
    output.push_str(&format!("===== {} =====\n\n", file.relative_path));

    output.push_str(&file.content);
    ensure_trailing_newline(output, &file.content);

    output.push('\n');
}

/// Append a newline only when the original content did not already end with one.
fn ensure_trailing_newline(output: &mut String, original_content: &str) {
    if !original_content.ends_with('\n') {
        output.push('\n');
    }
}

/// Escape a string for XML attribute context.
fn escape_xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Escape a string for XML text node context.
fn escape_xml_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Escape content placed inside CDATA.
///
/// The only sequence that cannot appear inside CDATA is `]]>`. Splitting it into
/// adjacent CDATA sections preserves the text while keeping the XML valid.
fn escape_cdata(value: &str) -> String {
    value.replace("]]>", "]]]]><![CDATA[>")
}

/// Choose the language label used for fenced/structured output.
fn file_language(file: &ContextFile) -> &'static str {
    match file.source {
        FileSource::Text => infer_language(&file.relative_path),
        FileSource::ConvertedMarkdown => "markdown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_languages_from_paths() {
        assert_eq!(infer_language("src/main.rs"), "rust");
        assert_eq!(infer_language("Cargo.toml"), "toml");
        assert_eq!(infer_language("README.md"), "markdown");
        assert_eq!(infer_language("Dockerfile"), "dockerfile");
        assert_eq!(infer_language("unknown.blob"), "text");
    }

    #[test]
    fn infers_common_additional_languages() {
        assert_eq!(infer_language("script.mjs"), "javascript");
        assert_eq!(infer_language("query.sql"), "sql");
        assert_eq!(infer_language("schema.graphql"), "graphql");
        assert_eq!(infer_language("shell.zsh"), "zsh");
    }

    #[test]
    fn markdown_fence_grows_past_content_backticks() {
        assert_eq!(markdown_fence("hello"), "```");
        assert_eq!(markdown_fence("```rust\nfn main() {}\n```"), "````");
        assert_eq!(markdown_fence("`````"), "``````");
    }

    #[test]
    fn markdown_formatter_uses_safe_fence() {
        let files = vec![ContextFile {
            relative_path: "README.md".to_string(),
            content: "```text\nnested\n```".to_string(),
            size: 0,
            source: FileSource::Text,
        }];

        let output = format_context(".", &files, OutputFormat::Markdown, false);

        assert!(output.contains("````markdown"));
    }

    #[test]
    fn converted_documents_format_as_markdown() {
        let files = vec![ContextFile {
            relative_path: "docs/spec.pdf".to_string(),
            content: "# Converted".to_string(),
            size: 128,
            source: FileSource::ConvertedMarkdown,
        }];

        let output = format_context(".", &files, OutputFormat::Markdown, false);

        assert!(output.contains("## `docs/spec.pdf`"));
        assert!(output.contains("```markdown\n# Converted\n```"));
    }

    #[test]
    fn xml_formatter_escapes_attributes_and_cdata() {
        let files = vec![ContextFile {
            relative_path: "docs/a&b.md".to_string(),
            content: "before ]]> after".to_string(),
            size: 0,
            source: FileSource::Text,
        }];

        let output = format_context("root&dir", &files, OutputFormat::Xml, false);

        assert!(output.contains("root=\"root&amp;dir\""));
        assert!(output.contains("path=\"docs/a&amp;b.md\""));
        assert!(output.contains("before ]]]]><![CDATA[> after"));
    }

    #[test]
    fn plain_formatter_includes_file_boundaries() {
        let files = vec![ContextFile {
            relative_path: "src/main.rs".to_string(),
            content: "fn main() {}".to_string(),
            size: 0,
            source: FileSource::Text,
        }];

        let output = format_context(".", &files, OutputFormat::Plain, false);

        assert!(output.contains("Project context"));
        assert!(output.contains("===== src/main.rs ====="));
        assert!(output.contains("fn main() {}"));
    }
}
