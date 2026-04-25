# ctxclip

![ctxclip logo](./logo.png)

A fast Rust CLI for copying curated project files as clean, AI-ready context.

`ctxclip` scans a project, selects the files you care about, formats them into a readable context block, and sends the result to your clipboard, stdout, or a file.

It is built for the very specific moment when you want to ask an AI something about a project and you need to bring the right source files, docs, configs, and notes with you.

---

## Why

Giving useful context to an AI usually means copying a bunch of files by hand.

That gets annoying quickly.

Before building `ctxclip`, I usually solved this with small tailor-made `.sh` scripts for each project or folder I cared about. It worked, but it was repetitive and easy to forget/update.

`ctxclip` turns that workflow into a small CLI:

```bash
ctxclip
```

It collects curated project context and copies it straight to your clipboard.

---

## What it does

- Recursively scans a project folder.
- Filters files by extension, include/exclude globs, `.ctxclip`, and Git ignore rules.
- Skips symlinks, binary files, invalid UTF-8, oversized files, build outputs, dependency folders, caches, and other low-signal paths.
- Optionally converts documents to Markdown with Microsoft MarkItDown.
- Emits deterministic Markdown, XML, or plain text.
- Copies output to the system clipboard using platform commands.
- Supports dry runs, summaries, token estimates, compact file trees, and save-to-file workflows.

The Rust side stays intentionally small. `clap` handles CLI parsing, `ignore` handles Git-compatible ignore semantics, and document conversion is delegated to an optional external MarkItDown install.

---

## Requirements

To build and use `ctxclip` from source:

- Rust/Cargo
- A supported clipboard command for default clipboard output:
  - macOS: `pbcopy`
  - Windows: `clip`
  - Linux: `wl-copy`, `xclip`, or `xsel`

Optional document conversion requires:

- Python 3.10+
- Microsoft MarkItDown, installed separately or through the local installer

Clipboard support is only needed when using the default destination. `--stdout` and `--save` work without a clipboard backend.

---

## Installation

From a local checkout:

```bash
git clone https://github.com/hirpusnoctis/ctxclip.git
cd ctxclip
scripts/install.sh
```

By default, the installer builds in release mode and installs the binary to:

```bash
~/.local/bin
```

Useful installer options:

```bash
scripts/install.sh --install-dir /usr/local/bin
scripts/install.sh --debug
scripts/install.sh --with-markitdown
```

The installer is idempotent: rerunning it rebuilds and replaces the binary. If the install directory is not on `PATH`, it prints the export line to add.

With `--with-markitdown`, the installer creates or refreshes a local `.venv` and installs `markitdown[all]` for document conversion and smoke tests.

Manual install also works:

```bash
cargo install --path .
```

Or build a local binary:

```bash
cargo build --release
./target/release/ctxclip --help
```

---

## Quick start

Copy the current project context to the clipboard:

```bash
ctxclip
```

Scan another folder:

```bash
ctxclip ./backend
```

Only include selected extensions:

```bash
ctxclip --extensions rs,toml,md
```

Preview what would be included:

```bash
ctxclip --dry-run
```

Print to stdout:

```bash
ctxclip --stdout
```

Save to a file:

```bash
ctxclip --save context.md
```

Use a file tree, summary, and token estimate:

```bash
ctxclip . --tree --summary --tokens
```

---

## Usage examples

### Rust project

```bash
ctxclip --extensions rs,toml,md
```

### Frontend app

```bash
ctxclip ./app \
  --include "src/**/*.ts" \
  --include "src/**/*.tsx" \
  --include "package.json" \
  --exclude "src/generated/**"
```

### Documentation context

```bash
ctxclip \
  --include "README.md" \
  --include "docs/**/*.md" \
  --tree \
  --summary
```

### XML output

```bash
ctxclip --format xml --stdout
```

### Plain text output

```bash
ctxclip --format plain --save context.txt
```

### Dry run with token estimate

```bash
ctxclip --dry-run --tokens
```

### Initialize project config

```bash
ctxclip --init
```

Yes, `--extentions` is accepted as a typo alias for `--extensions`.

---

## Commands and flags

| Flag                            | What it does                                                                              |
| ------------------------------- | ----------------------------------------------------------------------------------------- |
| `[ROOT]`                        | Project root to scan. Defaults to the current directory.                                  |
| `--extensions rs,md,toml`       | Include only files with those extensions.                                                 |
| `--extentions rs,md`            | Typo alias for `--extensions`.                                                            |
| `--include "src/**/*.rs"`       | Include only matching glob-like patterns. Repeatable.                                     |
| `--exclude "target/**"`         | Exclude matching glob-like patterns. Repeatable.                                          |
| `--stdout`                      | Print context to stdout instead of copying it.                                            |
| `--dry-run`                     | Show what would be included without reading full contents.                                |
| `--save context.md`             | Write context to a file.                                                                  |
| `--format markdown\|xml\|plain` | Choose output format. Default: `markdown`.                                                |
| `--tree`                        | Add a compact file list at the top of the output.                                         |
| `--summary`                     | Print included/skipped/size/destination stats.                                            |
| `--tokens`                      | Estimate tokens with a simple `chars / 4` approximation.                                  |
| `--max-file-size 256kb`         | Skip source files larger than this. Supports `b`, `kb`, `mb`, and `gb`.                   |
| `--no-config`                   | Ignore `.ctxclip`.                                                                        |
| `--no-default-excludes`         | Disable built-in excludes.                                                                |
| `--respect-gitignore`           | Respect `.gitignore`, `.git/info/exclude`, and global Git ignore rules. Default behavior. |
| `--no-respect-gitignore`        | Ignore Git ignore rules.                                                                  |
| `--init`                        | Create a starter `.ctxclip` in the selected root.                                         |
| `--help`                        | Print help.                                                                               |
| `--version`                     | Print version.                                                                            |

Document-related flags:

| Flag                                    | What it does                                                                          |
| --------------------------------------- | ------------------------------------------------------------------------------------- |
| `--markitdown`                          | Convert supported documents with MarkItDown.                                          |
| `--no-markitdown`                       | Disable conversion even if config enables it.                                         |
| `--require-markitdown`                  | Fail if selected documents need MarkItDown and it is unavailable or conversion fails. |
| `--markitdown-bin ./path/to/markitdown` | Use a custom MarkItDown executable. Default: `markitdown`.                            |
| `--document-extensions pdf,docx,pptx`   | Choose document extensions eligible for conversion.                                   |
| `--converted-max-size 2mb`              | Limit converted Markdown output per file.                                             |
| `--skip-documents`                      | Skip document-like files entirely.                                                    |

---

## Configuration

If a project contains `.ctxclip`, it is loaded automatically unless `--no-config` is passed.

Create a starter config:

```bash
ctxclip --init
```

A minimal config can look like this:

```ini
extensions = rs, toml, md

include = README.md
include = Cargo.toml
include = src/**/*.rs

exclude = target/**
exclude = src/generated/**

summary = true
tree = true
```

A fuller example:

```ini
# .ctxclip

extensions = rs, toml, md, json

include = README.md
include = Cargo.toml
include = src/**/*.rs
include = docs/**/*.md

exclude = target/**
exclude = node_modules/**
exclude = dist/**
exclude = src/generated/**

max_file_size = 256kb
format = markdown
tree = true
tokens = false
summary = true
respect_gitignore = true
default_excludes = true

markitdown = false
require_markitdown = false
markitdown_bin = markitdown
document_extensions = pdf, docx, pptx, xlsx, html, csv
converted_max_size = 2mb
skip_documents = false
```

### Merge rules

Config merge rules are predictable:

- CLI `--extensions` replaces config `extensions`.
- CLI `--include` replaces config `include` when at least one include is passed.
- CLI `--exclude` is added on top of config excludes.
- CLI `--format`, `--max-file-size`, and document options override config.
- CLI feature flags such as `--tree`, `--summary`, and `--tokens` enable the feature.
- `--no-config`, `--no-default-excludes`, and `--no-respect-gitignore` override config/default behavior.

---

## Include and exclude patterns

`ctxclip` uses a small glob-like matcher for explicit include/exclude rules.

Supported:

```txt
README.md
src/**/*.rs
docs/**/*.md
target/**
node_modules/**
*.lock
file?.rs
```

Behavior highlights:

- `*` matches within one path segment.
- `?` matches one character.
- `**` matches across path segments.
- `target/` behaves like `target/**`.
- Bare exact paths such as `README.md` match only that path.
- Bare wildcard patterns such as `*.lock` match basenames anywhere.

Git ignore rules are handled separately through the `ignore` crate.

---

## Document support

`ctxclip` can optionally use [MarkItDown](https://github.com/microsoft/markitdown) to convert documents into Markdown before adding them to the context.

Supported document extensions by default:

```txt
pdf, docx, pptx, xlsx, xls, html, htm, csv, json, xml, epub, rtf, odt, ods, odp
```

Install MarkItDown separately:

```bash
pip install 'markitdown[all]'
```

Then run:

```bash
ctxclip --markitdown --extensions rs,md,pdf,docx
```

Or configure it in `.ctxclip`:

```ini
markitdown = true
document_extensions = pdf, docx, pptx, xlsx, html, csv
converted_max_size = 2mb
```

If you installed MarkItDown through the local installer:

```bash
scripts/install.sh --with-markitdown
```

point ctxclip to the local binary:

```bash
ctxclip --markitdown --markitdown-bin ./.venv/bin/markitdown
```

You can also make document conversion strict:

```bash
ctxclip --markitdown --require-markitdown
```

In strict mode, missing or failed conversion becomes an error.

Without `--require-markitdown`, failed or unavailable document conversion is reported and skipped, while normal source/text files continue to work.

Some formats depend on MarkItDown optional readers. Prefer installing:

```bash
pip install 'markitdown[all]'
```

for PDFs, Office files, EPUB, and similar formats.

For local testing, `cargo test` runs a real MarkItDown smoke test when either:

```bash
CTXCLIP_MARKITDOWN_BIN=/path/to/markitdown
```

is set, or:

```bash
.venv/bin/markitdown
```

exists.

---

## Output formats

### Markdown

Markdown is the default:

````md
# Project context

Root: .
Files: 1

---

## `src/main.rs`

```rust
fn main() {}
```
````

Converted documents are included as Markdown content:

````md
## `docs/spec.pdf`

```markdown
# Extracted document content
```
````

### XML

```bash
ctxclip --format xml --stdout
```

Example shape:

```xml
<context root="." files="1">
  <file path="src/main.rs" language="rust">
<![CDATA[
fn main() {}
]]>
  </file>
</context>
```

### Plain text

```bash
ctxclip --format plain --save context.txt
```

Example shape:

```txt
Project context

Root: .
Files: 1

===== src/main.rs =====

fn main() {}
```

---

## Defaults

By default, `ctxclip` excludes common low-signal paths and binary-ish files, including:

```txt
.git/**
.venv/**
node_modules/**
target/**
dist/**
build/**
.next/**
.cache/**
coverage/**
vendor/**
.idea/**
.vscode/**
*.lock
*.png
*.jpg
*.zip
*.exe
*.dll
*.so
*.mp4
*.mov
```

The real list is broader and includes common caches, generated folders, archives, media, binaries, local IDE files, OS metadata, and temporary artifacts.

Git ignore rules are respected by default through the `ignore` crate:

- root and nested `.gitignore` files
- negation rules such as `!keep.log`
- anchored and directory rules
- `.git/info/exclude`
- global Git ignore files

Use these flags for stricter manual control:

```bash
ctxclip --no-default-excludes
ctxclip --no-respect-gitignore
```

---

## Clipboard behavior

By default, `ctxclip` copies the generated context to the system clipboard.

It uses platform commands instead of a native clipboard dependency:

- macOS: `pbcopy`
- Windows: `clip`
- Linux: `wl-copy`, then `xclip`, then `xsel`

No shell is used to execute clipboard commands. The generated context is piped to stdin.

If no clipboard backend is available, use:

```bash
ctxclip --stdout
ctxclip --save context.md
```

---

## Safety note

`ctxclip` does not redact secrets automatically.

Before pasting generated context into an AI chat, review what will be included:

```bash
ctxclip --dry-run
```

Be especially careful in private, work, or client repositories. Use `.ctxclip`, `--include`, `--exclude`, `--no-default-excludes`, and Git ignore rules intentionally.

Good habits:

```bash
ctxclip --dry-run --summary
ctxclip --include "src/**/*.rs" --exclude "src/secrets/**"
ctxclip --save context.md
```

Then review the generated file before sharing it.

---

## Development

Run tests:

```bash
cargo test
```

Run locally:

```bash
cargo run -- --dry-run
cargo run -- --stdout
cargo run -- --extensions rs,md,toml
cargo run -- . --save context.md --summary --tokens
```

Format code:

```bash
cargo fmt
```

Optional MarkItDown setup for local development:

```bash
scripts/install.sh --with-markitdown
cargo test
```

---

## Philosophy

This project was built mostly for fun.

It is not pretending to be magical or groundbreaking. Before building it, I usually solved the same problem with small tailor-made `.sh` scripts for each project or folder I cared about.

`ctxclip` made that workflow a little smoother for me, so I cleaned it up and shared it.

---

## Roadmap

- Token-aware chunking.
- Presets for Rust, Node, Python, and documentation-heavy projects.
- Optional native clipboard backend.
- Richer document conversion diagnostics.
- Better config examples for monorepos.
- Release automation and packaged binaries.

---

## License

MIT
