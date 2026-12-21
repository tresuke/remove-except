use super::*;
use assert_fs::prelude::*;

#[test]
// Verify --force keeps matching items and deletes everything else.
fn force_removes_unmatched_items_and_keeps_matching_items() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    assert!(String::from_utf8_lossy(&output).contains("Removal complete."));
    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}

#[test]
// Verify -f deletes nonmatching items like --force.
fn short_force_option_removes_unmatched_items() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["-f", "keep.txt"])
        .assert()
        .success();

    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}

#[test]
// Verify answering yes to the confirmation prompt performs deletion.
fn confirmation_accepts_yes_and_removes_unmatched_items() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .arg("keep.txt")
        .write_stdin("y\n")
        .assert()
        .success();

    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}

#[test]
// Verify no confirmation is requested and kept items remain when there is nothing to delete.
fn no_removal_operations_do_not_prompt_for_confirmation() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep/nested/important.txt")
        .write_str("keep")
        .unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .arg("keep")
        .write_stdin("")
        .assert()
        .success()
        .get_output()
        .clone();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(stdout.contains("NO REMOVALS  No deletion operations are needed"));
    assert!(!stderr.contains("Are you sure you want to delete"));
    temp.child("keep/nested/important.txt").assert("keep");
}

#[test]
// Verify the confirmation prompt defaults to No and cancels deletion.
fn confirmation_defaults_to_no() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--summary", "both", "keep-nothing"])
        .write_stdin("n\n")
        .assert()
        .code(3)
        .get_output()
        .clone();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.contains("Summary sections omit paths."));
    assert!(stdout.contains("Aborted."));
    assert!(stderr.contains("Delete the plan? Summary sections do not list item paths."));
    temp.child("remove.txt").assert("remove");
}

#[test]
// Verify partial, unknown, and non-UTF-8 answers all decline without deleting anything.
fn confirmation_declines_answers_other_than_y_or_yes() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    for answer in [
        &b"maybe\n"[..],
        b"yes please\n",
        b"y",
        b"yes",
        b"\x82\xcd\x82\xa2\r\n",
        b"",
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .arg("keep-nothing")
            .write_stdin(answer)
            .assert()
            .code(3)
            .get_output()
            .stdout
            .clone();
        assert!(String::from_utf8_lossy(&output).contains("Aborted."));
        temp.child("remove.txt").assert("remove");
    }
}

#[test]
// Verify normal execution lists kept items and deletion targets before confirmation and preserves files when declined.
fn confirmation_shows_both_item_lists_before_prompt_and_preserves_items_on_rejection() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .arg("keep.txt")
        .write_stdin("n\n")
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let keep_list = stdout.find("Items to keep (1):").unwrap();
    let delete_list = stdout.find("Items to delete (1):").unwrap();
    let prompt = stderr
        .find("Are you sure you want to delete the above items?")
        .unwrap();
    assert!(keep_list < delete_list);
    assert!(!stdout.contains("Are you sure you want to delete"));
    assert!(stderr.find("Review before deletion:").unwrap() < prompt);
    assert!(stderr.contains("KEEP: 1 items (including required ancestors); 1 direct matches"));
    assert!(stderr.contains("DELETE: 1 items; 1 top-level deletion operations"));
    assert!(stdout.contains("Aborted."));
    temp.child("keep.txt").assert("keep");
    temp.child("remove.txt").assert("remove");
}

#[test]
fn redirected_recap_has_no_ansi_even_when_color_is_forced() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--pager", "never", "keep.txt"])
        .env("CLICOLOR_FORCE", "1")
        .write_stdin("n\n")
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("Review before deletion:"));
    assert!(!stderr.contains('\x1b'));
    temp.child("remove.txt").assert("remove");
}

#[test]
fn recap_repeats_no_match_and_summary_warnings() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--pager", "never", "--summary", "both", "missing"])
        .write_stdin("\n")
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let recap = &stderr[stderr.find("Review before deletion:").unwrap()..];
    assert!(recap.contains("KEEP: 0 items (including required ancestors); 0 direct matches"));
    assert!(recap.contains("Everything under the root is a deletion target."));
    assert!(recap.contains("Summary sections omit paths."));
    temp.child("remove.txt").assert("remove");
}

#[test]
// Verify --force performs deletion as summarized when used with summary output.
fn force_with_summary_options_still_removes_unmatched_items() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--summary", "both", "keep.txt"])
        .assert()
        .success();

    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}
