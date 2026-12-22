use std::fs;
use std::path::Path;

use anyhow::Result;
use remove_except::{ItemType, PlannedItem};

use super::paths::escape_terminal_text;

/// Executes top-level deletion operations in order and stops at the first failure.
///
/// A failed recursive operation may already have removed descendants; no rollback is attempted.
/// The caller must complete plan validation and any required confirmation before invoking this.
pub(super) fn execute(
    delete_roots: &[PlannedItem],
    mut report: impl FnMut(&str) -> std::io::Result<()>,
    mut remove: impl FnMut(&PlannedItem) -> std::io::Result<()>,
) -> Result<()> {
    let total = delete_roots.len();
    for (index, item) in delete_roots.iter().enumerate() {
        if let Err(deletion_error) = remove(item) {
            let completed = index;
            let failed = 1;
            let not_started = total - completed - failed;
            let path = item.path().to_string_lossy().into_owned();
            let partial_removal_note = if item.item_type() == ItemType::Directory {
                "; the failed recursive directory removal may already have removed descendants"
            } else {
                ""
            };
            let summary = format!(
                "Deletion stopped: {completed} completed, {failed} failed, and {not_started} not started of {total} top-level operations; failed target: {path}{partial_removal_note}."
            );
            let context = match report(&escape_terminal_text(&summary)) {
                Ok(()) => format!("Failed to remove {path}"),
                Err(report_error) => format!(
                    "Failed to remove {path}; also failed to write the deletion failure report: {report_error}. {summary}"
                ),
            };
            return Err(anyhow::Error::new(deletion_error).context(context));
        }
    }

    Ok(())
}

pub(super) fn remove_item(item: &PlannedItem) -> std::io::Result<()> {
    match item.item_type() {
        ItemType::Directory => fs::remove_dir_all(item.path()),
        ItemType::File | ItemType::Symlink => remove_file_or_directory_link(item.path()),
    }
}

#[cfg(windows)]
fn remove_file_or_directory_link(path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::FileTypeExt;

    // Windows requires remove_dir for directory links; symlink_metadata inspects the link itself.
    let file_type = fs::symlink_metadata(path)?.file_type();
    if file_type.is_dir() || file_type.is_symlink_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn remove_file_or_directory_link(path: &Path) -> std::io::Result<()> {
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::execute;
    use assert_fs::prelude::*;
    use remove_except::{PlanOptions, build_plan_with_options};
    use std::io::{self, Write};

    #[test]
    fn deletion_failure_reports_top_level_operation_counts_and_stops() {
        for failing_index in [0, 1, 2] {
            let temp = assert_fs::TempDir::new().unwrap();
            temp.child("keep.txt").write_str("keep").unwrap();
            for name in ["a-remove.txt", "b-remove.txt", "c-remove.txt"] {
                temp.child(name).write_str("remove").unwrap();
            }
            let plan = build_plan_with_options(
                temp.path(),
                &["keep.txt".to_owned()],
                &PlanOptions::default(),
            )
            .unwrap();
            assert_eq!(plan.delete_roots().len(), 3);

            let mut attempted = Vec::new();
            let mut report = Vec::new();
            let error = execute(
                plan.delete_roots(),
                |summary| writeln!(report, "{summary}"),
                |item| {
                    let name = item
                        .path()
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    attempted.push(name);
                    if attempted.len() - 1 == failing_index {
                        Err(io::Error::other("injected deletion failure"))
                    } else {
                        Ok(())
                    }
                },
            )
            .unwrap_err();

            let expected_completed = failing_index;
            let expected_not_started = 2 - failing_index;
            let report = String::from_utf8(report).unwrap();
            assert!(report.contains(&format!(
                "{expected_completed} completed, 1 failed, and {expected_not_started} not started of 3 top-level operations"
            )));
            assert_eq!(attempted.len(), failing_index + 1);
            assert!(error.to_string().contains(&attempted[failing_index]));
            assert!(
                error
                    .chain()
                    .any(|cause| cause.to_string() == "injected deletion failure")
            );
            for name in ["a-remove.txt", "b-remove.txt", "c-remove.txt"] {
                temp.child(name).assert("remove");
            }
        }
    }

    #[test]
    fn failed_recursive_removal_warns_that_descendants_may_be_partly_removed() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove/nested/item.txt")
            .write_str("remove")
            .unwrap();
        let plan = build_plan_with_options(
            temp.path(),
            &["keep.txt".to_owned()],
            &PlanOptions::default(),
        )
        .unwrap();
        assert_eq!(plan.delete_roots().len(), 1);

        let mut report = Vec::new();
        execute(
            plan.delete_roots(),
            |summary| writeln!(report, "{summary}"),
            |_| Err(io::Error::other("injected recursive deletion failure")),
        )
        .unwrap_err();

        let report = String::from_utf8(report).unwrap();
        assert!(
            report.contains(
                "failed recursive directory removal may already have removed descendants"
            )
        );
        assert!(!report.contains("descendants removed:"));
        temp.child("remove/nested/item.txt").assert("remove");
    }

    #[test]
    fn failure_report_write_error_does_not_hide_deletion_error() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let plan = build_plan_with_options(
            temp.path(),
            &["keep.txt".to_owned()],
            &PlanOptions::default(),
        )
        .unwrap();
        let error = execute(
            plan.delete_roots(),
            |_| Err(io::Error::other("injected report write failure")),
            |_| Err(io::Error::other("original deletion failure")),
        )
        .unwrap_err();

        let full_error = format!("{error:#}");
        assert!(full_error.contains("Failed to remove"));
        assert!(full_error.contains("injected report write failure"));
        assert!(
            error
                .chain()
                .any(|cause| cause.to_string() == "original deletion failure")
        );
        temp.child("remove.txt").assert("remove");
    }

    #[test]
    fn deletion_failure_escapes_path_in_immediate_and_final_diagnostics() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        #[cfg(unix)]
        let name = "bad\n\u{202e}.txt";
        #[cfg(windows)]
        let name = "bad\u{202e}.txt";
        let target = temp.path().join(name);
        std::fs::write(&target, "remove").unwrap();
        let plan = build_plan_with_options(
            temp.path(),
            &["keep.txt".to_owned()],
            &PlanOptions::default(),
        )
        .unwrap();
        let mut report = Vec::new();
        let error = execute(
            plan.delete_roots(),
            |summary| writeln!(report, "{summary}"),
            |_| Err(io::Error::other("injected deletion failure")),
        )
        .unwrap_err();

        let report = String::from_utf8(report).unwrap();
        assert!(report.contains(&super::escape_terminal_text(name)));
        assert!(!report.contains('\u{202e}'));
        #[cfg(unix)]
        assert!(!report.contains("bad\n"));

        let diagnostic = super::super::error::format_anyhow_diagnostic(&error);
        assert!(diagnostic.contains(&super::escape_terminal_text(name)));
        assert!(!diagnostic.contains('\u{202e}'));
        assert!(diagnostic.contains("injected deletion failure"));
    }
}
