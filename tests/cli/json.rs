use super::*;
use assert_fs::prelude::*;
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct TestChild(Child);

impl Drop for TestChild {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn json_final_stderr_failure(answer: &[u8], deleted: bool) {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let expected = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--pager",
            "never",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let mut child = TestChild(
        std::process::Command::new(assert_cmd::cargo::cargo_bin("remove-except"))
            .current_dir(temp.path())
            .args(["--format", "json", "--pager", "never", "keep.txt"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stderr = child.0.stderr.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut byte = [0];
        let result = loop {
            match stderr.read(&mut byte) {
                Ok(0) => break Err("stderr closed before the confirmation prompt"),
                Ok(_) => {
                    bytes.push(byte[0]);
                    if bytes.ends_with(b"[y/N] ") {
                        break Ok(bytes);
                    }
                }
                Err(_) => break Err("failed to read the confirmation prompt"),
            }
        };
        drop(stderr);
        let _ = sender.send(result);
    });
    let stderr = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("timed out waiting for the confirmation prompt")
        .expect("confirmation prompt was not available");
    reader.join().unwrap();
    assert!(
        String::from_utf8_lossy(&stderr)
            .contains("Status: deletion plan is ready; confirmation is next.")
    );

    child.0.stdin.take().unwrap().write_all(answer).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "child process did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = child.0.wait().unwrap();
    let mut stdout = Vec::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut stdout)
        .unwrap();
    let plan: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(stdout, expected);
    assert_eq!(plan["schema_version"], 2);
    assert_eq!(relative_paths(&plan, "delete_roots"), ["remove.txt"]);
    assert_eq!(status.code(), Some(1));
    temp.child("keep.txt").assert("keep");
    assert_eq!(!temp.path().join("remove.txt").exists(), deleted);
}

fn run_isolated_stderr_failure(test: &str, answer: &[u8], deleted: bool) {
    const ISOLATED: &str = "REMOVE_EXCEPT_JSON_STDERR_ISOLATED_TEST";
    if std::env::var_os(ISOLATED).is_some() {
        json_final_stderr_failure(answer, deleted);
        return;
    }

    // Other parallel tests must not inherit the stderr pipe's read end.
    let mut child = TestChild(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(ISOLATED, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "isolated test did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = child.0.wait().unwrap();
    let mut stdout = String::new();
    let mut stderr = String::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .unwrap();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(
        status.success(),
        "isolated test failed:\n{stdout}\n{stderr}"
    );
    assert!(stdout.contains("test result: ok. 1 passed;"), "{stdout}");
}

#[test]
fn json_completion_stderr_failure_reports_runtime_error_after_deletion() {
    run_isolated_stderr_failure(
        "json::json_completion_stderr_failure_reports_runtime_error_after_deletion",
        b"y\n",
        true,
    );
}

#[test]
fn json_decline_stderr_failure_reports_runtime_error_without_deletion() {
    run_isolated_stderr_failure(
        "json::json_decline_stderr_failure_reports_runtime_error_without_deletion",
        b"n\n",
        false,
    );
}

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
