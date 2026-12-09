use super::*;
use assert_fs::prelude::*;

#[test]
fn non_unicode_entries_fail_before_output_and_deletion() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    temp.child("nested").create_dir_all().unwrap();
    let first = temp
        .path()
        .join("nested")
        .join(support::non_unicode_name(0xff));
    let second = temp
        .path()
        .join("nested")
        .join(support::non_unicode_name(0xfe));
    std::fs::write(&first, "first").unwrap();
    std::fs::write(&second, "second").unwrap();

    for display in [
        [].as_slice(),
        ["--layout", "tree"].as_slice(),
        ["--layout", "flat"].as_slice(),
        ["--layout", "flat", "--sort-by-type"].as_slice(),
        ["--summary", "keep"].as_slice(),
        ["--summary", "delete"].as_slice(),
        ["--summary", "both"].as_slice(),
        ["--format", "json"].as_slice(),
    ] {
        for mode in [None, Some("--dry-run"), Some("--force")] {
            for pattern in ["keep.txt", ".", "nested/bad-\u{fffd}.txt"] {
                let output = Command::cargo_bin("remove-except")
                    .unwrap()
                    .current_dir(temp.path())
                    .args(display)
                    .args(mode)
                    .arg(pattern)
                    .write_stdin("yes\n")
                    .timeout(std::time::Duration::from_secs(10))
                    .assert()
                    .code(1)
                    .get_output()
                    .clone();

                assert!(
                    output.stdout.is_empty(),
                    "display: {display:?}, mode: {mode:?}"
                );
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(stderr.contains("cannot be represented as Unicode"));
                assert!(!stderr.contains("[y/N]"));
                temp.child("keep.txt").assert("keep");
                temp.child("remove.txt").assert("remove");
                assert_eq!(std::fs::read(&first).unwrap(), b"first");
                assert_eq!(std::fs::read(&second).unwrap(), b"second");
            }
        }
    }
    for options in [
        ["--pager", "always"].as_slice(),
        ["--pager", "never"].as_slice(),
        ["--dry-run", "--pager", "always"].as_slice(),
        ["--patterns-from-stdin"].as_slice(),
        ["--patterns-from-stdin", "--force"].as_slice(),
    ] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(options)
            .arg("keep.txt")
            .write_stdin(".\n")
            .timeout(std::time::Duration::from_secs(10))
            .assert()
            .code(1)
            .get_output()
            .clone();
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("cannot be represented as Unicode")
        );
        temp.child("remove.txt").assert("remove");
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
    }
}

#[test]
fn unicode_paths_remain_lossless_in_json() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root-\u{fffd}");
    root.create_dir_all().unwrap();
    let mut names = vec!["bad-\u{fffd}.txt", "bad-é.txt"];
    #[cfg(unix)]
    names.extend(["line\nbreak.txt", r"back\slash.txt"]);
    for name in &names {
        root.child(name).write_str(name).unwrap();
    }
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(root.path())
        .args(["--dry-run", "--format", "json", "."])
        .assert()
        .success()
        .get_output()
        .clone();
    let plan = parse_json_stdout(&output);
    names.sort_unstable();
    assert_eq!(relative_paths(&plan, "keep_items"), names);
    assert!(relative_paths(&plan, "delete_items").is_empty());
    assert_eq!(plan["direct_match_count"], names.len());
    assert_eq!(
        plan["root"],
        std::fs::canonicalize(root.path())
            .unwrap()
            .to_str()
            .unwrap()
    );
    for name in names {
        root.child(name).assert(name);
    }
}

#[test]
fn non_unicode_roots_fail_before_output_and_deletion() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.path().join(support::non_unicode_name(0xff));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("remove.txt"), "remove").unwrap();

    for explicit_root in [true, false] {
        for format in ["human", "json"] {
            for mode in [None, Some("--dry-run"), Some("--force")] {
                let mut command = Command::cargo_bin("remove-except").unwrap();
                if explicit_root {
                    command.current_dir(temp.path()).arg("--root").arg(&root);
                } else {
                    command.current_dir(&root);
                }
                let output = command
                    .args(["--format", format])
                    .args(mode)
                    .arg("missing")
                    .write_stdin("yes\n")
                    .timeout(std::time::Duration::from_secs(10))
                    .assert()
                    .code(1)
                    .get_output()
                    .clone();
                assert!(output.stdout.is_empty());
                assert!(
                    String::from_utf8_lossy(&output.stderr)
                        .contains("cannot be represented as Unicode")
                );
                assert_eq!(std::fs::read(root.join("remove.txt")).unwrap(), b"remove");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn non_unicode_link_names_and_resolved_roots_are_rejected() {
    let temp = assert_fs::TempDir::new().unwrap();
    let target = assert_fs::TempDir::new().unwrap();
    let invalid_root = target.path().join(support::non_unicode_name(0xff));
    std::fs::create_dir(&invalid_root).unwrap();
    std::fs::write(invalid_root.join("outside.txt"), "outside").unwrap();
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&invalid_root, &link).unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .arg("--root")
        .arg(&link)
        .args(["--force", "."])
        .assert()
        .code(1)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be represented as Unicode"));

    let invalid_link = temp.path().join(support::non_unicode_name(0xfe));
    std::os::unix::fs::symlink(target.path().join("missing"), &invalid_link).unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "."])
        .assert()
        .code(1)
        .get_output()
        .clone();
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be represented as Unicode"));
    assert!(
        std::fs::symlink_metadata(invalid_link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read(invalid_root.join("outside.txt")).unwrap(),
        b"outside"
    );
}

#[cfg(unix)]
#[test]
// Verify JSON output fails before printing or deleting when a path is not valid Unicode.
fn json_rejects_non_unicode_paths_before_output() {
    use std::os::unix::ffi::OsStrExt;

    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    let invalid_name = std::ffi::OsStr::from_bytes(b"bad-\xff.txt");
    std::fs::write(temp.path().join(invalid_name), "remove").unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--format", "json", "keep.txt"])
        .assert()
        .code(1)
        .get_output()
        .clone();

    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be represented as Unicode"));
    assert!(temp.path().join(invalid_name).exists());
}

#[test]
// Verify invalid patterns and roots use the input-error exit code.
fn validation_errors_use_exit_code_two() {
    let temp = assert_fs::TempDir::new().unwrap();

    for pattern in ["[", "{", "}", "a{b"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .current_dir(temp.path())
            .args(["--dry-run", pattern])
            .assert()
            .code(2)
            .get_output()
            .clone();
        assert!(String::from_utf8_lossy(&output.stderr).contains("Invalid glob pattern"));
    }
    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--root", "missing-directory", "keep.txt"])
        .assert()
        .code(2);
}

#[test]
// Verify help documents pipeline options and exit codes.
fn help_documents_pipeline_options_and_exit_codes() {
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8_lossy(&output);
    let normalized = output.split_whitespace().collect::<Vec<_>>().join(" ");

    assert!(output.contains("--patterns-from-stdin"));
    assert!(output.contains("--size-at-least <BYTES>"));
    assert!(output.contains("--size-below <BYTES>"));
    assert!(output.contains("--require-match"));
    assert!(output.contains("--max-delete-items"));
    assert!(output.contains("guards"));
    assert!(output.contains("guard_violations"));
    assert!(output.contains("--format <FORMAT>"));
    assert!(output.contains("schema_version 2"));
    assert!(normalized.contains("ASCII decimal byte counts in the u64 range"));
    assert!(output.contains("Exit codes:"));
    assert!(output.contains("A dry-run violation does not itself change the exit code"));
    assert!(normalized.contains("cancellation exits 3"));
    assert!(normalized.contains("viewer startup or terminal errors exit 1"));
    assert!(normalized.contains("Pending viewer input is discarded"));
    assert!(normalized.contains("Only newline-terminated y/yes confirms"));
    for code in [
        "0 Plan shown or deletion completed",
        "1 Runtime error",
        "2 Invalid arguments",
        "3 Viewing cancelled",
    ] {
        assert!(normalized.contains(code), "{code}");
    }
}

#[test]
fn long_help_places_details_with_options_and_has_no_redirected_color() {
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .arg("--help")
        .env("NO_COLOR", "1")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(!output.contains(&0x1b));
    let help = String::from_utf8(output).unwrap();
    let arguments = help
        .split_once("Arguments:")
        .unwrap()
        .1
        .split_once("Options:")
        .unwrap()
        .0
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(arguments.contains(
        "When patterns are supplied, direct matches must match at least one pattern and all other active keep conditions."
    ));
    assert!(!arguments.contains("Any match keeps an item."));
    let stdin_details = help
        .split_once("--patterns-from-stdin")
        .unwrap()
        .1
        .split_once("--modified-since")
        .unwrap()
        .0
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(stdin_details.contains(
        "When confirmation is required, read it from the controlling terminal; without one, nothing is deleted. --force skips confirmation."
    ));
    for (option, next, detail) in [
        ("--patterns-from-stdin", "--modified-since", "UTF-8"),
        (
            "--modified-since",
            "--modified-before",
            "YYYY-MM-DDTHH:MM[:SS]",
        ),
        ("--size-at-least", "--size-below", "ASCII decimal"),
        (
            "--require-match",
            "--max-delete-items",
            "direct keep-match count",
        ),
        ("--format", "--pager", "schema_version 2"),
    ] {
        let start = help.find(option).unwrap();
        let end = start + help[start..].find(next).unwrap();
        assert!(help[start..end].contains(detail), "{detail}");
    }
}

#[test]
fn redirected_help_uses_fallback_width_without_color() {
    for flag in ["-h", "--help"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .arg(flag)
            .env("NO_COLOR", "1")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        assert!(!output.contains(&0x1b));

        let rendered = String::from_utf8(output).unwrap();
        let help = console::strip_ansi_codes(&rendered);
        let widest_line = help
            .lines()
            .map(console::measure_text_width)
            .max()
            .unwrap_or(0);
        assert_eq!(
            widest_line, 80,
            "{flag} has an unexpected redirected output width"
        );
    }
}

#[test]
fn help_usage_uses_the_invoked_binary_name() {
    let binary_name = std::path::Path::new(env!("CARGO_BIN_EXE_remove-except"))
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    for flag in ["-h", "--help"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .arg(flag)
            .env("NO_COLOR", "1")
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let help = String::from_utf8(output).unwrap();
        assert!(
            help.lines()
                .any(|line| line.starts_with(&format!("Usage: {binary_name} "))),
            "{flag} did not use the invoked binary name {binary_name:?}:\n{help}"
        );
    }
}

#[test]
fn help_groups_options_and_preserves_safety_guidance() {
    for flag in ["-h", "--help"] {
        let output = Command::cargo_bin("remove-except")
            .unwrap()
            .arg(flag)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let help = String::from_utf8(output).unwrap();
        let normalized = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(help.contains("processing root"));
        assert!(help.contains("--dry-run without --summary"));
        let headings = [
            "Selection:",
            "Execution and safety:",
            "Output:",
            "Shell completion:",
        ];
        let positions: Vec<_> = headings
            .iter()
            .map(|heading| help.find(heading).unwrap())
            .collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        if flag == "--help" {
            for detail in [
                "Keep conditions:",
                "direct matches and their required ancestors",
                "everything under the processing root becomes a deletion target",
                "only regular files directly match",
                "Safety guards:",
                "before human preview, viewing, confirmation, or deletion",
                "--force cannot bypass either",
                "Enter and y never approve deletion in the viewer",
                "nothing is printed to stdout or deleted (exit code 1)",
                "remove-except --dry-run keep.txt",
                "Only newline-terminated y/yes confirms",
                "including when there are no deletion targets",
                "directory descendants count",
                "When confirmation is required, read it from the controlling terminal; without one, nothing is deleted",
            ] {
                assert!(normalized.contains(detail), "missing help detail: {detail}");
            }
            assert!(!help.contains('\u{1b}'));
        } else {
            let arguments = help
                .split_once("Arguments:")
                .unwrap()
                .1
                .split_once("Options:")
                .unwrap()
                .0
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            assert!(arguments.contains("* matches one level, ? one Unicode scalar, ** recurses"));
            assert!(arguments.contains(
                "Direct matches meet all active time and size conditions and at least one pattern if supplied"
            ));
            assert!(arguments.contains(
                "With time or size filters, only regular files directly match; links and empty directories may be deleted. Required ancestors are kept."
            ));
            assert!(!arguments.contains("any match keeps an item"));
            assert!(!arguments.contains("direct matches require any pattern"));
            assert!(!help.contains('\u{1b}'));
            for line in help.lines() {
                assert!(
                    line.chars().count() <= 80,
                    "short help line too long: {line}"
                );
            }
            assert!(help.contains("Skip the confirmation prompt, not validation or safety guards"));
            assert!(!help.contains("Keep conditions:"));
        }
    }
}

#[test]
fn help_documents_modification_time_formats() {
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let output = String::from_utf8_lossy(&output);
    let normalized = output.split_whitespace().collect::<Vec<_>>().join(" ");

    assert!(normalized.contains("YYYY-MM-DDTHH:MM[:SS]"));
    assert!(normalized.contains("YYYY-MM-DD HH:MM[:SS]"));
    assert!(normalized.contains("Date-times may include Z or +/-HH:MM"));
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
    assert!(output.stdout.is_empty());
    assert!(stderr.contains("SAFETY GUARD: --require-match"));
    assert!(stderr.contains("SAFETY GUARD: --max-delete-items"));
    assert!(stderr.contains("Deletion rejected by safety guards; nothing was removed."));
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
        assert!(output.stdout.is_empty());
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
