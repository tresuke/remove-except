use super::*;
use assert_fs::prelude::*;

#[test]
fn unreadable_stdout_stops_before_confirmation_or_deletion() {
    assert_unreadable_stdout_stops_before_execution(&[]);
}

#[test]
fn unreadable_stdout_with_force_stops_before_deletion() {
    assert_unreadable_stdout_stops_before_execution(&["--force"]);
}

#[test]
fn unreadable_stdout_in_dry_run_stops_with_runtime_error() {
    assert_unreadable_stdout_stops_before_execution(&["--dry-run"]);
}

#[test]
fn unreadable_json_stdout_stops_before_confirmation_or_deletion() {
    assert_unreadable_stdout_stops_before_execution(&["--format", "json"]);
}

#[test]
fn unreadable_json_stdout_with_force_stops_before_deletion() {
    assert_unreadable_stdout_stops_before_execution(&["--format", "json", "--force"]);
}

fn assert_unreadable_stdout_stops_before_execution(extra_args: &[&str]) {
    use std::io::Read;
    use std::process::{Command as ProcessCommand, Stdio};

    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    let output_file = assert_fs::NamedTempFile::new("readonly-stdout").unwrap();
    output_file.write_str("").unwrap();
    let readonly = std::fs::File::open(output_file.path()).unwrap();
    let input_file = assert_fs::NamedTempFile::new("confirmation-input").unwrap();
    input_file.write_str("y\n").unwrap();
    let mut input = std::fs::File::open(input_file.path()).unwrap();

    let result = ProcessCommand::new(assert_cmd::cargo::cargo_bin("remove-except"))
        .current_dir(temp.path())
        .args(["--pager", "never"])
        .args(extra_args)
        .arg("missing.txt")
        .stdout(Stdio::from(readonly))
        .stdin(Stdio::from(input.try_clone().unwrap()))
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1), "{extra_args:?}: {result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("Error:"),
        "{extra_args:?}: output failure was not reported"
    );
    assert!(
        !String::from_utf8_lossy(&result.stderr).contains("[y/N]"),
        "{extra_args:?}: confirmation was requested"
    );
    let mut remaining = String::new();
    input.read_to_string(&mut remaining).unwrap();
    assert_eq!(
        remaining, "y\n",
        "{extra_args:?}: confirmation input consumed"
    );
    temp.child("remove.txt").assert("remove");
}

#[test]
fn pre_deletion_diagnostic_write_failure_exits_without_deleting() {
    for (args, json) in [
        (vec!["--pager", "never", "missing.txt"], false),
        (vec!["--force", "--pager", "never", "missing.txt"], false),
        (vec!["--pager", "auto", "keep.txt"], false),
        (
            vec![
                "--force",
                "--max-delete-items",
                "0",
                "--pager",
                "never",
                "keep.txt",
            ],
            false,
        ),
        (
            vec![
                "--force", "--format", "json", "--pager", "never", "keep.txt",
            ],
            true,
        ),
    ] {
        #[cfg(unix)]
        let stderr_methods = [false, true];
        #[cfg(not(unix))]
        let stderr_methods = [false];
        for closed_socket in stderr_methods {
            let temp = assert_fs::TempDir::new().unwrap();
            temp.child("keep.txt").write_str("keep").unwrap();
            temp.child("remove.txt").write_str("remove").unwrap();
            let file = assert_fs::NamedTempFile::new("readonly-stderr").unwrap();
            file.write_str("").unwrap();
            let readonly = std::process::Stdio::from(std::fs::File::open(file.path()).unwrap());
            #[cfg(unix)]
            let stderr = if closed_socket {
                let (writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
                drop(reader);
                std::process::Stdio::from(std::os::fd::OwnedFd::from(writer))
            } else {
                readonly
            };
            #[cfg(not(unix))]
            let stderr = {
                assert!(!closed_socket);
                readonly
            };

            let output = std::process::Command::new(assert_cmd::cargo::cargo_bin("remove-except"))
                .current_dir(temp.path())
                .args(&args)
                .stdin(std::process::Stdio::null())
                .stderr(stderr)
                .output()
                .unwrap();

            assert_eq!(output.status.code(), Some(1), "{args:?}");
            if json {
                let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(plan["schema_version"], 2);
            } else {
                assert!(output.stdout.is_empty(), "{args:?}");
            }
            temp.child("keep.txt").assert("keep");
            temp.child("remove.txt").assert("remove");
        }
    }
}

#[test]
fn force_guard_violations_reject_without_human_plan_or_deletion() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--force",
            "--require-match",
            "--max-delete-items",
            "0",
            "missing.txt",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Status: deletion rejected by safety guards; nothing was removed.\n"
    );
    assert!(stderr.contains("SAFETY GUARD: --require-match"));
    assert!(stderr.contains("SAFETY GUARD: --max-delete-items"));
    assert!(stderr.contains("Deletion rejected by safety guards; nothing was removed."));
    let warning = stderr.find("WARNING: No items matched").unwrap();
    let require_match = stderr.find("SAFETY GUARD: --require-match").unwrap();
    let max_delete = stderr.find("SAFETY GUARD: --max-delete-items").unwrap();
    let rejected = stderr
        .find("Deletion rejected by safety guards; nothing was removed.")
        .unwrap();
    assert!(warning < require_match && require_match < max_delete && max_delete < rejected);
    assert!(!stderr.contains("Are you sure"));
    temp.child("remove.txt").assert("remove");
}

#[test]
fn normal_require_match_rejects_before_confirmation_and_viewer() {
    for pager in ["never", "always"] {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();

        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--require-match", "--pager", pager, "missing.txt"])
            .write_stdin("y\n")
            .assert()
            .code(3)
            .get_output()
            .clone();

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "Status: deletion rejected by safety guards; nothing was removed.\n"
        );
        assert!(stderr.contains("SAFETY GUARD: --require-match"));
        assert!(stderr.contains("Deletion rejected by safety guards; nothing was removed."));
        assert!(!stderr.contains("Are you sure"));
        assert!(!stderr.contains("Cannot start the requested viewer"));
        temp.child("remove.txt").assert("remove");
    }
}

#[test]
fn dry_run_guard_violation_prints_human_plan_without_viewer_or_deletion() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--max-delete-items",
            "0",
            "--pager",
            "never",
            "keep.txt",
        ])
        .assert()
        .code(0)
        .get_output()
        .clone();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.contains("PREVIEW ONLY"));
    let (keep_section, delete_section) = stdout.split_once("Items to delete").unwrap();
    assert!(keep_section.contains("Items to keep"));
    assert!(keep_section.contains("keep.txt"));
    assert!(delete_section.contains("remove.txt"));
    assert!(stderr.contains("SAFETY GUARD: --max-delete-items"));
    assert!(stderr.contains("exceed the maximum of 0"));
    temp.child("keep.txt").assert("keep");
    temp.child("remove.txt").assert("remove");
}

#[test]
fn dry_run_guard_violation_with_unavailable_always_viewer_uses_viewer_error_code() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = command_without_terminal()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--max-delete-items",
            "0",
            "--pager",
            "always",
            "keep.txt",
        ])
        .assert()
        .code(1)
        .get_output()
        .clone();

    assert!(String::from_utf8_lossy(&output.stderr).contains("Cannot start the requested viewer"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--max-delete-items"));
    temp.child("remove.txt").assert("remove");
}

#[test]
fn require_match_distinguishes_empty_and_positive_delete_free_plans() {
    let temp = assert_fs::TempDir::new().unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--require-match", "."])
        .assert()
        .code(3);

    temp.child("keep.txt").write_str("keep").unwrap();
    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--require-match", "keep.txt"])
        .assert()
        .success();
    temp.child("keep.txt").assert("keep");
}

#[test]
fn max_delete_items_accepts_u64_max() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--force",
            "--max-delete-items",
            "18446744073709551615",
            "keep.txt",
        ])
        .assert()
        .success();
    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}

#[test]
fn json_always_contains_guard_fields_when_guards_are_unspecified() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["guards"],
        serde_json::json!({
            "require_match": false,
            "max_delete_items": null
        })
    );
    assert_eq!(plan["guard_violations"], serde_json::json!([]));
}

#[test]
fn json_force_guard_violation_keeps_machine_output_and_file() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--force",
            "--format",
            "json",
            "--max-delete-items",
            "0",
            "keep.txt",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["guard_violations"],
        serde_json::json!(["max_delete_items"])
    );
    assert_eq!(
        plan["guards"],
        serde_json::json!({
            "require_match": false,
            "max_delete_items": 0
        })
    );
    temp.child("remove.txt").assert("remove");
}

#[test]
fn force_max_delete_items_rejects_nested_and_descendant_counts() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove/nested/deep.txt")
        .write_str("remove")
        .unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--max-delete-items", "2", "keep.txt"])
        .assert()
        .code(3)
        .get_output()
        .clone();

    assert!(String::from_utf8_lossy(&output.stderr).contains("3 deletion items"));
    temp.child("remove/nested/deep.txt").assert("remove");
}

#[test]
fn max_delete_items_allows_exact_limit_and_zero_for_no_removals() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--max-delete-items", "1", "keep.txt"])
        .assert()
        .success();
    assert!(!temp.path().join("remove.txt").exists());

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--max-delete-items", "0", "."])
        .assert()
        .success();
    temp.child("keep.txt").assert("keep");

    temp.child("remove.txt").write_str("remove").unwrap();
    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--max-delete-items", "0", "keep.txt"])
        .assert()
        .code(3);
    temp.child("remove.txt").assert("remove");
}

#[test]
fn dry_run_reports_both_guard_violations_in_json_and_exits_zero() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove/nested.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--require-match",
            "--max-delete-items",
            "1",
            "missing.txt",
        ])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["guards"],
        serde_json::json!({
            "require_match": true,
            "max_delete_items": 1
        })
    );
    assert_eq!(
        plan["guard_violations"],
        serde_json::json!(["require_match", "max_delete_items"])
    );
    temp.child("remove/nested.txt").assert("remove");
}

#[test]
fn size_only_selection_determines_safety_guard_counts() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove/nested.txt").write_str("x").unwrap();

    for (mode, lower, limit, code, matches, deletes, violations) in [
        ("--force", 5, 3, 3, 0, 3, &["require_match"][..]),
        ("--force", 4, 1, 3, 1, 2, &["max_delete_items"][..]),
        (
            "--dry-run",
            5,
            2,
            0,
            0,
            3,
            &["require_match", "max_delete_items"][..],
        ),
        ("--force", 4, 2, 0, 1, 2, &[][..]),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args([mode, "--format", "json", "--require-match"])
            .arg("--size-at-least")
            .arg(lower.to_string())
            .arg("--max-delete-items")
            .arg(limit.to_string())
            .assert()
            .code(code)
            .get_output()
            .clone();

        let plan = parse_json_stdout(&output);
        assert_eq!(plan["schema_version"], 2);
        assert_eq!(
            plan["selection"],
            serde_json::json!({
                "patterns": [],
                "modified_since": null,
                "modified_before": null,
                "size_at_least": lower,
                "size_below": null
            })
        );
        assert_eq!(
            plan["guards"],
            serde_json::json!({"require_match": true, "max_delete_items": limit})
        );
        assert_eq!(plan["guard_violations"], serde_json::json!(violations));
        assert_eq!(plan["direct_match_count"], matches);
        assert_eq!(plan["delete_items"].as_array().unwrap().len(), deletes);
        temp.child("keep.txt").assert("keep");
        if mode == "--force" && violations.is_empty() {
            assert!(!temp.path().join("remove").exists());
        } else {
            temp.child("remove/nested.txt").assert("x");
        }
    }
}

#[test]
fn duplicate_or_invalid_max_delete_items_uses_input_error_code() {
    let temp = assert_fs::TempDir::new().unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--max-delete-items",
            "1",
            "--max-delete-items",
            "2",
            ".",
        ])
        .assert()
        .code(2);

    for invalid in ["", "-1", "+1", " 1", "1 ", "1MB", "18446744073709551616"] {
        Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--max-delete-items", invalid, "."])
            .assert()
            .code(2);
    }
}
