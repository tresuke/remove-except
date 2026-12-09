use super::*;
use assert_fs::prelude::*;

#[test]
fn unicode_globs_match_question_marks_and_classes_by_scalar() {
    let temp = assert_fs::TempDir::new().unwrap();
    for name in [
        "é.txt",
        "あ.txt",
        "è.txt",
        "ê.txt",
        "ë.txt",
        "e\u{301}.txt",
        "nested/é.txt",
    ] {
        temp.child(name).write_str(name).unwrap();
    }

    for (pattern, expected_kept, expected_deleted) in [
        (
            "?.txt",
            vec!["é.txt", "あ.txt", "è.txt", "ê.txt", "ë.txt"],
            vec!["e\u{301}.txt", "nested", "nested/é.txt"],
        ),
        (
            "??.txt",
            vec!["e\u{301}.txt"],
            vec![
                "é.txt",
                "あ.txt",
                "è.txt",
                "ê.txt",
                "ë.txt",
                "nested",
                "nested/é.txt",
            ],
        ),
        (
            "[éあ].txt",
            vec!["é.txt", "あ.txt"],
            vec![
                "è.txt",
                "ê.txt",
                "ë.txt",
                "e\u{301}.txt",
                "nested",
                "nested/é.txt",
            ],
        ),
        (
            "[è-ê].txt",
            vec!["é.txt", "è.txt", "ê.txt"],
            vec!["あ.txt", "ë.txt", "e\u{301}.txt", "nested", "nested/é.txt"],
        ),
        (
            "[!é].txt",
            vec!["あ.txt", "è.txt", "ê.txt", "ë.txt"],
            vec!["é.txt", "e\u{301}.txt", "nested", "nested/é.txt"],
        ),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--format", "json", pattern])
            .assert()
            .success()
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        let kept = relative_paths(&plan, "keep_items");
        let deleted = relative_paths(&plan, "delete_items");

        for path in expected_kept {
            assert!(
                kept.contains(&path.to_owned()),
                "{pattern} should keep {path}"
            );
        }
        for path in expected_deleted {
            assert!(
                deleted.contains(&path.to_owned()),
                "{pattern} should delete {path}"
            );
        }
    }

    for name in [
        "é.txt",
        "あ.txt",
        "è.txt",
        "ê.txt",
        "ë.txt",
        "e\u{301}.txt",
        "nested/é.txt",
    ] {
        temp.child(name).assert(name);
    }
}

#[test]
fn character_classes_do_not_match_path_separators() {
    let temp = assert_fs::TempDir::new().unwrap();
    for path in ["dir/file.txt", "dir/other.txt"] {
        temp.child(path).write_str(path).unwrap();
    }

    for pattern in ["dir[/]file.txt", "dir[^x]file.txt", "dir[.-0]file.txt"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--format", "json", pattern])
            .assert()
            .success()
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        assert_eq!(plan["direct_match_count"], 0, "{pattern:?}");
        assert!(
            relative_paths(&plan, "keep_items").is_empty(),
            "{pattern:?}"
        );
        assert!(
            relative_paths(&plan, "delete_items").contains(&"dir/file.txt".to_owned()),
            "{pattern:?}"
        );
    }
}

#[test]
fn posix_character_classes_match_ascii_letters_and_digits() {
    let temp = assert_fs::TempDir::new().unwrap();
    for name in ["fileA.txt", "file7.txt", "file!.txt"] {
        temp.child(name).write_str(name).unwrap();
    }

    for (pattern, expected_kept, expected_deleted) in [
        (
            "file[[:alpha:]].txt",
            "fileA.txt",
            ["file7.txt", "file!.txt"],
        ),
        (
            "file[[:digit:]].txt",
            "file7.txt",
            ["fileA.txt", "file!.txt"],
        ),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--format", "json", pattern])
            .assert()
            .success()
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        assert_eq!(plan["direct_match_count"], 1, "{pattern:?}");
        assert_eq!(
            relative_paths(&plan, "keep_items"),
            [expected_kept],
            "{pattern:?}"
        );
        let deleted = relative_paths(&plan, "delete_items");
        for path in expected_deleted {
            assert!(
                deleted.contains(&path.to_owned()),
                "{pattern:?} should delete {path}"
            );
        }
    }
}

#[test]
fn alternations_allow_100_nested_groups_and_reject_deeper_patterns() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let allowed_pattern = format!("{}keep.txt{}", "{".repeat(100), "}".repeat(100));
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--format", "json"])
        .arg(&allowed_pattern)
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(plan["direct_match_count"], 1);
    assert_eq!(relative_paths(&plan, "keep_items"), ["keep.txt"]);
    assert_eq!(relative_paths(&plan, "delete_items"), ["remove.txt"]);

    let rejected_pattern = format!("{}keep.txt{}", "{".repeat(101), "}".repeat(101));
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force"])
        .arg(&rejected_pattern)
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Invalid glob pattern"));
    temp.child("keep.txt").assert("keep");
    temp.child("remove.txt").assert("remove");
}

#[cfg(unix)]
#[test]
fn recursive_globs_keep_paths_containing_newlines() {
    for (pattern, name) in [
        ("**", "a\nb"),
        ("dir/**", "dir/a\nb"),
        ("**/x", "a\nb/x"),
        ("dir/**/x", "dir/a\nb/x"),
        ("**/*.txt", "a\nb/nested/file.txt"),
    ] {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child(name).write_str("keep").unwrap();
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--format", "json", pattern])
            .assert()
            .success()
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        assert!(
            relative_paths(&plan, "keep_items").contains(&name.to_owned()),
            "{pattern:?} should keep {name:?}"
        );
        assert!(relative_paths(&plan, "delete_items").is_empty());
        assert!(relative_paths(&plan, "delete_roots").is_empty());
        assert_eq!(plan["direct_match_count"], 1);
        temp.child(name).assert("keep");
    }
}

#[cfg(unix)]
#[test]
fn escaped_backslashes_before_hex_text_remain_literal() {
    for (pattern, name) in [
        (r"\\x80.txt", r"\x80.txt"),
        (r"\\xC3.txt", r"\xC3.txt"),
        (r"\\xc3\\xa9.txt", r"\xc3\xa9.txt"),
        ("\\\\x80é.txt", "\\x80é.txt"),
    ] {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child(name).write_str("keep").unwrap();
        temp.child("other.txt").write_str("remove").unwrap();
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--format", "json", pattern])
            .assert()
            .success()
            .get_output()
            .clone();
        let plan = parse_json_stdout(&output);
        assert_eq!(relative_paths(&plan, "keep_items"), [name]);
        assert_eq!(relative_paths(&plan, "delete_items"), ["other.txt"]);
        assert_eq!(relative_paths(&plan, "delete_roots"), ["other.txt"]);
        assert_eq!(plan["direct_match_count"], 1);
        temp.child(name).assert("keep");
        temp.child("other.txt").assert("remove");
    }
}

#[test]
fn descending_unicode_class_ranges_are_input_errors() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    for pattern in ["[ê-è]", "[ん-あ]", "[z-a]"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--format", "json", pattern])
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Invalid glob pattern"));
        temp.child("keep.txt").assert("keep");
    }
}

#[test]
fn keep_patterns_preserve_leading_whitespace() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child(" keep.txt").write_str("leading").unwrap();
    temp.child("keep.txt").write_str("plain").unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", " keep.txt"])
        .assert()
        .success();

    assert!(temp.path().join(" keep.txt").is_file());
    assert!(!temp.path().join("keep.txt").exists());
}

#[cfg(unix)]
#[test]
fn keep_patterns_preserve_trailing_whitespace() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt ").write_str("trailing").unwrap();
    temp.child("keep.txt").write_str("plain").unwrap();

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "keep.txt "])
        .assert()
        .success();

    assert!(temp.path().join("keep.txt ").is_file());
    assert!(!temp.path().join("keep.txt").exists());
}
#[test]
fn keep_patterns_normalize_dot_components_and_repeated_separators() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("nested/keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    for pattern in ["nested/./keep.txt", "nested//keep.txt"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", "--layout", "flat", pattern])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("Items to keep (2):"), "pattern: {pattern}");
        assert!(output.contains("nested/keep.txt"), "pattern: {pattern}");
        assert!(output.contains("remove.txt"), "pattern: {pattern}");
    }
}

#[test]
// Verify multiple keep patterns use OR semantics.
fn multiple_patterns_keep_items_matching_any_pattern() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep-a.txt").write_str("keep").unwrap();
    temp.child("keep-b.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "keep-a.txt", "keep-b.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    let (keep_section, delete_section) = output.split_once("Items to delete").unwrap();
    assert!(keep_section.contains("keep-a.txt"));
    assert!(keep_section.contains("keep-b.txt"));
    assert!(delete_section.contains("remove.txt"));
    assert!(!delete_section.contains("keep-a.txt"));
    assert!(!delete_section.contains("keep-b.txt"));
}
#[test]
// Verify CLI invocations without keep patterns are rejected.
fn missing_patterns_are_rejected() {
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .arg("--dry-run")
        .assert()
        .code(2)
        .get_output()
        .stderr
        .clone();

    assert!(String::from_utf8_lossy(&output).contains("required"));
}
