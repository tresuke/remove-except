use super::*;
use assert_fs::prelude::*;
use std::time::Duration;

#[test]
fn pattern_files_combine_with_arguments_and_stdin_in_defined_order() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    for name in [
        "positional.txt",
        "from-one.txt",
        "from-two.txt",
        "from-stdin.txt",
        " #hash",
        "remove.txt",
    ] {
        root.child(name).write_str(name).unwrap();
    }
    temp.child("one.txt")
        .write_binary(b"\xef\xbb\xbffrom-one.txt\r\n\r\n #hash\n")
        .unwrap();
    temp.child("two.txt").write_str("from-two.txt\n").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--patterns-from-stdin",
            "--patterns-file",
            "one.txt",
            "--patterns-file",
            "two.txt",
            "positional.txt",
        ])
        .write_stdin("from-stdin.txt\n")
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["selection"]["patterns"],
        serde_json::json!([
            "positional.txt",
            "from-one.txt",
            " #hash",
            "from-two.txt",
            "from-stdin.txt"
        ])
    );
    assert_eq!(
        relative_paths(&plan, "keep_items"),
        [
            " #hash",
            "from-one.txt",
            "from-stdin.txt",
            "from-two.txt",
            "positional.txt"
        ]
    );
    assert_eq!(relative_paths(&plan, "delete_items"), ["remove.txt"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Pattern files: 2 file(s), 3 pattern(s),"));
    assert!(stderr.contains("one.txt (2 pattern(s))"));
    assert!(stderr.contains("two.txt (1 pattern(s))"));
    assert!(!output.stdout.windows(7).any(|window| window == b"Pattern"));
}

#[test]
fn pattern_file_paths_use_startup_directory_and_patterns_use_processing_root() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child("remove.txt").write_str("remove").unwrap();
    temp.child("patterns.txt").write_str("keep.txt\n").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--root",
            "root",
            "--patterns-file",
            "patterns.txt",
        ])
        .assert()
        .success()
        .get_output()
        .clone();

    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["selection"]["patterns"],
        serde_json::json!(["keep.txt"])
    );
    assert_eq!(relative_paths(&plan, "keep_items"), ["keep.txt"]);
    assert_eq!(relative_paths(&plan, "delete_items"), ["remove.txt"]);
}

#[test]
fn pattern_file_in_the_deletion_plan_warns_but_does_not_prevent_force_deletion() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("patterns.txt").write_str("keep.txt\n").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--force",
            "--pager",
            "never",
            "--patterns-file",
            "patterns.txt",
        ])
        .assert()
        .success()
        .get_output()
        .clone();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Pattern files: 1 file(s), 1 pattern(s),"));
    assert!(stderr.contains(
        "WARNING: Pattern file patterns.txt may be deleted because its name and resolved target are deletion targets."
    ));
    assert!(!temp.path().join("patterns.txt").exists());
    temp.child("keep.txt").assert("keep");
    assert!(!temp.path().join("remove.txt").exists());
}

#[test]
fn a_symlinked_pattern_file_warns_when_its_resolved_target_is_deleted() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    let target = root.child("target.txt");
    target.write_str("keep.txt\n").unwrap();
    let link = temp.path().join("linked-patterns.txt");
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink(target.path(), &link);
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_file(target.path(), &link);
    if !support::symlink_fixture_available(created, "symlinked pattern-file warning") {
        return;
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--pager",
            "never",
            "--root",
            "root",
            "--patterns-file",
            "linked-patterns.txt",
        ])
        .assert()
        .success()
        .get_output()
        .clone();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(
        "WARNING: Pattern file linked-patterns.txt may be deleted because its resolved target is a deletion target."
    ));
    assert!(!stderr.contains("because its name is a deletion target"));
    target.assert("keep.txt\n");
}

#[test]
fn pattern_file_byte_limit_is_cumulative_and_accepts_empty_files_at_the_limit() {
    const LIMIT: usize = 1024 * 1024;
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("full.txt")
        .write_binary(&vec![b'\n'; LIMIT])
        .unwrap();
    temp.child("empty.txt").write_binary(b"").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--size-at-least",
            "0",
            "--patterns-file",
            "full.txt",
            "--patterns-file",
            "empty.txt",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    assert_eq!(
        parse_json_stdout(&output)["selection"]["patterns"],
        serde_json::json!([])
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("1048576 bytes total"));

    temp.child("extra.txt").write_binary(b"x").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--size-at-least",
            "0",
            "--patterns-file",
            "full.txt",
            "--patterns-file",
            "empty.txt",
            "--patterns-file",
            "extra.txt",
        ])
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cumulative 1 MiB limit at extra.txt")
    );
}

#[test]
fn pattern_file_count_limit_is_enforced_before_opening_files() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("empty.txt").write_binary(b"").unwrap();
    let mut args = vec![
        "--dry-run".to_owned(),
        "--format".to_owned(),
        "json".to_owned(),
        "--size-at-least".to_owned(),
        "0".to_owned(),
    ];
    for _ in 0..256 {
        args.extend(["--patterns-file".to_owned(), "empty.txt".to_owned()]);
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(&args)
        .assert()
        .success()
        .get_output()
        .clone();
    assert!(parse_json_stdout(&output)["selection"]["patterns"].is_array());
    assert!(String::from_utf8_lossy(&output.stderr).contains("256 file(s)"));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("246 additional pattern file(s) omitted.")
    );

    args.extend(["--patterns-file".to_owned(), "empty.txt".to_owned()]);
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(args)
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("at most 256 times"));
    assert!(!stderr.contains("cannot be accessed"));
}

#[test]
fn non_regular_and_missing_pattern_files_are_input_errors() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("directory").create_dir_all().unwrap();
    for path in ["directory", "missing.txt"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--size-at-least", "0", "--patterns-file", path])
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(path),
            "{path}"
        );
    }
}

#[cfg(unix)]
#[test]
fn fifo_pattern_files_are_rejected_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let temp = assert_fs::TempDir::new().unwrap();
    let fifo = temp.path().join("patterns.fifo");
    let c_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--size-at-least",
            "0",
            "--patterns-file",
            "patterns.fifo",
        ])
        .timeout(Duration::from_secs(5))
        .assert()
        .code(2);
}

#[cfg(windows)]
#[test]
fn windows_null_device_is_rejected_as_a_pattern_file() {
    let temp = assert_fs::TempDir::new().unwrap();
    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--size-at-least",
            "0",
            "--patterns-file",
            "NUL",
        ])
        .timeout(Duration::from_secs(5))
        .assert()
        .code(2);
}

#[cfg(windows)]
#[test]
fn drive_relative_pattern_file_paths_are_rejected() {
    let temp = assert_fs::TempDir::new().unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--size-at-least",
            "0",
            "--patterns-file",
            "C:patterns.txt",
        ])
        .assert()
        .code(2)
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Drive-relative pattern file paths are not supported"));
    assert!(!stderr.contains("cannot be accessed"));
}

#[test]
fn empty_pattern_file_does_not_satisfy_keep_condition() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("patterns.txt").write_binary(b"").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--patterns-file", "patterns.txt"])
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("At least one pattern"));
}
