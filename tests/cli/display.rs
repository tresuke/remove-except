use super::*;
use assert_fs::prelude::*;

#[test]
// Verify dry-run lists kept items and deletion targets without modifying files.
fn dry_run_lists_items_without_removing_them() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("PREVIEW ONLY  Nothing will be removed"));
    assert!(output.contains("Items to keep (1):"));
    assert!(output.contains("keep.txt"));
    assert!(output.contains("Items to delete (1):"));
    assert!(output.contains("remove.txt"));
    temp.child("remove.txt").assert("remove");
}

#[cfg(unix)]
#[test]
fn preview_escapes_control_characters_in_paths() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    std::fs::write(temp.path().join("bad\n\u{1b}[31mname.txt"), "remove").unwrap();

    for layout in [None, Some("flat")] {
        let mut command = Command::cargo_bin("remove-except").unwrap();
        command.current_dir(temp.path()).arg("--dry-run");
        if let Some(layout) = layout {
            command.args(["--layout", layout]);
        }
        let output = command
            .arg("keep.txt")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let output = String::from_utf8_lossy(&output);

        assert!(!output.contains('\u{1b}'));
        assert!(!output.contains("bad\n"));
        assert!(output.contains(r"bad\n\u{1b}[31mname.txt"));
    }
}

#[cfg(unix)]
#[test]
fn tree_and_flat_paths_distinguish_controls_from_literal_escapes() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    std::fs::write(temp.path().join("a\u{202e}b"), "control").unwrap();
    std::fs::write(temp.path().join(r"a\u{202e}b"), "literal").unwrap();

    for layout in [None, Some("flat")] {
        let mut command = Command::cargo_bin("remove-except").unwrap();
        command
            .current_dir(temp.path())
            .args(["--dry-run", "--pager", "never"]);
        if let Some(layout) = layout {
            command.args(["--layout", layout]);
        }
        let output = command
            .arg("keep.txt")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let output = String::from_utf8_lossy(&output);

        assert!(output.contains(r"a\u{202e}b"));
        assert!(output.contains(r"a\\u{202e}b"));
        assert!(!output.contains('\u{202e}'));
    }
}

#[test]
// Verify default tree output sorts by relative path and does not show deletion-root markers.
fn default_display_sorts_by_relative_path_and_marks_kept_parents_without_root_tags() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("0-file.txt").write_str("remove").unwrap();
    temp.child("alpha/nested.txt").write_str("remove").unwrap();
    temp.child("beta/nested.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("Items to delete (5):"));
    assert!(output.contains("Markers: / directory; @ symlink; + kept parent."));
    assert_eq!(output.matches("Markers:").count(), 1);
    assert!(output.contains("├── 0-file.txt"));
    assert!(output.contains("├── alpha/"));
    assert!(output.contains("│   └── nested.txt"));
    assert!(output.contains("└── beta/"));
    assert!(output.find("0-file.txt").unwrap() < output.find("├── alpha/").unwrap());
    assert!(!output.contains("!"));
    assert!(!output.contains("[Directory]"));
    assert!(!output.contains("[File]"));
    assert!(!output.contains("[DELETE ROOT]"));
    temp.child("alpha/nested.txt").assert("remove");
}

#[test]
// Verify tree ordering keeps each directory subtree contiguous when sibling names share prefixes.
fn tree_display_groups_directory_subtrees_before_prefix_siblings() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("a/child.txt").write_str("remove").unwrap();
    temp.child("a.txt").write_str("remove").unwrap();
    temp.child("a-b.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    let tree = output.split("Items to delete (4):\n").nth(1).unwrap();
    let directory = tree.find("├── a/").unwrap();
    let child = tree.find("│   └── child.txt").unwrap();
    let hyphen_sibling = tree.find("├── a-b.txt").unwrap();
    let dot_sibling = tree.find("└── a.txt").unwrap();
    assert!(directory < child && child < hyphen_sibling && hyphen_sibling < dot_sibling);
    assert_eq!(tree.matches("a/").count(), 1);
    assert!(!tree.contains("a/+"));
    temp.child("a/child.txt").assert("remove");
    temp.child("a.txt").assert("remove");
    temp.child("a-b.txt").assert("remove");
}

#[test]
fn tree_display_groups_kept_parents_and_preserves_flat_and_json_order() {
    let temp = assert_fs::TempDir::new().unwrap();
    for (name, content) in [
        ("a/keep.txt", "keep"),
        ("a/remove.txt", "remove"),
        ("a b.txt", "space"),
        ("a-b.txt", "hyphen"),
        ("a.txt", "dot"),
    ] {
        temp.child(name).write_str(content).unwrap();
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--pager", "never", "a/keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8_lossy(&output);
    let keep = output
        .split("Items to keep (2):\n")
        .nth(1)
        .unwrap()
        .split("Items to delete")
        .next()
        .unwrap();
    assert!(keep.contains("└── a/\n    └── keep.txt"));
    assert_eq!(keep.matches("a/").count(), 1);
    let delete = output.split("Items to delete (4):\n").nth(1).unwrap();
    let expected = [
        "├── a/+",
        "│   └── remove.txt",
        "├── a b.txt",
        "├── a-b.txt",
        "└── a.txt",
    ];
    let positions: Vec<_> = expected
        .iter()
        .map(|line| delete.find(line).unwrap())
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(delete.matches("a/+").count(), 1);

    let flat = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--layout", "flat", "a/keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let flat = String::from_utf8_lossy(&flat);
    let flat = flat.split("Items to delete (4):\n").nth(1).unwrap();
    let paths = ["a b.txt", "a-b.txt", "a.txt", "a/remove.txt"];
    let positions: Vec<_> = paths.iter().map(|path| flat.find(path).unwrap()).collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(!flat.contains("a/+"));

    let json = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json", "a/keep.txt"])
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&json);
    assert_eq!(relative_paths(&plan, "keep_items"), ["a", "a/keep.txt"]);
    assert_eq!(relative_paths(&plan, "delete_items"), paths);
    assert_eq!(relative_paths(&plan, "delete_roots"), paths);
    for (name, content) in [
        ("a/keep.txt", "keep"),
        ("a/remove.txt", "remove"),
        ("a b.txt", "space"),
        ("a-b.txt", "hyphen"),
        ("a.txt", "dot"),
    ] {
        temp.child(name).assert(content);
    }
}

#[test]
// Verify --layout flat displays relative paths instead of a tree.
fn flat_option_displays_relative_paths_instead_of_a_tree() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("nested/remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--layout", "flat", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("RelativePath"));
    assert!(
        output
            .lines()
            .any(|line| { line.contains("Directory") && line.ends_with("nested/") })
    );
    assert!(output.contains("nested/remove.txt"));
    assert!(output.contains("Markers: / directory; @ symlink."));
    assert!(!output.contains("└──"));
    assert!(!output.contains('\u{1b}'));
}

#[test]
// Verify --sort-by-type groups items by type and sorts paths within each type.
fn flat_type_sort_groups_types_and_sorts_paths_within_each_type() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("0-file.txt").write_str("remove").unwrap();
    temp.child("y-file.txt").write_str("remove").unwrap();
    temp.child("x-file.txt").write_str("remove").unwrap();
    temp.child("z-dir/remove.txt").write_str("remove").unwrap();

    let default_output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--layout", "flat", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let default_output = String::from_utf8_lossy(&default_output);
    assert!(default_output.find("0-file.txt").unwrap() < default_output.find("z-dir/").unwrap());

    let sorted_output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--layout",
            "flat",
            "--sort-by-type",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let sorted_output = String::from_utf8_lossy(&sorted_output);
    let delete_section = sorted_output.split("Items to delete").nth(1).unwrap();
    assert!(delete_section.find("Directory").unwrap() < delete_section.find("File").unwrap());
    assert!(
        delete_section.find("x-file.txt").unwrap() < delete_section.find("y-file.txt").unwrap()
    );
    assert!(
        delete_section.find("y-file.txt").unwrap()
            < delete_section.find("z-dir/remove.txt").unwrap()
    );
}

#[test]
// Verify --sort-by-type places symbolic links after files.
fn flat_type_sort_places_symlinks_after_files() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("z-file.txt").write_str("remove").unwrap();
    let target = temp.path().join("keep.txt");
    let link = temp.path().join("a-link");

    #[cfg(unix)]
    let link_result = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let link_result = std::os::windows::fs::symlink_file(&target, &link);

    if !support::symlink_fixture_available(link_result, "flat symlink sort test") {
        return;
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--layout",
            "flat",
            "--sort-by-type",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8_lossy(&output);
    let delete_section = output.split("Items to delete").nth(1).unwrap();
    assert!(delete_section.find("File").unwrap() < delete_section.find("Symlink").unwrap());
    assert!(delete_section.contains("a-link@"));
}

#[test]
// Verify --sort-by-type is rejected with tree layout.
fn flat_type_sort_requires_flat_option() {
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .args(["--dry-run", "--sort-by-type", "keep.txt"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("--layout flat"));
    assert!(output.contains("Usage:"));
}

#[test]
// Verify help documents the choices and defaults for --layout and --summary.
fn help_documents_layout_and_summary_options() {
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8_lossy(&output);

    assert!(output.contains("[KEEP_PATTERN]..."));
    assert!(output.contains("--layout <LAYOUT>"));
    assert!(output.contains("[default: tree]"));
    assert!(output.contains("--summary <SECTION>"));
    assert!(output.contains("keep, delete, or both"));
    let normalized = output.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(output.contains("Output details:"));
    assert!(normalized.contains("kept parent directories in the delete tree green"));
    assert!(normalized.contains("Flat has no kept-parent marker"));
    assert!(normalized.contains("PREVIEW ONLY (cyan)"));
    assert!(!output.contains('\u{1b}'));
}

#[test]
fn replaced_display_options_are_rejected() {
    for obsolete_option in [
        "--flat",
        "--keep-summary",
        "--delete-summary",
        "--summary-only",
    ] {
        Command::cargo_bin("remove-except")
            .unwrap()
            .args([obsolete_option, "keep.txt"])
            .assert()
            .failure();
    }
}

#[test]
// Verify tree output marks a kept parent directory that contains a deletion target.
fn tree_display_labels_retained_parent_for_delete_child() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("group/keep.txt").write_str("keep").unwrap();
    temp.child("group/remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "group/keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("└── group/+"));
    assert!(output.contains("    └── remove.txt"));
    assert!(!output.contains('\u{1b}'));
    temp.child("group/remove.txt").assert("remove");
}

#[test]
// Verify --summary keep omits only kept-item paths and preserves the deletion list.
fn keep_summary_hides_only_keep_paths() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--summary", "keep", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("KEEP:"));
    assert!(output.contains("1 kept item (including required ancestors)"));
    assert!(output.contains("1 direct pattern match"));
    assert!(!output.contains("keep.txt"));
    assert!(output.contains("Items to delete (1):"));
    assert!(output.contains("remove.txt"));
    assert!(!output.contains('\u{1b}'));
}

#[test]
// Verify --summary delete omits only deletion-target paths and preserves the keep list.
fn delete_summary_hides_only_delete_paths() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--summary", "delete", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("Items to keep (1):"));
    assert!(output.contains("keep.txt"));
    assert!(output.contains("DELETE:"));
    assert!(output.contains("1 deletion item; 1 top-level deletion operation"));
    assert!(!output.contains("remove.txt"));
}

#[test]
// Verify --summary both replaces both path sections with counts and keeps files in a dry run.
fn summary_both_shows_counts_for_both_sections() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--summary", "both", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let summary_output = String::from_utf8_lossy(&output);
    assert!(summary_output.contains("KEEP:"));
    assert!(summary_output.contains("DELETE:"));
    assert!(summary_output.contains("Summary sections omit paths."));
    assert!(!summary_output.contains("Items to keep"));
    assert!(!summary_output.contains("Items to delete"));
    temp.child("remove.txt").assert("remove");
}

#[test]
// Verify -n previews the plan like --dry-run without deleting anything.
fn short_dry_run_option_previews_without_deleting_items() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["-n", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    assert!(String::from_utf8_lossy(&output).contains("remove.txt"));
    temp.child("remove.txt").assert("remove");
}
#[test]
fn preview_escapes_bidirectional_controls_in_tree_and_flat_paths() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.path().join("root\u{202e}");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("keep.txt"), "keep").unwrap();
    let path = "a\u{202e}b.txt";
    std::fs::write(root.join(path), "remove").unwrap();

    for layout in [None, Some("flat")] {
        let mut command = Command::cargo_bin("remove-except").unwrap();
        command
            .current_dir(&root)
            .args(["--dry-run", "--pager", "never"]);
        if let Some(layout) = layout {
            command.args(["--layout", layout]);
        }
        let output = command
            .arg("keep.txt")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let output = String::from_utf8_lossy(&output);

        assert!(output.contains(r"a\u{202e}b.txt"));
        assert!(!output.contains('\u{202e}'));
        assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), "remove");
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(&root)
        .args(["--pager", "never", "keep.txt"])
        .write_stdin("n\n")
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.contains(r"a\u{202e}b.txt"));
    assert!(stderr.contains(r"root\u{202e}"));
    assert!(!stdout.contains('\u{202e}'));
    assert!(!stderr.contains('\u{202e}'));
    assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), "remove");
}
