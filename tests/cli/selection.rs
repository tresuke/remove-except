use super::*;
use assert_fs::prelude::*;

#[test]
fn modification_time_json_combines_patterns_and_preserves_input_order() {
    use std::time::{Duration, SystemTime};
    let temp = assert_fs::TempDir::new().unwrap();
    for (name, seconds) in [
        ("dir/keep.txt", 1_700_000_000),
        ("dir/old.txt", 1_699_999_999),
    ] {
        let file = temp.child(name);
        file.write_str("data").unwrap();
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(file.path())
            .unwrap();
        handle
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--patterns-from-stdin",
            "--modified-since",
            "2023-11-14T22:13:20Z",
            "dir",
        ])
        .write_stdin("other\nother\n")
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["selection"],
        serde_json::json!({
            "patterns": ["dir", "other", "other"],
            "modified_since": "2023-11-14T22:13:20Z",
            "modified_before": null,
            "size_at_least": null,
            "size_below": null
        })
    );
    assert_eq!(plan["direct_match_count"], 1);
    assert_eq!(relative_paths(&plan, "keep_items"), ["dir", "dir/keep.txt"]);
    assert_eq!(relative_paths(&plan, "delete_items"), ["dir/old.txt"]);
    temp.child("dir/old.txt").assert("data");
}

#[test]
fn modification_time_only_and_local_day_are_resolved_in_child_process() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .env("TZ", "Asia/Tokyo")
        .args([
            "--dry-run",
            "--format",
            "json",
            "--modified-since",
            "2026-11-10",
            "--modified-before",
            "2026-11-11",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["selection"],
        serde_json::json!({
            "patterns": [],
            "modified_since": "2026-11-09T15:00:00Z",
            "modified_before": "2026-11-10T15:00:00Z",
            "size_at_least": null,
            "size_below": null
        })
    );
    temp.child("file.txt").assert("data");
}

#[test]
fn size_only_json_reports_integer_bounds_and_keeps_matching_files() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("empty").write_str("").unwrap();
    temp.child("small").write_str("x").unwrap();
    temp.child("lower").write_str("ab").unwrap();
    temp.child("inside").write_str("abcd").unwrap();
    temp.child("upper").write_str("abcde").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--size-at-least",
            "0002",
            "--size-below",
            "5",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["selection"],
        serde_json::json!({
            "patterns": [],
            "modified_since": null,
            "modified_before": null,
            "size_at_least": 2,
            "size_below": 5
        })
    );
    assert_eq!(plan["schema_version"], 2);
    assert_eq!(plan["direct_match_count"], 2);
    assert_eq!(relative_paths(&plan, "keep_items"), ["inside", "lower"]);
    assert_eq!(
        relative_paths(&plan, "delete_items"),
        ["empty", "small", "upper"]
    );
}

#[test]
fn size_bounds_accept_u64_max_with_empty_stdin_patterns() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    for (option, lower, upper, matches) in [
        ("--size-at-least", Some(u64::MAX), None, 0),
        ("--size-below", None, Some(u64::MAX), 1),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args([
                "--dry-run",
                "--format",
                "json",
                "--patterns-from-stdin",
                option,
                "18446744073709551615",
            ])
            .write_stdin("")
            .assert()
            .success()
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        assert_eq!(
            plan["selection"],
            serde_json::json!({
                "patterns": [],
                "modified_since": null,
                "modified_before": null,
                "size_at_least": lower,
                "size_below": upper
            })
        );
        assert_eq!(plan["direct_match_count"], matches);
        temp.child("file.txt").assert("data");
    }
}

#[test]
fn size_and_modification_time_json_preserves_combined_selection() {
    use std::time::{Duration, SystemTime};

    let temp = assert_fs::TempDir::new().unwrap();
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (name, contents, modified) in [
        ("dir/match.txt", "keep", start),
        ("dir/too-small.txt", "x", start),
        ("dir/too-large.txt", "large", start),
        ("dir/too-old.txt", "old!", start - Duration::from_secs(1)),
    ] {
        let file = temp.child(name);
        file.write_str(contents).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(file.path())
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--modified-since",
            "2023-11-14T22:13:20Z",
            "--size-at-least",
            "2",
            "--size-below",
            "5",
            "dir",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["selection"],
        serde_json::json!({
            "patterns": ["dir"],
            "modified_since": "2023-11-14T22:13:20Z",
            "modified_before": null,
            "size_at_least": 2,
            "size_below": 5
        })
    );
    assert_eq!(plan["direct_match_count"], 1);
    assert_eq!(
        relative_paths(&plan, "keep_items"),
        ["dir", "dir/match.txt"]
    );
    assert_eq!(
        relative_paths(&plan, "delete_items"),
        ["dir/too-large.txt", "dir/too-old.txt", "dir/too-small.txt"]
    );
}

#[test]
fn size_filter_with_no_matches_warns_and_preserves_everything_in_dry_run() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("small.txt").write_str("small").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--size-at-least", "100"])
        .assert()
        .success()
        .get_output()
        .clone();
    assert!(!output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("No items matched the keep conditions")
    );
    temp.child("small.txt").assert("small");
}

#[test]
fn invalid_size_values_and_ranges_never_output_or_delete() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    for value in ["", "+1", "-1", " 1", "1 ", "1KiB", "18446744073709551616"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--size-at-least", value])
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty(), "{value:?}");
        temp.child("file.txt").assert("data");
    }

    for args in [
        vec!["--dry-run", "--size-below", "0"],
        vec!["--dry-run", "--size-at-least", "5", "--size-below", "5"],
        vec!["--dry-run", "--size-at-least", "6", "--size-below", "5"],
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(args)
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty());
        temp.child("file.txt").assert("data");
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--patterns-from-stdin", "--size-below", "0"])
        .write_stdin("file.txt\n")
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    temp.child("file.txt").assert("data");
}

#[test]
fn invalid_size_range_exits_while_stdin_is_still_open() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_remove-except"))
        .current_dir(temp.path())
        .args(["--force", "--patterns-from-stdin", "--size-below", "0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    // Keep the pipe open until the child exits; wait_with_output would close it.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            result => {
                if let Err(error) = child.kill() {
                    // The child may have exited between polling and killing it.
                    assert!(
                        matches!(child.try_wait(), Ok(Some(_))),
                        "failed to terminate child after {result:?}: {error}"
                    );
                }
                child.wait().expect("failed to reap child");
                panic!("CLI did not exit promptly with stdin still open: {result:?}");
            }
        }
    }

    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("File-size upper bound must be greater than zero")
    );
    temp.child("file.txt").assert("data");
}

#[test]
fn size_bounds_are_shown_in_preview_and_confirmation_recap() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("delete.txt").write_str("x").unwrap();
    for (bounds, expected_lower, expected_upper) in [
        (
            vec!["--size-at-least", "3", "--size-below", "5"],
            "3 bytes",
            "5 bytes",
        ),
        (vec!["--size-at-least", "3"], "3 bytes", "unbounded"),
        (vec!["--size-below", "3"], "unbounded", "3 bytes"),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--pager", "never"])
            .args(bounds)
            .write_stdin("n\n")
            .assert()
            .code(3)
            .get_output()
            .clone();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        for text in [
            format!("Size at least (inclusive): {expected_lower}"),
            format!("Size below (exclusive): {expected_upper}"),
        ] {
            assert!(stdout.lines().any(|line| line == text), "{text}");
            assert!(stderr.lines().any(|line| line == text), "{text}");
        }
        temp.child("keep.txt").assert("keep");
        temp.child("delete.txt").assert("x");
    }
}

#[test]
fn invalid_modification_times_never_output_or_delete() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    for value in [
        "2026-01-01T00:00:00.0Z",
        "2026-01-01T00:00:00.001Z",
        "2026-01-01T00:00:00.000000001Z",
        "2026-01-01t00:00Z",
        "2026-01-01T00:00z",
        "2026-01-01T24:00Z",
        "2026-01-01T00:00:60Z",
        "2026-01-01T00:00-00:00",
        "2026-01-01Z",
        "2026-02-30",
        "2026-01-01T00:00:00Z[UTC]",
        "2026-01-01T00",
        "2026-01-01T00:00:00+09:00:00",
        " 2026-01-01",
        "2026-01-01 ",
        "1600-12-31T23:59:59Z",
        "1599-12-31T23:59:59Z",
        "9999-01-01T00:00:00Z",
        "1601-01-01T00:00:00+09:00",
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .env("TZ", "UTC")
            .args(["--force", "--modified-since", value])
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty(), "{value}");
        temp.child("file.txt").assert("data");
    }
}

#[test]
fn invalid_or_repeated_modification_bounds_never_output_or_delete() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    for args in [
        [
            "--modified-since",
            "2026-01-01T00:00:00Z",
            "--modified-before",
            "2026-01-01T09:00:00+09:00",
        ],
        [
            "--modified-since",
            "2026-01-02T00:00:00Z",
            "--modified-before",
            "2026-01-01T00:00:00Z",
        ],
        [
            "--modified-since",
            "2026-01-01T00:00:00Z",
            "--modified-since",
            "2026-01-02T00:00:00Z",
        ],
        [
            "--modified-before",
            "2026-01-02T00:00:00Z",
            "--modified-before",
            "2026-01-03T00:00:00Z",
        ],
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--force", "--format", "json"])
            .args(args)
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(!output.stderr.is_empty(), "{args:?}");
        temp.child("file.txt").assert("data");
    }
}

#[test]
fn timezone_errors_and_ambiguous_local_times_fail_safely() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    for (zone, value, code) in [
        ("not-a-valid-zone", "2026-01-01", 1),
        ("", "2026-01-01", 1),
        ("America/New_York", "2026-03-08T02:30", 2),
        ("America/New_York", "2026-11-01T01:30", 2),
        ("America/Sao_Paulo", "2018-11-04", 2),
        ("America/Havana", "2020-11-01", 2),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .env("TZ", zone)
            .args(["--force", "--modified-since", value])
            .assert()
            .code(code)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty(), "{zone:?} {value}");
        temp.child("file.txt").assert("data");
    }
    for zone in ["", "not-a-valid-zone"] {
        Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .env("TZ", zone)
            .args(["--dry-run", "--modified-since", "1601-01-01T00:00:00Z"])
            .assert()
            .success();
    }
}

#[test]
fn posix_timezone_boundary_uses_correct_offset_across_rule_year() {
    use std::time::{Duration, SystemTime};

    let temp = assert_fs::TempDir::new().unwrap();
    let file = temp.child("file.txt");
    file.write_str("data").unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(file.path())
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(788_945_400))
        .unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .env("TZ", "STD9DST8,0/-2,1/1")
        .args([
            "--dry-run",
            "--format",
            "json",
            "--modified-since",
            "1994-12-31T23:00",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(plan["selection"]["modified_since"], "1995-01-01T07:00:00Z");
    assert_eq!(relative_paths(&plan, "keep_items"), ["file.txt"]);
    assert!(relative_paths(&plan, "delete_items").is_empty());
    file.assert("data");
}

#[test]
fn posix_timezone_fold_across_new_year_never_deletes() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .env("TZ", "EST1EDT,M10.1.0,0/0")
        .args([
            "--force",
            "--format",
            "json",
            "--modified-since",
            "2021-12-31T23:30:00",
        ])
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("ambiguous"));
    temp.child("file.txt").assert("data");
}

#[test]
fn local_days_follow_daylight_saving_transitions() {
    let temp = assert_fs::TempDir::new().unwrap();
    for (since, before, expected_since, expected_before) in [
        (
            "2026-03-08",
            "2026-03-09",
            "2026-03-08T05:00:00Z",
            "2026-03-09T04:00:00Z",
        ),
        (
            "2026-11-01",
            "2026-11-02",
            "2026-11-01T04:00:00Z",
            "2026-11-02T05:00:00Z",
        ),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .env("TZ", "America/New_York")
            .args([
                "--dry-run",
                "--format",
                "json",
                "--modified-since",
                since,
                "--modified-before",
                before,
            ])
            .assert()
            .success()
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        assert_eq!(plan["selection"]["modified_since"], expected_since);
        assert_eq!(plan["selection"]["modified_before"], expected_before);
    }
}

#[test]
fn modification_time_with_empty_or_invalid_stdin_and_recap() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--patterns-from-stdin",
            "--modified-before",
            "1601-01-01T00:00:00Z",
        ])
        .write_stdin("\n")
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(plan["selection"]["patterns"], serde_json::json!([]));
    assert_eq!(plan["direct_match_count"], 0);

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--force",
            "--patterns-from-stdin",
            "--modified-since",
            "1601-01-01T00:00:00Z",
        ])
        .write_stdin(vec![0xff])
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    temp.child("file.txt").assert("data");

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--pager",
            "never",
            "--modified-before",
            "1601-01-01T00:00:00Z",
        ])
        .write_stdin("n\n")
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    for text in [
        "Modified since (inclusive): unbounded",
        "Modified before (exclusive): 1601-01-01T00:00:00Z",
    ] {
        assert!(stdout.contains(text), "{text}");
        assert!(stderr.contains(text), "{text}");
    }
    assert!(stderr.contains("No items matched the keep conditions"));
    temp.child("file.txt").assert("data");
}

#[test]
fn modification_time_summary_and_force_no_match_follow_keep_conditions() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("data").unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--pager",
            "never",
            "--summary",
            "keep",
            "--modified-before",
            "1601-01-01T00:00:00Z",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("Modified before (exclusive): 1601-01-01T00:00:00Z"));
    assert!(text.contains("0 direct matches"));
    assert!(!text.contains("direct pattern matches"));
    temp.child("file.txt").assert("data");
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--modified-before", "1601-01-01T00:00:00Z"])
        .assert()
        .success()
        .get_output()
        .clone();
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("No items matched the keep conditions")
    );
    assert!(!temp.path().join("file.txt").exists());
}

#[test]
fn time_filter_does_not_keep_an_explicit_empty_directory() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("empty").create_dir_all().unwrap();
    temp.child("keep.txt").write_str("inside").unwrap();
    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--force",
            "--modified-since",
            "1601-01-01T00:00:00Z",
            "empty",
            "keep.txt",
        ])
        .assert()
        .success();
    assert!(!temp.path().join("empty").exists());
    temp.child("keep.txt").assert("inside");
}

#[test]
fn time_filter_does_not_keep_an_explicit_symlink() {
    let temp = assert_fs::TempDir::new().unwrap();
    let outside = assert_fs::TempDir::new().unwrap();
    outside.child("target.txt").write_str("outside").unwrap();
    temp.child("keep.txt").write_str("inside").unwrap();
    let target = outside.path().join("target.txt");
    let link = temp.path().join("link");
    #[cfg(unix)]
    let link_result = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let link_result = std::os::windows::fs::symlink_file(&target, &link);
    link_result.expect("creating the symbolic-link fixture is required for this test");
    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--force",
            "--modified-since",
            "1601-01-01T00:00:00Z",
            "link",
            "keep.txt",
        ])
        .assert()
        .success();
    assert_eq!(
        std::fs::symlink_metadata(&link).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    temp.child("keep.txt").assert("inside");
    outside.child("target.txt").assert("outside");
}

#[cfg(unix)]
#[test]
fn time_filter_does_not_keep_special_files() {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let temp = assert_fs::TempDir::new().unwrap();
    let fifo = temp.path().join("pipe");
    let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--format",
            "json",
            "--modified-since",
            "1601-01-01T00:00:00Z",
            ".",
        ])
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(plan["direct_match_count"], 0);
    assert_eq!(relative_paths(&plan, "delete_items"), ["pipe"]);
    assert!(fifo.exists());
}
