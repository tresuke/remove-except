use super::*;
use assert_fs::prelude::*;

#[test]
fn pager_help_and_invalid_values() {
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let help = String::from_utf8(output).unwrap();
    assert!(help.contains("--pager <MODE>"));
    assert!(help.contains("[default: auto]"));
    assert!(help.contains("auto, always, never"));
    Command::cargo_bin("remove-except")
        .unwrap()
        .args(["--pager", "sometimes", "keep.txt"])
        .assert()
        .code(2);
}

#[test]
fn explicit_always_rejects_json_and_force_before_deletion() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    for mode in [vec!["--format", "json"], vec!["--force"]] {
        let mut command = Command::cargo_bin("remove-except").unwrap();
        command
            .current_dir(temp.path())
            .args(["--pager", "always", "keep.txt"])
            .args(mode)
            .assert()
            .code(2);
        temp.child("remove.txt").assert("remove");
    }
}

#[test]
fn pager_auto_falls_back_and_never_preserves_the_listing() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    let mut listings = Vec::new();
    for mode in ["auto", "never"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--pager", mode, "keep.txt"])
            .assert()
            .success()
            .get_output()
            .clone();
        assert!(!output.stdout.contains(&0x1b));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Review before deletion:"));
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).contains("Viewer unavailable:"),
            mode == "auto"
        );
        listings.push(output.stdout);
    }
    assert_eq!(listings[0], listings[1]);
    temp.child("remove.txt").assert("remove");
}

#[test]
// The viewer refuses redirected stdin when it would carry the confirmation answer.
// The missing controlling terminal itself is covered by the Ubuntu PTY tests.
fn explicit_always_with_redirected_confirmation_stdin_fails_without_deletion() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    let output = command_without_terminal()
        .current_dir(temp.path())
        .args(["--pager", "always", "missing"])
        .write_stdin("yes\n")
        .assert()
        .code(1)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Cannot start the requested viewer"));
    assert!(stderr.contains("Standard input is redirected for confirmation"));
    temp.child("remove.txt").assert("remove");
}

#[test]
fn json_and_force_do_not_enter_viewer_or_emit_recap() {
    for mode in ["auto", "never"] {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--pager", mode, "--format", "json", "keep.txt"])
            .write_stdin("no\n")
            .assert()
            .code(3)
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        assert_eq!(plan["schema_version"], 2);
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Review before deletion:"));
        let forced = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--pager", mode, "--force", "keep.txt"])
            .assert()
            .success()
            .get_output()
            .clone();
        assert!(forced.stderr.is_empty());
        assert!(!temp.child("remove.txt").path().exists());
    }
}
