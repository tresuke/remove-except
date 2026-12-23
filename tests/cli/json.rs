use super::*;
use assert_fs::prelude::*;

#[test]
// Verify JSON output contains the complete plan and nothing else on stdout.
fn json_dry_run_outputs_complete_plan_only() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep/nested/keep.txt")
        .write_str("keep")
        .unwrap();
    temp.child("keep/remove.txt").write_str("remove").unwrap();
    temp.child("old/file.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json", "keep/nested/keep.txt"])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    let canonical_root = std::fs::canonicalize(temp.path()).unwrap();
    assert_eq!(plan["schema_version"], 2);
    assert_eq!(plan["root"], canonical_root.to_str().unwrap());
    assert_eq!(plan["direct_match_count"], 1);
    assert_eq!(
        relative_paths(&plan, "keep_items"),
        ["keep", "keep/nested", "keep/nested/keep.txt"]
    );
    assert_eq!(
        relative_paths(&plan, "delete_items"),
        ["keep/remove.txt", "old", "old/file.txt"]
    );
    assert_eq!(
        relative_paths(&plan, "delete_roots"),
        ["keep/remove.txt", "old"]
    );
    assert_eq!(plan["keep_items"][0]["type"], "directory");
    assert_eq!(plan["delete_items"][0]["type"], "file");
    assert!(!String::from_utf8_lossy(&output.stdout).contains('\u{1b}'));
    temp.child("old/file.txt").assert("remove");
}
#[test]
// Verify JSON mode keeps execution messages and prompts on stderr.
fn json_execution_keeps_stdout_machine_readable() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let declined = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--format", "json", "keep.txt"])
        .write_stdin("n\n")
        .assert()
        .code(3)
        .get_output()
        .clone();
    parse_json_stdout(&declined);
    let declined_stderr = String::from_utf8_lossy(&declined.stderr);
    assert!(declined_stderr.contains("Are you sure you want to delete the above items?"));
    assert!(declined_stderr.contains("Aborted."));
    temp.child("remove.txt").assert("remove");

    let forced = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--format", "json", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .clone();
    parse_json_stdout(&forced);
    assert!(String::from_utf8_lossy(&forced.stderr).contains("Removal complete."));
    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}

#[test]
// Verify a confirmed JSON run keeps the prompt and completion message off stdout.
fn json_confirmed_execution_keeps_stdout_machine_readable() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--format", "json", "keep.txt"])
        .write_stdin("y\n")
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(relative_paths(&plan, "delete_roots"), ["remove.txt"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Are you sure you want to delete the above items?"));
    assert!(stderr.contains("Removal complete."));
    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}

#[test]
// Verify the no-match warning goes to stderr while stdout stays a single JSON plan.
fn json_no_match_warning_stays_on_stderr() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json", "missing.txt"])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(plan["direct_match_count"], 0);
    assert_eq!(relative_paths(&plan, "delete_items"), ["remove.txt"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("WARNING: No items matched"));
    temp.child("remove.txt").assert("remove");
}

#[test]
// Verify JSON mode does not prompt when the plan has no deletion targets.
fn json_without_deletion_targets_does_not_prompt() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--format", "json", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert!(plan["delete_items"].as_array().unwrap().is_empty());
    assert!(plan["delete_roots"].as_array().unwrap().is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("Status: plan displayed; no deletion was performed.")
    );
    temp.child("keep.txt").assert("keep");
}

#[test]
// Verify JSON reports symbolic links with the symlink type.
fn json_reports_symlink_items() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    let target = temp.path().join("keep.txt");
    let link = temp.path().join("link");

    #[cfg(unix)]
    let link_result = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let link_result = std::os::windows::fs::symlink_file(&target, &link);

    if !support::symlink_fixture_available(link_result, "JSON symlink test") {
        return;
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(plan["delete_items"][0]["relative_path"], "link");
    assert_eq!(plan["delete_items"][0]["type"], "symlink");
}

#[test]
// Verify human-oriented display options cannot be combined with JSON output.
fn json_rejects_display_options() {
    for options in [
        ["--summary", "both"].as_slice(),
        ["--layout", "tree"].as_slice(),
        ["--layout", "flat"].as_slice(),
    ] {
        Command::cargo_bin("remove-except")
            .unwrap()
            .args(["--dry-run", "--format", "json"])
            .args(options)
            .arg("keep.txt")
            .assert()
            .code(2);
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .args([
            "--dry-run",
            "--format",
            "json",
            "--sort-by-type",
            "keep.txt",
        ])
        .assert()
        .code(2)
        .get_output()
        .stderr
        .clone();
    assert!(
        String::from_utf8_lossy(&output)
            .contains("--format json cannot be used with --sort-by-type")
    );
}

#[test]
fn json_preserves_bidi_path_scalar_as_original_path_data() {
    let temp = assert_fs::TempDir::new().unwrap();
    let relative_path = "a\u{202e}b.txt";
    temp.child(relative_path).write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json"])
        .arg(relative_path)
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(plan["schema_version"], 2);
    assert!(
        plan["keep_items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["relative_path"].as_str() == Some(relative_path))
    );
    temp.child(relative_path).assert("keep");
    temp.child("remove.txt").assert("remove");
}

#[cfg(unix)]
#[test]
fn json_keeps_control_and_literal_backslash_paths_distinct() {
    let temp = assert_fs::TempDir::new().unwrap();
    let control_path = "a\u{202e}b.txt";
    let literal_path = r"a\u{202e}b.txt";
    temp.child(control_path).write_str("control").unwrap();
    temp.child(literal_path).write_str("literal").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json"])
        .args([control_path, r"a\\u[{]202e[}]b.txt"])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    let keep_paths = relative_paths(&plan, "keep_items");
    assert!(keep_paths.iter().any(|path| path == control_path));
    assert!(keep_paths.iter().any(|path| path == literal_path));
    temp.child(control_path).assert("control");
    temp.child(literal_path).assert("literal");
}
