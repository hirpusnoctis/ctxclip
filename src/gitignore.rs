//! Git ignore integration.
//!
//! ctxclip delegates Git ignore semantics to the `ignore` crate instead of
//! trying to emulate Git itself.
//!
//! Earlier versions used a tiny custom parser for `.gitignore`. That worked for
//! very simple repositories, but real projects quickly rely on details that are
//! easy to get wrong:
//!
//! - nested `.gitignore` files;
//! - negation rules with `!`;
//! - anchored patterns;
//! - parent ignore files;
//! - `.git/info/exclude`;
//! - global Git excludes.
//!
//! The `ignore` crate is a focused dependency built specifically for fast,
//! correct filesystem walking with ignore rules. It is also the same kind of
//! building block used by tools such as ripgrep, so it gives ctxclip good
//! behavior without pulling in a broad framework.
//!
//! This module deliberately exposes only one small constructor. The scanner gets
//! a configured [`WalkBuilder`] and does not need to know the details of Git
//! ignore behavior.

use std::path::Path;

use ignore::WalkBuilder;

/// Build the filesystem walker used by the scanner.
///
/// `respect_gitignore` controls whether Git ignore sources are enabled:
///
/// - `.gitignore` files in the tree;
/// - parent `.gitignore` files;
/// - `.git/info/exclude`;
/// - global Git ignore rules.
///
/// ctxclip still applies its own default excludes and CLI/config excludes
/// separately. Git ignore support is one layer of filtering, not the whole
/// filtering system.
pub fn walk_builder(root: &Path, respect_gitignore: bool) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);

    configure_baseline(&mut builder);
    configure_git_ignores(&mut builder, respect_gitignore);
    configure_traversal_safety(&mut builder);

    builder
}

/// Configure the walker baseline.
///
/// `ignore::WalkBuilder::standard_filters(true)` would enable a convenient
/// bundle of behaviors, but that bundle includes choices ctxclip does not want
/// to make implicitly. In particular, hidden files are not automatically noise:
///
/// - `.github/workflows/*.yml` can be useful context;
/// - `.env.example` is often intentionally safe documentation;
/// - `.ctxclip` itself may be useful when debugging project context selection;
/// - dotfiles in general can be important config files.
///
/// So we start with standard filters disabled and opt into only the Git-specific
/// ignore sources we actually want.
fn configure_baseline(builder: &mut WalkBuilder) {
    builder.standard_filters(false).hidden(false).ignore(false);
}

/// Configure Git ignore behavior.
///
/// The same boolean is applied to all Git ignore sources so the user-facing
/// option stays simple: `--respect-gitignore` means "use Git's ignore layers",
/// and `--no-respect-gitignore` means "do not".
///
/// `require_git(false)` is important. A folder can contain meaningful
/// `.gitignore` files even when it is copied outside of a Git checkout or when
/// ctxclip is run on a subdirectory. Treating those files as valid rules matches
/// user intent better than requiring a nearby `.git` directory.
fn configure_git_ignores(builder: &mut WalkBuilder, respect_gitignore: bool) {
    builder
        .parents(respect_gitignore)
        .git_ignore(respect_gitignore)
        .git_global(respect_gitignore)
        .git_exclude(respect_gitignore)
        .require_git(false);
}

/// Configure traversal safety and deterministic behavior choices.
///
/// Symbolic links are not followed. That avoids accidental traversal outside the
/// selected root and prevents cycles or surprising huge scans.
///
/// `skip_stdout(true)` protects a common shell pattern:
///
/// ```bash
/// ctxclip --stdout > context.md
/// ```
///
/// If `context.md` is inside the scanned tree, the walker should avoid reading
/// the file that stdout is currently writing to.
fn configure_traversal_safety(builder: &mut WalkBuilder) {
    builder.follow_links(false).skip_stdout(true);
}
