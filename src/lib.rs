#![warn(missing_docs)]

//! Read-only removal plan generation for cleaning directories while keeping specified items.
//!
//! `remove-except` scans beneath a chosen processing root, compares discovered filesystem
//! items against keep patterns and optional modification-time and file-size bounds, and creates an
//! in-memory [`RemovalPlan`].
//! The plan partitions items into kept entries (including required ancestor directories)
//! and deletion targets.
//!
//! # Safety by Design
//!
//! - **Separation of Planning and Deletion**: Planning is strictly read-only.
//!   It records an in-memory plan from entries observed during traversal. The traversal is not
//!   an atomic or protected filesystem snapshot and does not lock or prevent concurrent changes.
//!   It does not create, modify, or delete any files or directories.
//! - **Root Protection**: The processing root itself is never included in the plan,
//!   and filesystem roots (such as `/` on Unix or `C:\` on Windows) are rejected to reduce
//!   the risk of deleting an entire filesystem.
//! - **No Symlink Traversal**: Symbolic links encountered beneath the root are not followed.
//!   Each link is evaluated as an individual leaf item. A root that is itself a symbolic link
//!   is resolved to its target.
//! - **Unambiguous Paths**: The normalized root and every scanned entry path must be
//!   representable as Unicode. Otherwise, planning fails without returning a partial plan.
//!
//! # Pattern Matching Syntax and Semantics
//!
//! [`build_plan`] requires at least one keep pattern. [`build_plan_with_options`] also
//! accepts modification-time and/or file-size ranges without patterns. Multiple patterns
//! use OR, while each range is combined with the pattern condition and other ranges using AND.
//! When either range is present, only matching regular files and their ancestors are kept.
//! If no item directly matches, every observed item is a deletion target.
//!
//! - `*` matches any sequence of non-separator characters within a single directory component.
//! - `?` matches one Unicode scalar value other than a separator. A character class also
//!   matches one Unicode scalar value; combining sequences can therefore require multiple
//!   wildcards.
//! - `**` matches zero or more directory levels.
//! - `[...]` matches one scalar value other than `/`, even when `/` is explicitly listed
//!   or included by a negation or range. POSIX classes such as `[[:alpha:]]` use ASCII
//!   definitions, with Windows case folding also applied.
//! - `{a,b}` matches any of the comma-separated alternatives; alternatives may nest up
//!   to 100 levels.
//! - Without time or size ranges, `.` or `./` keeps everything beneath the root.
//! - Without ranges, a directory path without glob syntax keeps that directory and all of its
//!   contents recursively. Glob syntax is `*`, `?`, `[`, `{`, and `}`; on non-Windows platforms,
//!   `\` is also glob syntax because it escapes the next character. On Windows, `\` is a
//!   path separator.
//! - Without ranges, a glob match keeps the matching item and all required ancestor directories,
//!   but does *not* recursively keep unmatched descendants. For instance, `dir/*` matches
//!   items directly beneath `dir/`, but does not recursively keep unmatched contents of
//!   subdirectories beneath them. Likewise, `dir/**` does not match `dir` itself, and an
//!   escaped name such as `backup[[]2025]` keeps only that directory; append `/**` to keep
//!   its contents.
//! - Relative patterns are resolved relative to the processing root. Absolute patterns must
//!   be under the normalized root, after resolving any root symbolic link. Patterns containing
//!   a `..` component are rejected.
//! - Leading and trailing whitespace in patterns is preserved.
//!
//! # Platform Differences
//!
//! - **Windows**: Path matching uses Unicode simple case folding (non-Turkic), ignoring
//!   per-directory NTFS case-sensitivity settings.
//! - **Ubuntu**: Path matching is strictly case-sensitive. Windows and Ubuntu are the
//!   supported platforms.
//!
//! # Examples
//!
//! ```
//! use remove_except::build_plan;
//! use std::fs::{self, File};
//!
//! let temp_dir = assert_fs::TempDir::new().unwrap();
//! let root = temp_dir.path();
//! fs::create_dir_all(root.join("src")).unwrap();
//! File::create(root.join("src/main.rs")).unwrap();
//! File::create(root.join("notes.txt")).unwrap();
//!
//! // Build a removal plan keeping only files inside `src/`:
//! let plan = build_plan(root, &["src/**".to_owned()])
//!     .expect("valid root and keep patterns");
//!
//! // The plan identifies kept items and ancestors:
//! assert!(plan.keep_items().iter().any(|item| item.relative_path() == "src/main.rs"));
//! assert!(plan.keep_items().iter().any(|item| item.relative_path() == "src"));
//!
//! // Deletion roots identify top-level removal targets:
//! assert!(plan.delete_roots().iter().any(|item| item.relative_path() == "notes.txt"));
//! ```

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use walkdir::WalkDir;

mod error;
mod metadata;
mod model;
mod path;
mod pattern;

pub use error::ValidationError;
use error::{invalid, invalid_with_source};
pub use model::{ItemType, ModifiedRange, PlanOptions, PlannedItem, RemovalPlan, SizeRange};
use path::{display_path, ensure_unicode_path, is_drive_relative_path, is_filesystem_root};
use pattern::compile_patterns;

/// Scans beneath the specified root directory and constructs a [`RemovalPlan`].
///
/// Discovered filesystem entries are evaluated against the provided `patterns`. An item is
/// kept if it matches any pattern (logical OR). When an item is kept, all of its ancestor
/// directories up to `root` are also kept to preserve directory hierarchy.
///
/// # Arguments
///
/// * `root` - Path to the directory to scan. Relative paths are resolved against the current
///   working directory. Filesystem roots (e.g. `/` on Unix, `C:\` on Windows) and Windows
///   drive-relative paths (e.g. `C:foo`) are rejected.
/// * `patterns` - One or more keep patterns. Patterns may be literal relative paths or glob
///   patterns (`*`, `?`, `**`, `[...]`, `{a,b}`; on non-Windows platforms `\` escapes the
///   next character). `?` and a character class each match one Unicode scalar value.
///   Literal directories without glob syntax match recursively; glob matches do not keep
///   unmatched descendants. Relative patterns are resolved relative to `root`. Patterns
///   containing a `..` component are rejected. Absolute patterns must be under the normalized
///   root, after resolving root symbolic links. Leading and trailing whitespace is preserved.
///   See the [crate-level documentation](crate) for matching details.
///
/// # Safety and Behavior
///
/// - **Read-Only**: This function only traverses and reads directory metadata. It does not
///   modify, create, or delete any files.
/// - **No Symlink Traversal**: Symbolic links beneath `root` are treated as individual leaf
///   items and are never followed.
/// - **Root Exclusion**: The `root` directory itself is never included in the plan.
/// - **Unicode Paths**: The normalized root and every scanned entry path must be
///   representable as Unicode, regardless of whether an entry would be kept or deleted.
///   Link targets beneath `root` are not checked because those links are not followed.
/// - **Observed Entries**: The plan contains entries observed during traversal. The traversal
///   is not atomic and does not lock or prevent concurrent filesystem changes. The plan is not
///   refreshed if the filesystem changes after construction. In particular, recursive removal
///   of a planned directory can also remove items added after planning, and the plan does not
///   ensure that paths still identify the same objects.
///
/// # Errors
///
/// Returns an error in the following circumstances (exact error message strings are not part
/// of the stable API contract):
///
/// - **Pattern errors**: `patterns` or an individual pattern is empty, a pattern contains
///   invalid glob syntax, or a pattern escapes `root` (e.g., starts with `../` or resolves
///   to an ancestor).
/// - **Root errors**: `root` cannot be resolved, is not a directory, is a filesystem root,
///   or is a Windows drive-relative path.
/// - **I/O errors**: Directory traversal fails due to filesystem permissions or I/O errors.
/// - **Path encoding errors**: The normalized root or a scanned entry path cannot be
///   represented as Unicode. No partial plan is returned, even if all entries would be kept.
///
/// Pattern and root validation errors carry a [`ValidationError`] that can be detected with
/// [`anyhow::Error::downcast_ref`]. Traversal and path encoding errors do not.
///
/// # Examples
///
/// ```
/// use remove_except::build_plan;
/// use std::fs::{self, File};
///
/// let temp_dir = assert_fs::TempDir::new().unwrap();
/// let root = temp_dir.path();
/// fs::create_dir_all(root.join("docs")).unwrap();
/// File::create(root.join("docs/guide.md")).unwrap();
/// File::create(root.join("temp.log")).unwrap();
///
/// let plan = build_plan(root, &["docs/**".to_owned()])
///     .expect("plan construction should succeed");
///
/// assert_eq!(plan.direct_match_count(), 1);
/// assert!(plan.keep_items().iter().any(|item| item.relative_path() == "docs/guide.md"));
/// assert!(plan.delete_roots().iter().any(|item| item.relative_path() == "temp.log"));
/// ```
pub fn build_plan(root: &Path, patterns: &[String]) -> Result<RemovalPlan> {
    build_plan_with_options(root, patterns, &PlanOptions::default())
}

/// Builds a read-only removal plan with optional modification-time and file-size filtering.
///
/// Patterns are combined with OR. Each specified time or size range is combined with the
/// pattern condition and other ranges using AND. When any range is present, only regular
/// files satisfying every keep condition directly match; their ancestors are retained.
/// An empty pattern list omits the pattern condition, but at least one pattern or range
/// is required. Without ranges, behavior matches [`build_plan`].
///
/// Root and pattern requirements and the safety limitations are the same as for [`build_plan`].
/// A literal directory pattern does not bypass an active range. Time and size ranges use
/// inclusive lower and exclusive upper bounds; size compares logical file lengths in bytes.
/// Required metadata is read only for regular files that match the pattern condition, and a
/// failure to obtain it aborts the entire plan.
///
/// # Errors
///
/// Invalid conditions, roots, and patterns carry [`ValidationError`]; traversal, metadata,
/// and path-encoding failures are runtime errors. No partial plan is returned.
pub fn build_plan_with_options(
    root: &Path,
    patterns: &[String],
    options: &PlanOptions,
) -> Result<RemovalPlan> {
    build_plan_with_metadata(root, patterns, options, metadata::file_metadata)
}

fn build_plan_with_metadata(
    root: &Path,
    patterns: &[String],
    options: &PlanOptions,
    read_metadata: impl FnMut(&Path, bool) -> Result<metadata::FileMetadata>,
) -> Result<RemovalPlan> {
    build_plan_with_walker(
        root,
        patterns,
        options,
        read_metadata,
        is_filesystem_root,
        |path| WalkDir::new(path),
    )
}

fn build_plan_with_walker(
    root: &Path,
    patterns: &[String],
    options: &PlanOptions,
    mut read_metadata: impl FnMut(&Path, bool) -> Result<metadata::FileMetadata>,
    is_root: impl FnOnce(&Path) -> bool,
    walk: impl FnOnce(&Path) -> WalkDir,
) -> Result<RemovalPlan> {
    let has_filter = options.modified_range().is_some() || options.size_range().is_some();
    if patterns.is_empty() && !has_filter {
        return Err(invalid(
            "At least one pattern, modification-time bound, or file-size bound is required",
        ));
    }
    if is_drive_relative_path(&root.to_string_lossy()) {
        return Err(invalid(format!(
            "Drive-relative root paths are not supported: {}",
            root.display()
        )));
    }

    let root = std::fs::canonicalize(root).map_err(|error| {
        invalid_with_source(
            error,
            format!("Failed to resolve root directory: {}", root.display()),
        )
    })?;
    if is_root(&root) {
        return Err(invalid(format!(
            "Filesystem roots cannot be used as processing roots: {}",
            root.display()
        )));
    }
    if !root.is_dir() {
        return Err(invalid(format!(
            "Root path is not a directory: {}",
            root.display()
        )));
    }

    ensure_unicode_path(&root)?;
    let compiled_patterns = if patterns.is_empty() {
        None
    } else {
        Some(compile_patterns(&root, patterns)?)
    };
    let mut entries = Vec::new();
    // WalkDir yields entries depth-first, so retain indices of the current item's ancestors.
    let mut directory_stack = Vec::new();
    let mut direct_match_count = 0;

    for entry in walk(&root).follow_links(false).min_depth(1) {
        let entry = entry.with_context(|| "Failed to walk root directory")?;
        let depth = entry.depth();
        directory_stack.truncate(depth.saturating_sub(1));
        // Parents are visited before children, so a parent's index is always smaller.
        let parent_index = directory_stack.last().copied();
        let file_type = entry.file_type();
        let path = entry.path().to_path_buf();
        ensure_unicode_path(&path)?;
        let relative = path
            .strip_prefix(&root)
            .context("Walked path escaped the root directory")?;
        let relative_path = display_path(relative);
        let pattern_matched = compiled_patterns
            .as_ref()
            .is_none_or(|patterns| patterns.matches(&relative_path));
        let matched = if has_filter {
            if pattern_matched && file_type.is_file() {
                let metadata = read_metadata(&path, options.modified_range().is_some())?;
                let modified_matches = if let Some(range) = options.modified_range() {
                    range.contains(metadata.modified.context(
                        "Required modification time was not returned by the metadata reader",
                    )?)
                } else {
                    true
                };
                let size_matches = options
                    .size_range()
                    .is_none_or(|range| range.contains(metadata.size));
                modified_matches && size_matches
            } else {
                false
            }
        } else {
            pattern_matched
        };

        if matched {
            direct_match_count += 1;
        }

        let item_type = if file_type.is_symlink() {
            ItemType::Symlink
        } else if file_type.is_dir() {
            ItemType::Directory
        } else {
            ItemType::File
        };
        let item_index = entries.len();
        entries.push(IndexedItem {
            item: PlannedItem {
                path,
                relative_path,
                item_type,
            },
            parent_index,
            keep: matched,
            is_delete_root: false,
        });
        if item_type == ItemType::Directory {
            directory_stack.push(item_index);
        }
    }

    Ok(finalize_plan(
        root,
        direct_match_count,
        options.modified_range().cloned(),
        options.size_range().cloned(),
        entries,
    ))
}

/// Derives kept ancestors and top-level deletion items from recorded parent indices.
fn finalize_plan(
    root: PathBuf,
    direct_match_count: usize,
    modified_range: Option<ModifiedRange>,
    size_range: Option<SizeRange>,
    mut entries: Vec<IndexedItem>,
) -> RemovalPlan {
    // Children follow parents, so walk in reverse to propagate keep state to ancestors.
    for index in (0..entries.len()).rev() {
        if entries[index].keep
            && let Some(parent_index) = entries[index].parent_index
        {
            entries[parent_index].keep = true;
        }
    }

    // An unkept item is a deletion root when its parent is kept or is the processing root.
    for index in 0..entries.len() {
        let parent_is_kept = entries[index]
            .parent_index
            .is_none_or(|parent_index| entries[parent_index].keep);
        entries[index].is_delete_root = !entries[index].keep && parent_is_kept;
    }

    entries.sort_unstable_by(|left, right| left.item.relative_path.cmp(&right.item.relative_path));
    let mut keep_items = Vec::new();
    let mut delete_items = Vec::new();
    let mut delete_roots = Vec::new();
    for entry in entries {
        if entry.keep {
            keep_items.push(entry.item);
        } else {
            if entry.is_delete_root {
                delete_roots.push(entry.item.clone());
            }
            delete_items.push(entry.item);
        }
    }

    RemovalPlan {
        root,
        direct_match_count,
        modified_range,
        size_range,
        keep_items,
        delete_items,
        delete_roots,
    }
}

/// Data used to derive kept ancestors and top-level deletion items from traversal order.
struct IndexedItem {
    /// The item included in the public plan.
    item: PlannedItem,
    /// Index of the parent directory in traversal order, unless directly under the root.
    parent_index: Option<usize>,
    /// Initialized from direct matches and propagated to their ancestors.
    keep: bool,
    /// True when this is a top-level item passed to the deletion routine.
    is_delete_root: bool,
}

#[cfg(test)]
mod tests {
    use super::ItemType;
    use assert_fs::prelude::*;

    fn file_metadata(
        size: u64,
        modified: Option<std::time::SystemTime>,
    ) -> super::metadata::FileMetadata {
        super::metadata::FileMetadata { size, modified }
    }

    #[test]
    fn filesystem_root_rejection_precedes_walker_creation() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("sentinel.txt").write_str("sentinel").unwrap();
        let canonical = std::fs::canonicalize(temp.path()).unwrap();
        let error = super::build_plan_with_walker(
            temp.path(),
            &["keep.txt".to_owned()],
            &super::PlanOptions::default(),
            |_, _| panic!("metadata must not be read"),
            |root| {
                assert_eq!(root, canonical);
                true
            },
            |_| panic!("walker must not be created for a filesystem root"),
        )
        .unwrap_err();
        assert!(error.downcast_ref::<super::ValidationError>().is_some());
        assert!(error.to_string().contains("Filesystem roots"));
        temp.child("sentinel.txt").assert("sentinel");
    }

    #[cfg(any(windows, unix))]
    #[test]
    fn real_filesystem_root_is_normalized_and_rejected_before_walking() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("sentinel.txt").write_str("sentinel").unwrap();

        #[cfg(unix)]
        let root = std::path::PathBuf::from("/");
        #[cfg(windows)]
        let root = {
            use std::path::{Component, Prefix};

            let fixture = std::fs::canonicalize(temp.path())
                .expect("temporary fixture path must be canonicalizable");
            let mut components = fixture.components();
            let drive = match (components.next(), components.next()) {
                (Some(Component::Prefix(prefix)), Some(Component::RootDir)) => {
                    match prefix.kind() {
                        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
                        other => panic!("temporary fixture must be on a drive, not {other:?}"),
                    }
                }
                _ => panic!("temporary fixture must have an absolute drive path: {fixture:?}"),
            };
            std::path::PathBuf::from(format!("{}:\\", char::from(drive)))
        };
        let input = root.join(".");
        let expected =
            std::fs::canonicalize(&input).expect("filesystem root must be canonicalizable");
        let mut checked_roots = Vec::new();
        let mut walks = 0;
        let result = super::build_plan_with_walker(
            &input,
            &["keep.txt".to_owned()],
            &super::PlanOptions::default(),
            |_, _| panic!("metadata must not be read"),
            |path| {
                checked_roots.push(path.to_path_buf());
                super::is_filesystem_root(path)
            },
            |_| {
                walks += 1;
                walkdir::WalkDir::new(temp.path())
            },
        );

        assert_eq!(walks, 0, "walker must not be called for a filesystem root");
        assert_eq!(checked_roots.len(), 1, "root must be checked once");
        assert_eq!(checked_roots[0].as_os_str(), expected.as_os_str());
        let error = result.expect_err("filesystem root must be rejected");
        assert!(error.downcast_ref::<super::ValidationError>().is_some());
        assert!(
            error
                .to_string()
                .starts_with("Filesystem roots cannot be used as processing roots:")
        );
        temp.child("sentinel.txt").assert("sentinel");
    }

    #[test]
    fn accepted_root_starts_walker_and_builds_plan() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let canonical = std::fs::canonicalize(temp.path()).unwrap();
        let mut walks = 0;
        let plan = super::build_plan_with_walker(
            temp.path(),
            &["keep.txt".to_owned()],
            &super::PlanOptions::default(),
            |_, _| panic!("metadata must not be read"),
            super::is_filesystem_root,
            |root| {
                assert_eq!(root, canonical);
                walks += 1;
                walkdir::WalkDir::new(&canonical)
            },
        )
        .unwrap();
        assert_eq!(walks, 1);
        assert_eq!(plan.direct_match_count(), 1);
        assert_eq!(plan.keep_items()[0].relative_path(), "keep.txt");
        assert_eq!(plan.delete_items()[0].relative_path(), "remove.txt");
        assert_eq!(plan.delete_roots()[0].relative_path(), "remove.txt");
        temp.child("keep.txt").assert("keep");
        temp.child("remove.txt").assert("remove");
    }

    #[test]
    fn modification_time_is_requested_only_for_pattern_matching_regular_files() {
        use super::{ModifiedRange, PlanOptions, build_plan_with_metadata};
        use std::time::{Duration, SystemTime};

        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("folder/selected.txt")
            .write_str("selected")
            .unwrap();
        temp.child("folder/other.txt").write_str("other").unwrap();
        let options =
            PlanOptions::new(ModifiedRange::new(Some(SystemTime::UNIX_EPOCH), None).unwrap());
        let mut observed = Vec::new();
        let plan = build_plan_with_metadata(
            temp.path(),
            &["folder/selected.txt".to_owned()],
            &options,
            |path, read_modified| {
                assert!(read_modified);
                observed.push(path.file_name().unwrap().to_owned());
                Ok(file_metadata(
                    8,
                    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                ))
            },
        )
        .unwrap();
        assert_eq!(observed, [std::ffi::OsString::from("selected.txt")]);
        assert_eq!(plan.direct_match_count(), 1);
        let mut observed = Vec::new();
        let plan = build_plan_with_metadata(
            temp.path(),
            &[".".to_owned()],
            &options,
            |path, read_modified| {
                assert!(read_modified);
                observed.push(path.file_name().unwrap().to_owned());
                Ok(file_metadata(
                    8,
                    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
                ))
            },
        )
        .unwrap();
        observed.sort();
        assert_eq!(
            observed,
            [
                std::ffi::OsString::from("other.txt"),
                std::ffi::OsString::from("selected.txt")
            ]
        );
        assert_eq!(plan.direct_match_count(), 2);
        let error = build_plan_with_metadata(
            temp.path(),
            &["folder/selected.txt".to_owned()],
            &options,
            |_, _| Err(anyhow::anyhow!("injected metadata failure")),
        )
        .unwrap_err();
        assert!(error.to_string().contains("injected metadata failure"));
        assert!(error.downcast_ref::<super::ValidationError>().is_none());
        temp.child("folder/selected.txt").assert("selected");
        temp.child("folder/other.txt").assert("other");
        build_plan_with_metadata(
            temp.path(),
            &[".".to_owned()],
            &PlanOptions::default(),
            |_, _| panic!("metadata must not be read without a time or size condition"),
        )
        .unwrap();
    }

    #[test]
    fn size_only_reads_metadata_for_matching_regular_files_without_mtime() {
        use super::{PlanOptions, SizeRange, build_plan_with_metadata};

        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("selected.txt").write_str("selected").unwrap();
        temp.child("other.txt").write_str("other").unwrap();
        let options =
            PlanOptions::default().with_size_range(SizeRange::new(Some(8), None).unwrap());
        let mut observed = Vec::new();
        let plan = build_plan_with_metadata(
            temp.path(),
            &["selected.txt".to_owned()],
            &options,
            |path, read_modified| {
                assert!(!read_modified);
                observed.push(path.file_name().unwrap().to_owned());
                Ok(file_metadata(8, None))
            },
        )
        .unwrap();
        assert_eq!(observed, [std::ffi::OsString::from("selected.txt")]);
        assert_eq!(plan.direct_match_count(), 1);
        assert_eq!(plan.size_range(), options.size_range());
    }

    #[test]
    fn size_filter_does_not_match_directories_or_follow_symlinks() {
        use super::{PlanOptions, SizeRange, build_plan_with_metadata};

        let temp = assert_fs::TempDir::new().unwrap();
        let outside = assert_fs::TempDir::new().unwrap();
        let target = outside.child("target.txt");
        target.write_str("target").unwrap();
        temp.child("empty").create_dir_all().unwrap();
        let link = temp.path().join("link");
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(target.path(), &link);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file(target.path(), &link);
        link_result.expect("creating the symbolic-link fixture is required for this test");

        let options =
            PlanOptions::default().with_size_range(SizeRange::new(Some(0), None).unwrap());
        let plan = build_plan_with_metadata(temp.path(), &[".".to_owned()], &options, |_, _| {
            panic!("metadata must not be read for directories or symlinks")
        })
        .unwrap();
        assert_eq!(plan.direct_match_count(), 0);
        assert_eq!(
            plan.delete_items()
                .iter()
                .map(|item| (item.relative_path(), item.item_type()))
                .collect::<Vec<_>>(),
            [("empty", ItemType::Directory), ("link", ItemType::Symlink)]
        );
        target.assert("target");
    }

    #[test]
    fn combined_ranges_read_metadata_once_per_matching_regular_file() {
        use super::{ModifiedRange, PlanOptions, SizeRange, build_plan_with_metadata};
        use std::time::SystemTime;

        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("file.txt").write_str("data").unwrap();
        let options =
            PlanOptions::new(ModifiedRange::new(Some(SystemTime::UNIX_EPOCH), None).unwrap())
                .with_size_range(SizeRange::new(Some(4), None).unwrap());
        let mut calls = 0;
        let plan = build_plan_with_metadata(temp.path(), &[], &options, |_, read_modified| {
            calls += 1;
            assert!(read_modified);
            Ok(file_metadata(4, Some(SystemTime::UNIX_EPOCH)))
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(plan.direct_match_count(), 1);
    }

    #[test]
    fn modification_time_is_not_requested_for_a_matching_symlink() {
        use super::{ModifiedRange, PlanOptions, build_plan_with_metadata};
        use std::time::SystemTime;

        let temp = assert_fs::TempDir::new().unwrap();
        let target = temp.child("target.txt");
        target.write_str("target").unwrap();
        let link = temp.path().join("link");
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(target.path(), &link);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file(target.path(), &link);
        link_result.expect("creating the symbolic-link fixture is required for this test");
        let options =
            PlanOptions::new(ModifiedRange::new(Some(SystemTime::UNIX_EPOCH), None).unwrap());
        let plan = build_plan_with_metadata(temp.path(), &["link".to_owned()], &options, |_, _| {
            panic!("metadata must not be read for a symlink")
        })
        .unwrap();
        assert_eq!(plan.direct_match_count(), 0);
    }
}
