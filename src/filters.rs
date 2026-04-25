//! Shared filtering helpers.
//!
//! This module contains the cheap, reusable filtering primitives used by the
//! scanner before it opens or reads files.
//!
//! The important design idea is simple:
//!
//! 1. discard obviously irrelevant paths as early as possible;
//! 2. keep filesystem traversal fast;
//! 3. avoid reading large generated/vendor/cache folders;
//! 4. keep extension parsing deterministic and shared between CLI/config paths.
//!
//! The scanner still owns the actual traversal decisions. This module only
//! provides small, predictable helpers and the built-in default exclude list.

use std::collections::BTreeSet;

/// Default maximum size for a source file.
///
/// This limit applies before reading full file contents. It keeps accidental
/// huge files, generated artifacts, and dumps from becoming part of the context
/// unless the user explicitly opts into a different value.
pub const DEFAULT_MAX_FILE_SIZE: u64 = 1024 * 1024;

/// Built-in low-signal paths excluded by default.
///
/// The list is intentionally broad, but not magical. Users can disable it with
/// `--no-default-excludes` when they need exact manual control.
///
/// Notes:
///
/// - patterns are matched against normalized `/` paths;
/// - both root-level and nested variants are included for common directories;
/// - the goal is to remove dependency trees, build outputs, caches, binaries,
///   media, archives, and local machine noise;
/// - project source, docs, config files, and normal text files should remain
///   available by default.
pub const DEFAULT_EXCLUDES: &[&str] = &[
    // -------------------------------------------------------------------------
    // Version-control internals
    // -------------------------------------------------------------------------
    ".git/**",    // Git repository metadata at the selected root.
    "**/.git/**", // Nested Git metadata, for submodules or embedded repos.
    ".hg/**",     // Mercurial repository metadata at the selected root.
    "**/.hg/**",  // Nested Mercurial metadata.
    ".svn/**",    // Subversion repository metadata at the selected root.
    "**/.svn/**", // Nested Subversion metadata.
    // -------------------------------------------------------------------------
    // ctxclip/local generated output
    // -------------------------------------------------------------------------
    "context.md",        // Common manually saved ctxclip output file.
    "context.txt",       // Plain-text ctxclip output variant.
    "ctxclip.md",        // Common project-specific ctxclip output file.
    "ctxclip.txt",       // Plain-text ctxclip output variant.
    ".ctxclip-cache/**", // Future/local ctxclip cache directory, if present.
    // -------------------------------------------------------------------------
    // Local environments and dependency directories
    // -------------------------------------------------------------------------
    ".venv/**",               // Python virtualenv created at the selected root.
    "**/.venv/**",            // Nested Python virtualenvs.
    "venv/**",                // Alternative Python virtualenv name.
    "**/venv/**",             // Nested alternative Python virtualenvs.
    "env/**",                 // Another common Python virtualenv name.
    "**/env/**",              // Nested `env` virtualenvs.
    "node_modules/**",        // Root Node.js dependency tree.
    "**/node_modules/**",     // Nested Node.js dependency trees in monorepos.
    "vendor/**",              // Vendored dependencies at the selected root.
    "**/vendor/**",           // Nested vendored dependency directories.
    "bower_components/**",    // Legacy frontend dependency directory.
    "**/bower_components/**", // Nested legacy frontend dependency directories.
    // -------------------------------------------------------------------------
    // Rust build outputs
    // -------------------------------------------------------------------------
    "target/**",    // Rust/Cargo build output at the selected root.
    "**/target/**", // Nested Cargo build outputs in workspaces/monorepos.
    // -------------------------------------------------------------------------
    // JavaScript/TypeScript framework outputs
    // -------------------------------------------------------------------------
    ".next/**",            // Next.js build/cache directory.
    "**/.next/**",         // Nested Next.js build/cache directories.
    ".nuxt/**",            // Nuxt build/cache directory.
    "**/.nuxt/**",         // Nested Nuxt build/cache directories.
    ".svelte-kit/**",      // SvelteKit generated directory.
    "**/.svelte-kit/**",   // Nested SvelteKit generated directories.
    ".astro/**",           // Astro generated/cache directory.
    "**/.astro/**",        // Nested Astro generated/cache directories.
    ".vite/**",            // Vite cache directory.
    "**/.vite/**",         // Nested Vite cache directories.
    ".parcel-cache/**",    // Parcel cache directory.
    "**/.parcel-cache/**", // Nested Parcel cache directories.
    ".turbo/**",           // Turborepo cache directory.
    "**/.turbo/**",        // Nested Turborepo cache directories.
    ".vercel/**",          // Vercel local/project metadata.
    "**/.vercel/**",       // Nested Vercel metadata.
    ".output/**",          // Nitro/Nuxt generated output.
    "**/.output/**",       // Nested Nitro/Nuxt generated output.
    ".angular/**",         // Angular cache directory.
    "**/.angular/**",      // Nested Angular cache directories.
    // -------------------------------------------------------------------------
    // Generic build/distribution outputs
    // -------------------------------------------------------------------------
    "dist/**",       // Common distribution output directory.
    "**/dist/**",    // Nested distribution output directories.
    "build/**",      // Common build output directory.
    "**/build/**",   // Nested build output directories.
    "out/**",        // Common output directory used by multiple tools.
    "**/out/**",     // Nested output directories.
    "release/**",    // Release artifacts directory.
    "**/release/**", // Nested release artifact directories.
    "debug/**",      // Debug artifacts directory.
    "**/debug/**",   // Nested debug artifact directories.
    "bin/**",        // Compiled binary output directory.
    "**/bin/**",     // Nested compiled binary output directories.
    "obj/**",        // Object/intermediate build directory.
    "**/obj/**",     // Nested object/intermediate build directories.
    "pkg/**",        // Generated package output directory.
    "**/pkg/**",     // Nested package output directories.
    // -------------------------------------------------------------------------
    // General caches
    // -------------------------------------------------------------------------
    ".cache/**",           // Generic cache directory at the selected root.
    "**/.cache/**",        // Nested generic cache directories.
    "cache/**",            // Generic named cache directory.
    "**/cache/**",         // Nested named cache directories.
    ".pytest_cache/**",    // Pytest cache directory.
    "**/.pytest_cache/**", // Nested Pytest cache directories.
    ".mypy_cache/**",      // mypy cache directory.
    "**/.mypy_cache/**",   // Nested mypy cache directories.
    ".ruff_cache/**",      // Ruff cache directory.
    "**/.ruff_cache/**",   // Nested Ruff cache directories.
    ".tox/**",             // tox virtualenv/test cache directory.
    "**/.tox/**",          // Nested tox directories.
    ".nox/**",             // nox virtualenv/test cache directory.
    "**/.nox/**",          // Nested nox directories.
    "__pycache__/**",      // Python bytecode cache directory.
    "**/__pycache__/**",   // Nested Python bytecode cache directories.
    // -------------------------------------------------------------------------
    // Test and coverage output
    // -------------------------------------------------------------------------
    "coverage/**",             // Common coverage output directory.
    "**/coverage/**",          // Nested coverage output directories.
    ".coverage",               // Python coverage data file.
    ".coverage.*",             // Python coverage shard files.
    "htmlcov/**",              // Python coverage HTML output.
    "**/htmlcov/**",           // Nested Python coverage HTML outputs.
    "test-results/**",         // Common test results directory.
    "**/test-results/**",      // Nested test results directories.
    "playwright-report/**",    // Playwright HTML report directory.
    "**/playwright-report/**", // Nested Playwright reports.
    "allure-results/**",       // Allure raw result directory.
    "**/allure-results/**",    // Nested Allure raw result directories.
    "allure-report/**",        // Allure generated report directory.
    "**/allure-report/**",     // Nested Allure generated reports.
    // -------------------------------------------------------------------------
    // IDE/editor local state
    // -------------------------------------------------------------------------
    ".idea/**",      // JetBrains project metadata.
    "**/.idea/**",   // Nested JetBrains metadata.
    ".vscode/**",    // VS Code workspace metadata.
    "**/.vscode/**", // Nested VS Code metadata.
    ".fleet/**",     // JetBrains Fleet metadata.
    "**/.fleet/**",  // Nested Fleet metadata.
    "*.swp",         // Vim swap file.
    "*.swo",         // Vim swap file variant.
    "*~",            // Common editor backup file.
    ".#*",           // Emacs lock file.
    "#*#",           // Emacs autosave file.
    // -------------------------------------------------------------------------
    // OS/local machine noise
    // -------------------------------------------------------------------------
    ".DS_Store",          // macOS Finder metadata.
    "**/.DS_Store",       // Nested macOS Finder metadata.
    "Thumbs.db",          // Windows thumbnail cache.
    "**/Thumbs.db",       // Nested Windows thumbnail cache.
    "desktop.ini",        // Windows folder metadata.
    "**/desktop.ini",     // Nested Windows folder metadata.
    ".Spotlight-V100/**", // macOS Spotlight metadata.
    ".Trashes/**",        // macOS trash metadata on mounted volumes.
    // -------------------------------------------------------------------------
    // Logs, dumps, temporary files
    // -------------------------------------------------------------------------
    "*.log",           // Log files are usually noisy runtime output.
    "*.log.*",         // Rotated log files.
    "*.tmp",           // Temporary files.
    "*.temp",          // Temporary files with long suffix.
    "*.bak",           // Backup files.
    "*.backup",        // Backup files with long suffix.
    "*.old",           // Old backup/version files.
    "*.orig",          // Merge/conflict original files.
    "*.rej",           // Patch reject files.
    "*.pid",           // Runtime PID files.
    "*.seed",          // Runtime seed files.
    "*.dump",          // Generic dumps.
    "*.dmp",           // Crash dumps.
    "*.stackdump",     // Windows/MSYS stack dumps.
    "npm-debug.log*",  // npm debug logs.
    "yarn-debug.log*", // Yarn debug logs.
    "yarn-error.log*", // Yarn error logs.
    "pnpm-debug.log*", // pnpm debug logs.
    // -------------------------------------------------------------------------
    // Lock files
    // -------------------------------------------------------------------------
    "*.lock", // Dependency lock files are often huge/noisy for AI context.
    // -------------------------------------------------------------------------
    // Archives and compressed files
    // -------------------------------------------------------------------------
    "*.zip", // ZIP archive.
    "*.tar", // tar archive.
    "*.gz",  // gzip-compressed file.
    "*.tgz", // gzip-compressed tar archive.
    "*.bz2", // bzip2-compressed file.
    "*.xz",  // xz-compressed file.
    "*.zst", // zstd-compressed file.
    "*.7z",  // 7-Zip archive.
    "*.rar", // RAR archive.
    "*.cab", // Windows cabinet archive.
    "*.iso", // Disk image.
    "*.dmg", // macOS disk image.
    "*.pkg", // Installer/package artifact.
    "*.deb", // Debian package artifact.
    "*.rpm", // RPM package artifact.
    "*.msi", // Windows installer package.
    // -------------------------------------------------------------------------
    // Images and design assets
    // -------------------------------------------------------------------------
    "*.png",    // Raster image.
    "*.jpg",    // Raster image.
    "*.jpeg",   // Raster image.
    "*.gif",    // Raster/animated image.
    "*.webp",   // Web image.
    "*.avif",   // Web image.
    "*.ico",    // Icon file.
    "*.icns",   // macOS icon file.
    "*.bmp",    // Bitmap image.
    "*.tiff",   // TIFF image.
    "*.tif",    // TIFF image.
    "*.psd",    // Photoshop document.
    "*.ai",     // Adobe Illustrator document.
    "*.sketch", // Sketch design file.
    "*.fig",    // Figma export/local artifact.
    "*.xd",     // Adobe XD document.
    // -------------------------------------------------------------------------
    // Audio/video/media
    // -------------------------------------------------------------------------
    "*.mp3",  // Audio file.
    "*.wav",  // Audio file.
    "*.flac", // Audio file.
    "*.aac",  // Audio file.
    "*.ogg",  // Audio file.
    "*.m4a",  // Audio file.
    "*.mp4",  // Video file.
    "*.mov",  // Video file.
    "*.avi",  // Video file.
    "*.mkv",  // Video file.
    "*.webm", // Video file.
    "*.wmv",  // Video file.
    "*.flv",  // Video file.
    // -------------------------------------------------------------------------
    // Fonts
    // -------------------------------------------------------------------------
    "*.ttf",   // TrueType font.
    "*.otf",   // OpenType font.
    "*.woff",  // Web font.
    "*.woff2", // Web font.
    "*.eot",   // Legacy embedded OpenType font.
    // -------------------------------------------------------------------------
    // Compiled binaries, native objects, libraries
    // -------------------------------------------------------------------------
    "*.exe",   // Windows executable.
    "*.dll",   // Windows dynamic library.
    "*.so",    // Linux shared object.
    "*.dylib", // macOS dynamic library.
    "*.a",     // Static library archive.
    "*.lib",   // Windows static/import library.
    "*.o",     // Object file.
    "*.obj",   // Windows object file.
    "*.class", // Java bytecode.
    "*.jar",   // Java archive.
    "*.war",   // Java web archive.
    "*.ear",   // Java enterprise archive.
    "*.pyc",   // Python bytecode.
    "*.pyo",   // Optimized Python bytecode.
    "*.pyd",   // Python extension module on Windows.
    "*.rlib",  // Rust library artifact.
    "*.rmeta", // Rust metadata artifact.
    "*.wasm",  // WebAssembly binary.
    // -------------------------------------------------------------------------
    // Databases and local data stores
    // -------------------------------------------------------------------------
    "*.sqlite",      // SQLite database.
    "*.sqlite3",     // SQLite database.
    "*.db",          // Generic database file.
    "*.db3",         // SQLite/database variant.
    "*.mdb",         // Microsoft Access database.
    "*.accdb",       // Microsoft Access database.
    "*.parquet",     // Columnar data file.
    "*.orc",         // Columnar data file.
    "*.feather",     // Arrow/Feather data file.
    "*.arrow",       // Apache Arrow data file.
    "*.hdf5",        // HDF5 data file.
    "*.h5",          // HDF5 data file.
    "*.npy",         // NumPy binary array.
    "*.npz",         // NumPy compressed arrays.
    "*.pkl",         // Python pickle file.
    "*.pickle",      // Python pickle file.
    "*.safetensors", // ML model tensor file.
    "*.onnx",        // ONNX model file.
    "*.pt",          // PyTorch model/checkpoint.
    "*.pth",         // PyTorch model/checkpoint.
    "*.ckpt",        // ML checkpoint.
    "*.bin",         // Generic binary blob.
    "*.dat",         // Generic data file.
    // -------------------------------------------------------------------------
    // Certificates, keys, secrets-like local artifacts
    // -------------------------------------------------------------------------
    "*.pem", // PEM certificate/private-key material.
    "*.key", // Private-key material.
    "*.p12", // PKCS#12 certificate bundle.
    "*.pfx", // PKCS#12 certificate bundle.
    "*.crt", // Certificate file.
    "*.cer", // Certificate file.
    "*.der", // Binary certificate file.
    // -------------------------------------------------------------------------
    // Minified/generated frontend artifacts
    // -------------------------------------------------------------------------
    "*.min.js",     // Minified JavaScript bundle.
    "*.min.css",    // Minified CSS bundle.
    "*.bundle.js",  // Generated JavaScript bundle.
    "*.bundle.css", // Generated CSS bundle.
    "*.chunk.js",   // Generated JavaScript chunk.
    "*.chunk.css",  // Generated CSS chunk.
    "*.map",        // Source map files are usually large/noisy.
    "*.css.map",    // CSS source map.
    "*.js.map",     // JavaScript source map.
    // -------------------------------------------------------------------------
    // Misc generated artifacts
    // -------------------------------------------------------------------------
    "**/*.rs.bk",        // rustfmt backup files.
    "**/mutants.out/**", // cargo-mutants output directory.
];

/// Parse a comma-separated extension list into a deterministic lowercase vector.
///
/// The same parser is used for source extensions and document extensions, which
/// keeps CLI and `.ctxclip` behavior consistent.
///
/// Accepted examples:
///
/// - `rs,md,toml`
/// - `.rs, .md, .toml`
/// - `PDF,DOCX`
///
/// Rejected examples:
///
/// - empty entries such as `rs,,md`;
/// - glob-like values such as `*.rs`;
/// - path-like values such as `src/rs`.
pub fn parse_extensions(input: &str) -> Result<Vec<String>, String> {
    let mut parsed = BTreeSet::new();

    for raw in input.split(',') {
        let extension = normalize_extension(raw)?;

        if extension.is_empty() {
            return Err("extension list contains an empty entry".to_string());
        }

        if contains_invalid_extension_char(&extension) {
            return Err(format!("invalid extension `{}`", raw.trim()));
        }

        parsed.insert(extension);
    }

    if parsed.is_empty() {
        return Err("extension list cannot be empty".to_string());
    }

    Ok(parsed.into_iter().collect())
}

/// Convert an extension slice into a lookup set.
///
/// This is used by the scanner because membership checks are cheaper and clearer
/// with a set than repeatedly scanning a vector.
pub fn extension_set(extensions: &[String]) -> BTreeSet<String> {
    extensions
        .iter()
        .filter_map(|extension| normalize_extension(extension).ok())
        .filter(|extension| !extension.is_empty())
        .collect()
}

/// Extract the lowercase extension from a normalized path.
///
/// Dotfiles such as `.gitignore` intentionally return `None`. Files such as
/// `.env.local` return `local`, which matches common shell/file-extension
/// behavior and keeps the function simple.
pub fn file_extension(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (_, extension) = name.rsplit_once('.')?;

    if extension.is_empty() || name.starts_with('.') && !name[1..].contains('.') {
        None
    } else {
        Some(extension.to_ascii_lowercase())
    }
}

/// Return whether `path` has an extension contained in `allowed`.
pub fn extension_matches(path: &str, allowed: &BTreeSet<String>) -> bool {
    file_extension(path)
        .map(|extension| allowed.contains(&extension))
        .unwrap_or(false)
}

/// Return whether an extension usually represents a binary/non-direct-text document.
///
/// Text-like document formats such as HTML, CSV, JSON, and XML are deliberately
/// not listed here. When MarkItDown is disabled they can still be read directly
/// as UTF-8 source text. Binary office formats and PDFs, however, should not be
/// read as normal text.
pub fn is_non_text_document_extension(extension: &str) -> bool {
    matches!(
        extension,
        "pdf" | "docx" | "pptx" | "xlsx" | "xls" | "epub" | "rtf" | "odt" | "ods" | "odp"
    )
}

/// Normalize one extension-like value.
///
/// A leading dot is accepted for convenience, so `.rs` and `rs` are equivalent.
fn normalize_extension(input: &str) -> Result<String, String> {
    Ok(input.trim().trim_start_matches('.').to_ascii_lowercase())
}

/// Return whether an extension contains characters that would make it ambiguous.
///
/// Extensions are intentionally plain identifiers, not paths or glob patterns.
/// This keeps `--extensions` clearly distinct from `--include`.
fn contains_invalid_extension_char(extension: &str) -> bool {
    extension
        .chars()
        .any(|ch| matches!(ch, '/' | '\\' | '*' | '?' | '[' | ']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_extensions() {
        assert_eq!(
            parse_extensions("rs, md, .toml").unwrap(),
            vec!["md".to_string(), "rs".to_string(), "toml".to_string()]
        );
    }

    #[test]
    fn parses_extensions_case_insensitively() {
        assert_eq!(
            parse_extensions("PDF, Docx, .MD").unwrap(),
            vec!["docx".to_string(), "md".to_string(), "pdf".to_string()]
        );
    }

    #[test]
    fn rejects_bad_extensions() {
        assert!(parse_extensions("").is_err());
        assert!(parse_extensions("rs,,md").is_err());
        assert!(parse_extensions("src/rs").is_err());
        assert!(parse_extensions("*.rs").is_err());
    }

    #[test]
    fn extension_set_normalizes_values() {
        let set = extension_set(&[".RS".to_string(), "md".to_string()]);

        assert!(set.contains("rs"));
        assert!(set.contains("md"));
    }

    #[test]
    fn detects_file_extensions() {
        assert_eq!(file_extension("src/main.RS").as_deref(), Some("rs"));
        assert_eq!(file_extension(".gitignore"), None);
        assert_eq!(file_extension(".env.local").as_deref(), Some("local"));
        assert_eq!(file_extension("archive.tar.gz").as_deref(), Some("gz"));
    }

    #[test]
    fn matches_allowed_extensions() {
        let allowed = extension_set(&["rs".to_string(), "md".to_string()]);

        assert!(extension_matches("src/main.rs", &allowed));
        assert!(extension_matches("README.md", &allowed));
        assert!(!extension_matches("Cargo.toml", &allowed));
        assert!(!extension_matches(".gitignore", &allowed));
    }

    #[test]
    fn distinguishes_binary_document_extensions_from_text_like_ones() {
        assert!(is_non_text_document_extension("pdf"));
        assert!(is_non_text_document_extension("docx"));
        assert!(is_non_text_document_extension("pptx"));
        assert!(is_non_text_document_extension("xlsx"));

        assert!(!is_non_text_document_extension("html"));
        assert!(!is_non_text_document_extension("csv"));
        assert!(!is_non_text_document_extension("json"));
        assert!(!is_non_text_document_extension("xml"));
    }
}
