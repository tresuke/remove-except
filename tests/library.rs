use assert_fs::prelude::*;
use remove_except::{
    ItemType, ModifiedRange, PlanOptions, RemovalPlan, SizeRange, ValidationError, build_plan,
    build_plan_with_options,
};
#[cfg(windows)]
use std::path::Path;
use std::time::{Duration, SystemTime};

mod support;

fn assert_removal_plan_invariants(plan: &RemovalPlan, expected: &[(&str, ItemType)]) {
    use std::collections::BTreeMap;

    let keep: BTreeMap<_, _> = plan
        .keep_items()
        .iter()
        .map(|item| (item.relative_path(), item.item_type()))
        .collect();
    assert_eq!(keep.len(), plan.keep_items().len());

    let deleted: BTreeMap<_, _> = plan
        .delete_items()
        .iter()
        .map(|item| (item.relative_path(), item.item_type()))
        .collect();
    assert_eq!(deleted.len(), plan.delete_items().len());

    let mut previous_keep = None;
    for item in plan.keep_items() {
        if let Some(previous) = previous_keep {
            assert!(previous < item.relative_path());
        }
        previous_keep = Some(item.relative_path());
    }

    let mut previous_delete = None;
    for item in plan.delete_items() {
        if let Some(previous) = previous_delete {
            assert!(previous < item.relative_path());
        }
        previous_delete = Some(item.relative_path());
    }

    assert!(
        plan.keep_items()
            .iter()
            .all(|item| !deleted.contains_key(item.relative_path()))
    );
    let actual: BTreeMap<_, _> = keep
        .iter()
        .chain(&deleted)
        .map(|(&path, &kind)| (path, kind))
        .collect();
    assert_eq!(actual, expected.iter().copied().collect());

    for path in keep.keys() {
        let mut ancestor = *path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            assert_eq!(keep.get(parent), Some(&ItemType::Directory));
            ancestor = parent;
        }
    }

    let roots: BTreeMap<_, _> = plan
        .delete_roots()
        .iter()
        .map(|item| (item.relative_path(), item.item_type()))
        .collect();
    assert_eq!(roots.len(), plan.delete_roots().len());

    let mut previous_root = None;
    for item in plan.delete_roots() {
        if let Some(previous) = previous_root {
            assert!(previous < item.relative_path());
        }
        previous_root = Some(item.relative_path());
        assert_eq!(deleted.get(item.relative_path()), Some(&item.item_type()));
    }

    for root in roots.keys() {
        for parent in roots.keys() {
            if root != parent {
                assert!(!root.starts_with(&format!("{parent}/")));
                assert!(!parent.starts_with(&format!("{root}/")));
            }
        }
    }

    for path in deleted.keys() {
        let covered = roots.keys().any(|root| {
            path == root
                || (path.starts_with(root) && path.as_bytes().get(root.len()) == Some(&b'/'))
        });
        assert!(covered, "{path} is not covered by delete_roots");
    }

    for path in keep.keys() {
        assert!(
            !roots.keys().any(|root| {
                path == root
                    || (path.starts_with(root) && path.as_bytes().get(root.len()) == Some(&b'/'))
            }),
            "{path} is kept beneath a delete root"
        );
    }

    assert!(plan.direct_match_count() <= plan.keep_items().len());
}

#[test]
fn removal_plan_generic_invariants_hold_for_sparse_no_match_and_all_kept_plans() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep/nested/keep.txt")
        .write_str("keep")
        .unwrap();
    temp.child("remove/nested/deep.txt")
        .write_str("remove")
        .unwrap();
    temp.child("sibling.txt").write_str("remove").unwrap();

    let expected = [
        ("keep", ItemType::Directory),
        ("keep/nested", ItemType::Directory),
        ("keep/nested/keep.txt", ItemType::File),
        ("remove", ItemType::Directory),
        ("remove/nested", ItemType::Directory),
        ("remove/nested/deep.txt", ItemType::File),
        ("sibling.txt", ItemType::File),
    ];

    let sparse = build_plan(temp.path(), &["keep/nested/keep.txt".to_owned()]).unwrap();
    assert_removal_plan_invariants(&sparse, &expected);
    assert_eq!(sparse.direct_match_count(), 1);
    assert_eq!(
        sparse
            .keep_items()
            .iter()
            .map(|item| item.relative_path())
            .collect::<Vec<_>>(),
        ["keep", "keep/nested", "keep/nested/keep.txt"]
    );
    assert_eq!(
        sparse
            .delete_roots()
            .iter()
            .map(|item| item.relative_path())
            .collect::<Vec<_>>(),
        ["remove", "sibling.txt"]
    );

    let no_match = build_plan(temp.path(), &["missing.txt".to_owned()]).unwrap();
    assert_removal_plan_invariants(&no_match, &expected);
    assert_eq!(no_match.direct_match_count(), 0);
    assert!(no_match.keep_items().is_empty());
    assert_eq!(
        no_match
            .delete_roots()
            .iter()
            .map(|item| item.relative_path())
            .collect::<Vec<_>>(),
        ["keep", "remove", "sibling.txt"]
    );

    let all_kept = build_plan(temp.path(), &[".".to_owned()]).unwrap();
    assert_removal_plan_invariants(&all_kept, &expected);
    assert_eq!(all_kept.direct_match_count(), expected.len());

    temp.child("keep/nested/keep.txt").assert("keep");
    temp.child("remove/nested/deep.txt").assert("remove");
    temp.child("sibling.txt").assert("remove");
}

#[test]
fn modified_ranges_validate_bounds_and_retain_system_time_precision() {
    let start = SystemTime::UNIX_EPOCH + Duration::from_nanos(123_456_700);
    let end = start + Duration::from_nanos(100);
    for (since, before) in [
        (None, None),
        (Some(start), Some(start)),
        (Some(end), Some(start)),
    ] {
        assert!(
            ModifiedRange::new(since, before)
                .unwrap_err()
                .downcast_ref::<ValidationError>()
                .is_some()
        );
    }
    let range = ModifiedRange::new(Some(start), Some(end)).unwrap();
    assert_eq!(range.since(), Some(start));
    assert_eq!(range.before(), Some(end));
    let temp = assert_fs::TempDir::new().unwrap();
    let plan = build_plan_with_options(temp.path(), &[], &PlanOptions::new(range.clone())).unwrap();
    assert_eq!(plan.modified_range(), Some(&range));
}

#[test]
fn size_ranges_validate_bounds_and_keep_byte_precision() {
    for (at_least, below) in [
        (None, None),
        (None, Some(0)),
        (Some(4), Some(4)),
        (Some(5), Some(4)),
    ] {
        assert!(
            SizeRange::new(at_least, below)
                .unwrap_err()
                .downcast_ref::<ValidationError>()
                .is_some()
        );
    }

    let range = SizeRange::new(Some(3), Some(5)).unwrap();
    assert_eq!(range.at_least(), Some(3));
    assert_eq!(range.below(), Some(5));

    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("empty").write_str("").unwrap();
    temp.child("small").write_str("ab").unwrap();
    temp.child("lower").write_str("abc").unwrap();
    temp.child("inside").write_str("abcd").unwrap();
    temp.child("upper").write_str("abcde").unwrap();
    let options = PlanOptions::default().with_size_range(range.clone());
    let plan = build_plan_with_options(temp.path(), &[], &options).unwrap();
    let kept: Vec<_> = plan
        .keep_items()
        .iter()
        .map(|item| item.relative_path())
        .collect();
    assert_eq!(kept, ["inside", "lower"]);
    assert_eq!(plan.direct_match_count(), 2);
    assert_eq!(plan.size_range(), Some(&range));
}

#[test]
fn size_only_zero_lower_bound_keeps_empty_files() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("empty").write_str("").unwrap();
    temp.child("nonempty").write_str("x").unwrap();
    let options = PlanOptions::default().with_size_range(SizeRange::new(Some(0), None).unwrap());
    let plan = build_plan_with_options(temp.path(), &[], &options).unwrap();
    assert_eq!(plan.direct_match_count(), 2);
    assert_eq!(
        plan.keep_items()
            .iter()
            .map(|item| item.relative_path())
            .collect::<Vec<_>>(),
        ["empty", "nonempty"]
    );
}

#[test]
fn size_range_combines_patterns_and_time_and_keeps_only_file_ancestors() {
    let temp = assert_fs::TempDir::new().unwrap();
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (name, contents, modified) in [
        ("dir/keep.txt", "keep", start),
        ("dir/too-small.txt", "x", start),
        ("dir/too-large.txt", "large", start),
        (
            "dir/outside-time.txt",
            "stay",
            start - Duration::from_secs(1),
        ),
        ("other.txt", "keep", start),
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
    temp.child("dir/empty").create_dir_all().unwrap();
    let options = PlanOptions::new(ModifiedRange::new(Some(start), None).unwrap())
        .with_size_range(SizeRange::new(Some(2), Some(5)).unwrap());
    let plan = build_plan_with_options(temp.path(), &["dir".to_owned()], &options).unwrap();
    let kept: Vec<_> = plan
        .keep_items()
        .iter()
        .map(|item| item.relative_path())
        .collect();
    assert_eq!(kept, ["dir", "dir/keep.txt"]);
    assert_eq!(plan.direct_match_count(), 1);
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "dir/empty")
    );
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "dir/too-small.txt")
    );
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "dir/too-large.txt")
    );
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "dir/outside-time.txt")
    );
}

#[test]
fn api_accepts_bound_at_cli_upper_limit() {
    let temp = assert_fs::TempDir::new().unwrap();
    let file = temp.child("file.txt");
    file.write_str("data").unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let handle = std::fs::OpenOptions::new()
        .write(true)
        .open(file.path())
        .unwrap();
    handle.set_modified(time).unwrap();
    drop(handle);
    assert_eq!(
        std::fs::metadata(file.path()).unwrap().modified().unwrap(),
        time
    );
    let bound = SystemTime::UNIX_EPOCH + Duration::from_secs(253_370_764_800);
    let range = ModifiedRange::new(None, Some(bound)).unwrap();
    let plan = build_plan_with_options(temp.path(), &[], &PlanOptions::new(range)).unwrap();
    assert_eq!(plan.modified_range().unwrap().before(), Some(bound));
    assert_eq!(plan.direct_match_count(), 1);
}

#[test]
fn fractional_api_bounds_do_not_round_file_times() {
    let temp = assert_fs::TempDir::new().unwrap();
    let file = temp.child("file.txt");
    file.write_str("data").unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let handle = std::fs::OpenOptions::new()
        .write(true)
        .open(file.path())
        .unwrap();
    handle.set_modified(time).unwrap();
    drop(handle);
    assert_eq!(
        std::fs::metadata(file.path()).unwrap().modified().unwrap(),
        time
    );
    let after = time + Duration::from_nanos(100);
    let keep = PlanOptions::new(ModifiedRange::new(None, Some(after)).unwrap());
    let delete = PlanOptions::new(ModifiedRange::new(Some(after), None).unwrap());
    assert_eq!(
        build_plan_with_options(temp.path(), &[], &keep)
            .unwrap()
            .direct_match_count(),
        1
    );
    assert_eq!(
        build_plan_with_options(temp.path(), &[], &delete)
            .unwrap()
            .direct_match_count(),
        0
    );
}

#[test]
fn modification_time_reflects_updates_through_hard_links() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("original").write_str("data").unwrap();
    std::fs::hard_link(temp.path().join("original"), temp.path().join("alias")).unwrap();
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let handle = std::fs::OpenOptions::new()
        .write(true)
        .open(temp.path().join("alias"))
        .unwrap();
    handle.set_modified(time).unwrap();
    drop(handle);
    assert_eq!(
        std::fs::metadata(temp.path().join("original"))
            .unwrap()
            .modified()
            .unwrap(),
        time
    );
    let options = PlanOptions::new(ModifiedRange::new(Some(time), None).unwrap());
    let plan = build_plan_with_options(temp.path(), &["original".to_owned()], &options).unwrap();
    assert_eq!(plan.direct_match_count(), 1);
    assert_eq!(plan.keep_items()[0].relative_path(), "original");
}

#[test]
fn modified_range_combines_patterns_and_keeps_only_matching_files_and_ancestors() {
    let temp = assert_fs::TempDir::new().unwrap();
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let end = start + Duration::from_secs(10);
    for (name, time) in [
        ("dir/at-start.txt", start),
        ("dir/inside.txt", end - Duration::from_millis(1)),
        ("dir/at-end.txt", end),
        ("other.txt", start),
    ] {
        let file = temp.child(name);
        file.write_str("data").unwrap();
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(file.path())
            .unwrap();
        handle.set_modified(time).unwrap();
        drop(handle);
        assert_eq!(
            std::fs::metadata(file.path()).unwrap().modified().unwrap(),
            time
        );
    }
    temp.child("empty").create_dir_all().unwrap();
    let range = ModifiedRange::new(Some(start), Some(end)).unwrap();
    let options = PlanOptions::new(range);
    let plan = build_plan_with_options(temp.path(), &["dir".to_owned()], &options).unwrap();
    let kept: Vec<_> = plan
        .keep_items()
        .iter()
        .map(|item| item.relative_path())
        .collect();
    assert_eq!(kept, ["dir", "dir/at-start.txt", "dir/inside.txt"]);
    assert_eq!(plan.direct_match_count(), 2);
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "empty")
    );
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "dir/at-end.txt")
    );
    let plan = build_plan_with_options(temp.path(), &[], &options).unwrap();
    assert_eq!(plan.direct_match_count(), 3);
    assert!(
        plan.keep_items()
            .iter()
            .any(|item| item.relative_path() == "other.txt")
    );
}

#[test]
fn non_unicode_entries_are_runtime_errors_without_mutation() {
    let temp = assert_fs::TempDir::new().unwrap();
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
    std::fs::create_dir(&second).unwrap();
    std::fs::write(second.join("child.txt"), "child").unwrap();

    for pattern in ["keep.txt", ".", "nested/bad-\u{fffd}.txt"] {
        let error = build_plan(temp.path(), &[pattern.to_owned()]).unwrap_err();
        assert!(error.downcast_ref::<ValidationError>().is_none());
        assert!(
            error
                .to_string()
                .contains("cannot be represented as Unicode")
        );
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(second.join("child.txt")).unwrap(), b"child");
    }
}

#[test]
fn non_unicode_roots_are_runtime_errors_even_when_empty() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.path().join(support::non_unicode_name(0xff));
    std::fs::create_dir(&root).unwrap();

    let error = build_plan(&root, &[".".to_owned()]).unwrap_err();
    assert!(error.downcast_ref::<ValidationError>().is_none());
    assert!(
        error
            .to_string()
            .contains("cannot be represented as Unicode")
    );
    assert!(root.is_dir());
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
}

#[test]
fn valid_unicode_replacement_characters_remain_distinct_paths() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root = temp.child("root-\u{fffd}");
    root.child("bad-\u{fffd}.txt")
        .write_str("replacement")
        .unwrap();
    root.child("bad-é.txt").write_str("accent").unwrap();

    let plan = build_plan(root.path(), &["bad-\u{fffd}.txt".to_owned()]).unwrap();
    assert_eq!(plan.direct_match_count(), 1);
    assert_eq!(plan.keep_items().len(), 1);
    assert_eq!(plan.keep_items()[0].relative_path(), "bad-\u{fffd}.txt");
    assert_eq!(plan.delete_items().len(), 1);
    assert_eq!(plan.delete_items()[0].relative_path(), "bad-é.txt");
    root.child("bad-\u{fffd}.txt").assert("replacement");
    root.child("bad-é.txt").assert("accent");
}

#[cfg(unix)]
#[test]
fn unicode_links_do_not_require_unicode_targets() {
    let temp = assert_fs::TempDir::new().unwrap();
    let outside = assert_fs::TempDir::new().unwrap();
    let target = outside.path().join(support::non_unicode_name(0xff));
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join(support::non_unicode_name(0xfe)), "outside").unwrap();
    std::os::unix::fs::symlink(&target, temp.path().join("link")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join(support::non_unicode_name(0xfd)),
        temp.path().join("dangling"),
    )
    .unwrap();

    let plan = build_plan(temp.path(), &["link".to_owned()]).unwrap();
    assert_eq!(plan.keep_items().len(), 1);
    assert_eq!(plan.keep_items()[0].item_type(), ItemType::Symlink);
    assert_eq!(plan.delete_items().len(), 1);
    assert_eq!(plan.delete_items()[0].relative_path(), "dangling");
    assert_eq!(
        std::fs::read(target.join(support::non_unicode_name(0xfe))).unwrap(),
        b"outside"
    );
    let alias = outside.path().join(support::non_unicode_name(0xfc));
    std::os::unix::fs::symlink(temp.path(), &alias).unwrap();
    let aliased_plan = build_plan(&alias, &["link".to_owned()]).unwrap();
    assert_eq!(
        aliased_plan.root(),
        std::fs::canonicalize(temp.path()).unwrap()
    );
}

#[test]
fn public_getters_describe_a_non_mutating_removal_plan() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep/important.txt").write_str("keep").unwrap();
    temp.child("keep/remove.txt").write_str("remove").unwrap();
    temp.child("other.md").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    let patterns = ["keep/important.txt".to_owned(), "*.md".to_owned()];

    let plan = build_plan(temp.path(), &patterns).unwrap();

    assert_eq!(plan.root(), std::fs::canonicalize(temp.path()).unwrap());
    assert_eq!(plan.direct_match_count(), 2);
    assert_eq!(plan.keep_items().len(), 3);
    assert_eq!(plan.delete_items().len(), 2);
    assert_eq!(plan.delete_roots().len(), 2);
    assert!(plan.keep_items().iter().any(|item| {
        item.relative_path() == "keep/important.txt" && item.item_type() == ItemType::File
    }));
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.path() == plan.root().join("keep/remove.txt"))
    );

    temp.child("keep/important.txt").assert("keep");
    temp.child("keep/remove.txt").assert("remove");
    temp.child("other.md").assert("keep");
    temp.child("remove.txt").assert("remove");
}

#[test]
fn public_api_reports_invalid_patterns_without_relying_on_error_text() {
    let temp = assert_fs::TempDir::new().unwrap();

    assert!(build_plan(temp.path(), &[String::new()]).is_err());
}

#[test]
fn validation_errors_are_identifiable_by_type() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file.txt").write_str("file").unwrap();
    let root = temp.path();

    for (root, patterns) in [
        (root.to_path_buf(), vec![]),
        (root.to_path_buf(), vec![String::new()]),
        (root.to_path_buf(), vec!["[".to_owned()]),
        (root.to_path_buf(), vec!["../outside".to_owned()]),
        (root.join("missing"), vec!["*".to_owned()]),
        (root.join("file.txt"), vec!["*".to_owned()]),
    ] {
        let error = build_plan(&root, &patterns).unwrap_err();
        assert!(
            error.downcast_ref::<ValidationError>().is_some(),
            "root: {}, patterns: {patterns:?}",
            root.display()
        );
    }
}

#[test]
fn public_api_rejects_parent_traversal_and_absolute_paths_outside_root() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("root/keep.txt").write_str("keep").unwrap();
    temp.child("sibling/outside.txt")
        .write_str("outside")
        .unwrap();
    let root = temp.path().join("root");

    assert!(build_plan(&root, &["../sibling/*".to_owned()]).is_err());

    let outside_pattern = temp.path().join("sibling/*").to_string_lossy().into_owned();
    assert!(build_plan(&root, &[outside_pattern]).is_err());

    temp.child("root/keep.txt").assert("keep");
    temp.child("sibling/outside.txt").assert("outside");
}

#[test]
fn public_delete_roots_contain_only_top_level_delete_items() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove/nested/deep.txt")
        .write_str("remove")
        .unwrap();

    let plan = build_plan(temp.path(), &["keep.txt".to_owned()]).unwrap();

    assert_eq!(plan.delete_items().len(), 3);
    assert_eq!(plan.delete_roots().len(), 1);
    assert_eq!(plan.delete_roots()[0].relative_path(), "remove");
    assert!(plan.delete_items().iter().any(|item| {
        item.relative_path() == "remove/nested/deep.txt" && item.item_type() == ItemType::File
    }));
    temp.child("remove/nested/deep.txt").assert("remove");
}

#[test]
fn dot_patterns_keep_the_entire_processing_root() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("top.txt").write_str("top").unwrap();
    temp.child("nested/child.txt").write_str("child").unwrap();

    for pattern in [".", "./"] {
        let plan = build_plan(temp.path(), &[pattern.to_owned()]).unwrap();

        assert_eq!(plan.keep_items().len(), 3, "pattern: {pattern}");
        assert_eq!(plan.delete_items().len(), 0, "pattern: {pattern}");
        assert_eq!(plan.delete_roots().len(), 0, "pattern: {pattern}");
    }

    temp.child("top.txt").assert("top");
    temp.child("nested/child.txt").assert("child");
}

#[test]
fn case_matching_uses_windows_simple_fold_and_ubuntu_sensitive_rules() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("Ä.txt").write_str("umlaut").unwrap();
    temp.child("Keep/kept.txt").write_str("kelvin").unwrap();
    temp.child("ß.txt").write_str("sharp s").unwrap();
    let patterns = [
        "ä.txt".to_owned(),
        "Keep/kept.txt".to_owned(),
        "SS.txt".to_owned(),
    ];

    let plan = build_plan(temp.path(), &patterns).unwrap();

    assert_eq!(plan.direct_match_count(), if cfg!(windows) { 2 } else { 0 });
    assert_eq!(plan.keep_items().is_empty(), !cfg!(windows));
    assert!(
        plan.keep_items()
            .iter()
            .any(|item| { item.relative_path() == "Ä.txt" && item.item_type() == ItemType::File })
            == cfg!(windows)
    );
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "ß.txt")
    );
    temp.child("Ä.txt").assert("umlaut");
    temp.child("Keep/kept.txt").assert("kelvin");
    temp.child("ß.txt").assert("sharp s");
}

#[cfg(windows)]
#[test]
fn rejects_windows_drive_relative_root() {
    let error = build_plan(Path::new("C:folder"), &["*".to_owned()]).unwrap_err();
    assert!(error.to_string().contains("Drive-relative root"));
}

#[test]
// Verify missing patterns, empty patterns, and invalid globs are rejected.
fn rejects_empty_and_invalid_patterns() {
    let temp = assert_fs::TempDir::new().unwrap();

    let missing_error = build_plan(temp.path(), &[]).unwrap_err();
    assert!(missing_error.to_string().contains("At least one pattern"));

    let empty_error = build_plan(temp.path(), &[String::new()]).unwrap_err();
    assert!(
        empty_error
            .to_string()
            .contains("Pattern must not be empty")
    );

    let invalid_error = build_plan(temp.path(), &["[".to_owned()]).unwrap_err();
    assert!(invalid_error.to_string().contains("Invalid glob pattern"));
}

#[test]
// Verify a non-directory path is rejected as the processing root.
fn rejects_non_directory_root() {
    let temp = assert_fs::TempDir::new().unwrap();
    let root_file = temp.child("root.txt");
    root_file.write_str("not a directory").unwrap();

    let error = build_plan(root_file.path(), &["*".to_owned()]).unwrap_err();

    assert!(error.to_string().contains("Root path is not a directory"));
}

#[test]
// Verify matched items and ancestors are kept and all other items are planned for deletion.
fn keeps_matching_item_and_its_ancestors() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep/nested/file.txt")
        .write_str("keep")
        .unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let plan = build_plan(temp.path(), &["keep/nested/file.txt".to_owned()]).unwrap();

    assert_eq!(plan.direct_match_count(), 1);
    assert_eq!(plan.keep_items().len(), 3);
    assert!(
        plan.keep_items()
            .iter()
            .any(|item| item.relative_path() == "keep/nested/file.txt")
    );
    assert_eq!(plan.delete_items().len(), 1);
    assert_eq!(plan.delete_items()[0].relative_path(), "remove.txt");
    assert_eq!(plan.delete_items()[0].item_type(), ItemType::File);
    assert_eq!(plan.delete_roots().len(), 1);
}

#[test]
// Verify a literal directory pattern keeps the entire subtree.
fn directory_prefix_keeps_its_contents() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep/deep/file.txt").write_str("keep").unwrap();
    temp.child("remove/file.txt").write_str("remove").unwrap();

    let plan = build_plan(temp.path(), &["keep".to_owned()]).unwrap();

    assert_eq!(plan.direct_match_count(), 3);
    assert_eq!(plan.keep_items().len(), 3);
    assert!(
        plan.keep_items()
            .iter()
            .any(|item| item.relative_path() == "keep/deep/file.txt")
    );
    assert_eq!(plan.delete_items().len(), 2);
    assert_eq!(plan.delete_roots().len(), 1);
    assert_eq!(plan.delete_roots()[0].relative_path(), "remove");
}

#[test]
fn plans_tree_deeper_than_walkdir_two_default_open_limit() {
    const DEPTH: usize = 24;

    let temp = assert_fs::TempDir::new().unwrap();
    let components: Vec<_> = (0..DEPTH).map(|level| format!("level-{level}")).collect();
    let relative_file = format!("{}/keep.txt", components.join("/"));
    let mut directory = temp.path().to_path_buf();
    for component in &components {
        directory.push(component);
        std::fs::create_dir(&directory).unwrap();
    }
    std::fs::write(directory.join("keep.txt"), "keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();

    let plan = build_plan(temp.path(), std::slice::from_ref(&relative_file)).unwrap();

    assert_eq!(plan.direct_match_count(), 1);
    assert_eq!(plan.keep_items().len(), DEPTH + 1);
    assert!(
        plan.keep_items()
            .iter()
            .any(|item| item.relative_path() == relative_file)
    );
    assert_eq!(plan.delete_items().len(), 1);
    assert_eq!(plan.delete_items()[0].relative_path(), "remove.txt");
}

#[test]
// Verify `*` matches one level and `**` matches paths at multiple levels.
fn globstar_matches_nested_paths_while_star_matches_one_level() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("root.md").write_str("keep").unwrap();
    temp.child("nested/child.md").write_str("keep").unwrap();
    temp.child("nested/deep/annual.md")
        .write_str("keep")
        .unwrap();

    let single_level = build_plan(temp.path(), &["*.md".to_owned()]).unwrap();
    assert_eq!(single_level.direct_match_count(), 1);
    assert!(
        single_level
            .delete_items()
            .iter()
            .any(|item| item.relative_path() == "nested/child.md")
    );

    let all_levels = build_plan(temp.path(), &["**/*.md".to_owned()]).unwrap();
    assert_eq!(all_levels.direct_match_count(), 3);
    assert!(all_levels.delete_items().is_empty());
}

#[test]
// Verify `?` and character classes each match one character.
fn question_mark_and_character_class_match_one_character() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("file1.c").write_str("keep").unwrap();
    temp.child("file2.h").write_str("keep").unwrap();
    temp.child("file12.c").write_str("remove").unwrap();
    temp.child("file3.txt").write_str("remove").unwrap();

    let plan = build_plan(temp.path(), &["file?.[ch]".to_owned()]).unwrap();

    assert_eq!(plan.direct_match_count(), 2);
    assert_eq!(plan.delete_items().len(), 2);
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "file12.c")
    );
    assert!(
        plan.delete_items()
            .iter()
            .any(|item| item.relative_path() == "file3.txt")
    );
}

#[test]
// Verify brace alternation is glob syntax, so it does not keep matched directory contents.
fn brace_alternation_is_glob_syntax_and_does_not_keep_contents() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("reports/2024/a.txt").write_str("a").unwrap();
    temp.child("reports/2025/b.txt").write_str("b").unwrap();
    temp.child("reports/2026/c.txt").write_str("c").unwrap();
    temp.child("x{1}.txt").write_str("brace").unwrap();
    temp.child("x1.txt").write_str("plain").unwrap();

    let dirs_only = build_plan(temp.path(), &["reports/{2024,2025}".to_owned()]).unwrap();
    let kept = |plan: &remove_except::RemovalPlan| {
        plan.keep_items()
            .iter()
            .map(|item| item.relative_path().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kept(&dirs_only),
        ["reports", "reports/2024", "reports/2025"]
    );

    let with_contents = build_plan(temp.path(), &["reports/{2024,2025}/**".to_owned()]).unwrap();
    assert_eq!(
        kept(&with_contents),
        [
            "reports",
            "reports/2024",
            "reports/2024/a.txt",
            "reports/2025",
            "reports/2025/b.txt"
        ]
    );

    // `{1}` is a one-choice alternation, so it matches `x1.txt`, not the literal name.
    let literal_braces = build_plan(temp.path(), &["x{1}.txt".to_owned()]).unwrap();
    assert_eq!(kept(&literal_braces), ["x1.txt"]);
    let escaped_braces = build_plan(temp.path(), &["x[{]1[}].txt".to_owned()]).unwrap();
    assert_eq!(kept(&escaped_braces), ["x{1}.txt"]);
}

#[test]
// Verify an escaped bracket directory name keeps only the directory unless `/**` follows.
fn escaped_bracket_directory_needs_globstar_to_keep_contents() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("backup[2025]/a.txt").write_str("a").unwrap();

    let plan = build_plan(temp.path(), &["backup[[]2025]".to_owned()]).unwrap();
    assert_eq!(plan.keep_items().len(), 1);
    assert_eq!(plan.delete_items()[0].relative_path(), "backup[2025]/a.txt");

    let plan = build_plan(temp.path(), &["backup[[]2025]/**".to_owned()]).unwrap();
    assert!(plan.delete_items().is_empty());
}

#[cfg(not(windows))]
#[test]
// Verify a backslash is a glob escape on non-Windows platforms, not a literal prefix.
fn backslash_is_glob_escape_on_non_windows() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("subfile.txt").write_str("escaped").unwrap();
    temp.child("sub\\file.txt/inner.txt")
        .write_str("literal directory")
        .unwrap();

    let plan = build_plan(temp.path(), &["sub\\file.txt".to_owned()]).unwrap();
    assert_eq!(plan.keep_items().len(), 1);
    assert_eq!(plan.keep_items()[0].relative_path(), "subfile.txt");
}

#[test]
// Verify `dir/*` matches direct children but does not keep nested descendants.
fn single_level_glob_does_not_keep_nested_directory_contents() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("dir/top.txt").write_str("keep").unwrap();
    temp.child("dir/sub/nested.txt")
        .write_str("remove")
        .unwrap();

    let plan = build_plan(temp.path(), &["dir/*".to_owned()]).unwrap();

    assert_eq!(plan.direct_match_count(), 2);
    assert_eq!(plan.delete_items().len(), 1);
    assert_eq!(plan.delete_items()[0].relative_path(), "dir/sub/nested.txt");
}

#[test]
// Verify keep patterns that traverse to a parent directory are rejected.
fn rejects_parent_traversal() {
    let temp = assert_fs::TempDir::new().unwrap();
    let error = build_plan(temp.path(), &["../outside".to_owned()]).unwrap_err();
    assert!(error.to_string().contains("Parent directory traversal"));
}

#[test]
// Verify absolute keep patterns outside the root are rejected.
fn absolute_pattern_must_stay_within_root_boundary() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    let sibling = temp.path().with_file_name(format!(
        "{}-sibling",
        temp.path().file_name().unwrap().to_string_lossy()
    ));
    let outside_pattern = sibling.join("*").to_string_lossy().into_owned();

    let error = build_plan(temp.path(), &[outside_pattern]).unwrap_err();

    assert!(error.to_string().contains("outside the processing root"));
}

#[test]
// Verify an absolute keep pattern inside the root keeps the matching item.
fn absolute_keep_pattern_matches_inside_root() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("keep.txt").write_str("keep").unwrap();
    temp.child("remove.txt").write_str("remove").unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let keep = root.join("keep.txt").to_string_lossy().into_owned();

    let plan = build_plan(temp.path(), &[keep]).unwrap();

    assert_eq!(plan.delete_items().len(), 1);
    assert_eq!(plan.delete_items()[0].relative_path(), "remove.txt");
}

#[test]
// Verify glob case matching follows the platform-specific policy.
fn glob_case_sensitivity_matches_platform() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("Keep.txt").write_str("keep").unwrap();

    let plan = build_plan(temp.path(), &["keep.txt".to_owned()]).unwrap();

    assert_eq!(plan.delete_items().is_empty(), cfg!(windows));
}

#[cfg(windows)]
#[test]
// Verify Windows root-relative patterns outside the selected root are rejected.
fn rejects_windows_root_relative_pattern_outside_current_root() {
    let temp = assert_fs::TempDir::new().unwrap();

    let error = build_plan(temp.path(), &["/outside/*".to_owned()]).unwrap_err();

    assert!(error.to_string().contains("outside the processing root"));
}
