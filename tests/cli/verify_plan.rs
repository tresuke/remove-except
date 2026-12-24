use super::*;
use assert_fs::prelude::*;

#[test]
fn verify_plan_requires_dry_run_and_rejects_repeated_paths() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("saved.json").write_str("{}").unwrap();

    for args in [
        vec!["--verify-plan", "saved.json", "keep.txt"],
        vec![
            "--dry-run",
            "--verify-plan",
            "saved.json",
            "--verify-plan",
            "saved.json",
            "keep.txt",
        ],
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
    }
}

#[test]
fn malformed_plan_input_is_an_argument_error_without_plan_output() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    temp.child("invalid.json").write_str("{ invalid").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--verify-plan", "invalid.json", "keep.txt"])
        .assert()
        .code(2)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Plan file is invalid"));
    temp.child("remove.txt").assert("remove");
}

#[test]
fn plan_file_validation_precedes_stdin_pattern_reading() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("invalid.json").write_str("{}").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--patterns-from-stdin",
            "--verify-plan",
            "invalid.json",
        ])
        .write_stdin([0xff])
        .assert()
        .code(2)
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Plan file is invalid"), "{stderr}");
    assert!(!stderr.contains("Standard input"), "{stderr}");
    assert!(output.stdout.is_empty());
}

#[test]
fn verify_plan_compares_patterns_as_a_set_and_preserves_json_stdout() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child("remove.txt").write_str("remove").unwrap();

    let saved = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "keep.txt",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    temp.child("saved.json").write_binary(&saved).unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--require-match",
            "--verify-plan",
            "saved.json",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .clone();

    let saved_plan: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    let current_plan = parse_json_stdout(&output);
    assert_eq!(saved_plan["schema_version"], 2);
    assert_eq!(current_plan["schema_version"], 2);
    assert_eq!(
        current_plan["selection"]["patterns"],
        serde_json::json!(["keep.txt"])
    );
    assert_eq!(
        relative_paths(&current_plan, "delete_items"),
        ["remove.txt"]
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Plan verification: compared fields match."),
        "{stderr}"
    );
    assert!(
        stderr.contains("Status: plan displayed; no deletion was performed."),
        "{stderr}"
    );
    root.child("remove.txt").assert("remove");
}

#[test]
fn verify_plan_mismatch_exits_three_without_using_saved_paths() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child("other.txt").write_str("other").unwrap();
    root.child("remove.txt").write_str("remove").unwrap();

    let saved = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    temp.child("saved.json").write_binary(&saved).unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--force",
            "--format",
            "json",
            "--verify-plan",
            "saved.json",
            "other.txt",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    assert_eq!(
        plan["selection"]["patterns"],
        serde_json::json!(["other.txt"])
    );
    assert_eq!(
        relative_paths(&plan, "delete_items"),
        ["keep.txt", "remove.txt"]
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Plan verification: differences found."),
        "{stderr}"
    );
    assert!(stderr.contains("patterns: 1 added, 1 removed"), "{stderr}");
    root.child("keep.txt").assert("keep");
    root.child("other.txt").assert("other");
    root.child("remove.txt").assert("remove");
}

#[test]
fn input_file_warnings_precede_plan_comparison_and_status() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child("remove.txt").write_str("remove").unwrap();
    root.child("patterns.txt").write_str("keep.txt\n").unwrap();

    let saved = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--patterns-file",
            "root/patterns.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    root.child("saved.json").write_binary(&saved).unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--patterns-file",
            "root/patterns.txt",
            "--verify-plan",
            "root/saved.json",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let pattern_warning = stderr.find("Pattern file root/patterns.txt").unwrap();
    let plan_warning = stderr.find("Plan file root/saved.json").unwrap();
    let comparison = stderr
        .find("Plan verification: differences found.")
        .unwrap();
    let status = stderr
        .find("Status: plan displayed; no deletion was performed.")
        .unwrap();
    assert!(pattern_warning < plan_warning);
    assert!(plan_warning < comparison);
    assert!(comparison < status);
    root.child("remove.txt").assert("remove");
}

#[test]
fn verify_plan_reports_fixed_field_and_item_classification_order() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child("remove.txt").write_str("remove").unwrap();
    root.child("old/file.txt").write_str("old").unwrap();
    root.child("new.txt").write_str("new").unwrap();

    let current = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--require-match",
            "--max-delete-items",
            "10",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let mut saved: serde_json::Value = serde_json::from_slice(&current).unwrap();
    #[cfg(windows)]
    {
        saved["root"] = serde_json::json!("C:/saved-root");
    }
    #[cfg(unix)]
    {
        saved["root"] = serde_json::json!("/saved-root");
    }
    saved["selection"]["patterns"] = serde_json::json!(["other.txt"]);
    saved["selection"]["modified_since"] = serde_json::json!("2020-01-01T00:00:00Z");
    saved["selection"]["modified_before"] = serde_json::json!("2021-01-01T00:00:00Z");
    saved["selection"]["size_at_least"] = serde_json::json!(1);
    saved["selection"]["size_below"] = serde_json::json!(2);
    saved["direct_match_count"] = serde_json::json!(2);
    saved["guards"] = serde_json::json!({"require_match": true, "max_delete_items": 0});
    saved["guard_violations"] = serde_json::json!(["ignored"]);
    saved["keep_items"] = serde_json::json!([
        {"relative_path":"keep.txt","type":"directory"},
        {"relative_path":"old","type":"directory"},
        {"relative_path":"remove.txt","type":"directory"},
        {"relative_path":"saved-only.txt","type":"file"}
    ]);
    saved["delete_items"] = serde_json::json!([
        {"relative_path":"gone.txt","type":"file"},
        {"relative_path":"old/file.txt","type":"file"}
    ]);
    saved["delete_roots"] = serde_json::json!([
        {"relative_path":"gone.txt","type":"file"},
        {"relative_path":"old/file.txt","type":"file"}
    ]);
    temp.child("saved.json")
        .write_str(&serde_json::to_string(&saved).unwrap())
        .unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--require-match",
            "--max-delete-items",
            "10",
            "--verify-plan",
            "saved.json",
            "keep.txt",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let compared = stderr.find("Compared fields:").unwrap();
    let field_names = [
        "root:",
        "patterns:",
        "modified_since:",
        "modified_before:",
        "size_at_least:",
        "size_below:",
        "direct_match_count:",
    ];
    let mut previous = compared;
    for field in field_names {
        let next = stderr[previous..].find(field).unwrap() + previous;
        assert!(next >= previous, "{stderr}");
        previous = next + field.len();
    }

    let newly_deleted = stderr.find("newly targeted for deletion: 3").unwrap();
    let no_longer_deleted = stderr
        .find("deletion targets no longer present: 1")
        .unwrap();
    let item_differences = stderr.find("Item differences:").unwrap();
    assert!(compared < newly_deleted);
    assert!(newly_deleted < no_longer_deleted);
    assert!(no_longer_deleted < item_differences);
    let categories = [
        "keep/delete section changed: 1",
        "item type changed: 2",
        "delete-root membership changed: 1",
        "current-side only: 1",
        "saved-side only: 2",
    ];
    previous = item_differences;
    for category in categories {
        let next = stderr[previous..].find(category).unwrap() + previous;
        assert!(next >= previous, "{stderr}");
        previous = next + category.len();
    }
    assert!(
        stderr.contains("remove.txt [file] (KEEP -> DELETE; type: directory -> file)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("old [directory] (KEEP -> DELETE; type unchanged)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("new.txt [file] (current-side only)"),
        "{stderr}"
    );
    assert!(stderr.contains("new delete roots: 3"), "{stderr}");
    assert!(stderr.contains("delete roots removed: 2"), "{stderr}");
    assert!(stderr.contains("delete roots: saved 2, current 3"));
    assert!(!stderr.contains("guards:"));
    for path in ["new.txt", "remove.txt"] {
        assert!(stderr.contains(path), "{stderr}");
    }
    for path in [
        "keep.txt",
        "remove.txt",
        "old/file.txt",
        "new.txt",
        "gone.txt",
    ] {
        assert!(stderr.contains(path), "{stderr}");
    }
    assert_eq!(output.stdout, current);
    root.child("remove.txt").assert("remove");
    root.child("old/file.txt").assert("old");
}

#[test]
fn verify_plan_examples_are_byte_sorted_and_limited_to_ten() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    let saved = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let mut saved: serde_json::Value = serde_json::from_slice(&saved).unwrap();
    let removed_roots: Vec<_> = (0..12)
        .map(|index| serde_json::json!({"relative_path": format!("gone-{index:02}.txt"), "type": "file"}))
        .collect();
    saved["delete_items"] = serde_json::json!(removed_roots);
    saved["delete_roots"] = saved["delete_items"].clone();
    temp.child("saved.json")
        .write_str(&serde_json::to_string(&saved).unwrap())
        .unwrap();
    for index in (0..12).rev() {
        root.child(format!("item-{index:02}.txt"))
            .write_str("remove")
            .unwrap();
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--verify-plan",
            "saved.json",
            "keep.txt",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("newly targeted for deletion: 12"),
        "{stderr}"
    );
    assert!(stderr.contains("current-side only: 12"), "{stderr}");
    let first = stderr.find("newly targeted for deletion: 12").unwrap();
    let end = stderr[first..]
        .find("deletion targets no longer present")
        .unwrap()
        + first;
    let examples = &stderr[first..end];
    let mut previous = 0;
    for index in 0..10 {
        let path = format!("item-{index:02}.txt");
        let next = examples.find(&path).unwrap();
        assert!(next >= previous, "{examples}");
        previous = next + path.len();
    }
    assert!(examples.contains("... 2 more omitted."), "{examples}");
    assert!(!examples.contains("item-10.txt"));
    assert!(!examples.contains("item-11.txt"));
    let roots = stderr
        .lines()
        .find(|line| line.contains("new delete root examples:"))
        .unwrap();
    assert!(stderr.contains("new delete roots: 12"), "{stderr}");
    assert!(stderr.contains("delete roots removed: 12"), "{stderr}");
    let removed = stderr
        .lines()
        .find(|line| line.contains("removed delete root examples:"))
        .unwrap();
    let mut last_new = 0;
    let mut last_removed = 0;
    for index in 0..10 {
        let next_new = roots.find(&format!("item-{index:02}.txt")).unwrap();
        let next_removed = removed.find(&format!("gone-{index:02}.txt")).unwrap();
        assert!(next_new >= last_new, "{roots}");
        assert!(next_removed >= last_removed, "{removed}");
        last_new = next_new + 1;
        last_removed = next_removed + 1;
    }
    assert!(roots.contains("; 2 more"), "{roots}");
    assert!(!roots.contains("item-10.txt"), "{roots}");
    assert!(!roots.contains("item-11.txt"), "{roots}");
    assert!(removed.contains("; 2 more"), "{removed}");
    assert!(!removed.contains("gone-10.txt"), "{removed}");
    assert!(!removed.contains("gone-11.txt"), "{removed}");
    assert_eq!(parse_json_stdout(&output)["schema_version"], 2);
    for index in 0..12 {
        root.child(format!("item-{index:02}.txt")).assert("remove");
    }
}

#[test]
fn verification_examples_escape_and_bound_input_paths_before_display() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    let saved = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "keep.txt",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    temp.child("saved.json").write_binary(&saved).unwrap();
    root.child(format!("{}secret-tail", "x".repeat(200)))
        .write_str("remove")
        .unwrap();
    let first_unicode_directory = root.child("日".repeat(80));
    first_unicode_directory.create_dir_all().unwrap();
    let second_unicode_directory = first_unicode_directory.child("日".repeat(80));
    second_unicode_directory.create_dir_all().unwrap();
    second_unicode_directory
        .child(format!("{}abcsecret-tail", "日".repeat(9)))
        .write_str("remove")
        .unwrap();
    root.child("bidi\u{202e}name.txt")
        .write_str("remove")
        .unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--dry-run",
            "--format",
            "json",
            "--verify-plan",
            "saved.json",
            "keep.txt",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("{}...", "x".repeat(200))),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!(
            "{}{}{}{}{}abc...",
            "日".repeat(80),
            "/",
            "日".repeat(80),
            "/",
            "日".repeat(9)
        )),
        "{stderr}"
    );
    assert!(stderr.contains(r"bidi\u{202e}name.txt"), "{stderr}");
    let root_examples = stderr
        .lines()
        .find(|line| line.contains("new delete root examples:"))
        .unwrap();
    assert!(
        root_examples.contains(r"bidi\u{202e}name.txt"),
        "{root_examples}"
    );
    assert!(!root_examples.contains("secret-tail"), "{root_examples}");
    assert!(!stderr.contains("secret-tail"), "{stderr}");
    assert!(!stderr.contains('\u{202e}'));
}
