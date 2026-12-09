use super::*;
use assert_fs::prelude::*;

#[test]
// Verify stdin patterns strip a leading BOM and line endings, skip empty lines, and keep other text literally.
fn stdin_patterns_are_read_one_per_line_and_combined_with_positional_patterns() {
    let temp = assert_fs::TempDir::new().unwrap();
    for name in [
        "keep.txt",
        "#hash",
        " spaced",
        "positional.txt",
        "remove.txt",
    ] {
        temp.child(name).write_str("data").unwrap();
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--patterns-from-stdin",
            "positional.txt",
        ])
        .write_stdin("\u{feff}keep.txt\r\n\r\n\n#hash\n spaced\n")
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(
        relative_paths(&plan, "keep_items"),
        [" spaced", "#hash", "keep.txt", "positional.txt"]
    );
    assert_eq!(relative_paths(&plan, "delete_items"), ["remove.txt"]);
    temp.child("remove.txt").assert("data");
}

#[test]
// Verify invalid UTF-8 on stdin is rejected with its line number before anything is deleted.
fn stdin_patterns_reject_invalid_utf8_with_line_number() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--patterns-from-stdin"])
        .write_stdin(b"keep.txt\n\xff\n".as_slice())
        .assert()
        .code(2)
        .get_output()
        .clone();

    assert!(String::from_utf8_lossy(&output.stderr).contains("line 2 is not valid UTF-8"));
    assert!(output.stdout.is_empty());
    temp.child("remove.txt").assert("remove");
}

#[test]
// Verify UTF-16 input without a BOM is rejected instead of producing patterns that match nothing.
fn stdin_patterns_reject_utf16_without_bom() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    let utf16: Vec<u8> = "keep.txt\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--patterns-from-stdin"])
        .write_stdin(utf16)
        .assert()
        .code(2)
        .get_output()
        .clone();

    assert!(String::from_utf8_lossy(&output.stderr).contains("NUL character"));
    assert!(output.stdout.is_empty());
    temp.child("keep.txt").assert("keep");
}

#[test]
// Verify stdin containing only empty lines still requires at least one keep pattern.
fn stdin_with_only_empty_lines_is_rejected() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--patterns-from-stdin"])
        .write_stdin("\r\n\n")
        .assert()
        .code(2)
        .get_output()
        .stderr
        .clone();

    assert!(String::from_utf8_lossy(&output).contains("At least one pattern"));
    temp.child("remove.txt").assert("remove");
}

#[test]
// Verify stdin patterns never take a confirmation answer from the consumed input stream.
fn stdin_patterns_without_terminal_do_not_delete() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = command_without_terminal()
        .current_dir(temp.path())
        .arg("--patterns-from-stdin")
        .write_stdin("keep.txt\ny\n")
        .assert()
        .code(3)
        .get_output()
        .clone();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("No terminal is available to confirm deletion"));
    temp.child("keep.txt").assert("keep");
    temp.child("remove.txt").assert("remove");
}

#[test]
// Verify --force deletes with stdin patterns without needing a terminal.
fn stdin_patterns_with_force_delete_without_terminal() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    command_without_terminal()
        .current_dir(temp.path())
        .args(["--force", "--patterns-from-stdin"])
        .write_stdin("keep.txt\n")
        .assert()
        .success();

    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}
