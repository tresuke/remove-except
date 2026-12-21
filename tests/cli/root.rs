use super::*;
use assert_fs::prelude::*;
use std::io;
use std::process::{Child, ExitStatus, Stdio};
use std::time::{Duration, Instant};

struct ScopedChild<'a>(&'a mut Child);

impl ScopedChild<'_> {
    fn terminate(&mut self) -> io::Result<()> {
        if self.0.try_wait()?.is_some() {
            return Ok(());
        }
        if let Err(error) = self.0.kill() {
            if self.0.try_wait()?.is_some() {
                return Ok(());
            }
            return Err(error);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.0.try_wait()?.is_none() {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "terminated child was not reaped",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    fn wait_for_exit(&mut self) -> io::Result<ExitStatus> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.0.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                self.terminate()?;
                return Err(io::Error::new(io::ErrorKind::TimedOut, "child timed out"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for ScopedChild<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.terminate() {
            if std::thread::panicking() {
                eprintln!("Failed to terminate or reap test child: {error}");
            } else {
                panic!("Failed to terminate or reap test child: {error}");
            }
        }
    }
}

#[test]
// Verify relative roots resolve from the startup directory and do not target items outside it.
fn relative_root_is_resolved_from_starting_directory() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("target/keep.txt").write_str("keep").unwrap();
    temp.child("target/remove.txt").write_str("remove").unwrap();
    temp.child("outside.txt").write_str("outside").unwrap();
    let canonical_root = std::fs::canonicalize(temp.path().join("target")).unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--root", "target", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    let root_line = output
        .lines()
        .find(|line| line.starts_with("Root"))
        .unwrap();
    assert!(
        root_line.ends_with(
            canonical_root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        )
    );
    #[cfg(windows)]
    assert!(!root_line.contains(r"\\?\"));
    assert!(output.contains("keep.txt"));
    assert!(output.contains("remove.txt"));
    assert!(!output.contains("outside.txt"));
    temp.child("target/remove.txt").assert("remove");
    temp.child("outside.txt").assert("outside");
}

#[test]
// Verify an absolute processing root is accepted.
fn absolute_root_is_accepted() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("target/keep.txt").write_str("keep").unwrap();
    temp.child("target/remove.txt").write_str("remove").unwrap();
    let root = std::fs::canonicalize(temp.path().join("target")).unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--root", root.to_str().unwrap(), "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    assert!(String::from_utf8_lossy(&output).contains("Items to delete (1):"));
}

#[test]
// Verify absolute keep patterns are limited to the selected root and outside paths are rejected.
fn absolute_keep_pattern_is_relative_to_selected_root_boundary() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("target/keep.txt").write_str("keep").unwrap();
    temp.child("target/remove.txt").write_str("remove").unwrap();
    temp.child("target-sibling/outside.txt")
        .write_str("outside")
        .unwrap();
    let selected_root = std::fs::canonicalize(temp.path().join("target")).unwrap();
    let keep_pattern = selected_root
        .join("keep.txt")
        .to_string_lossy()
        .into_owned();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--root",
            selected_root.to_str().unwrap(),
            &keep_pattern,
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    assert!(String::from_utf8_lossy(&output).contains("Items to delete (1):"));

    let outside_pattern = temp
        .path()
        .join("target-sibling/*")
        .to_string_lossy()
        .into_owned();
    let stderr = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--dry-run",
            "--root",
            selected_root.to_str().unwrap(),
            &outside_pattern,
        ])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8_lossy(&stderr).contains("outside the processing root"));
}

#[test]
// Verify --force preserves the selected root itself and its sibling items.
fn force_with_root_preserves_selected_root_and_siblings() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("target/keep.txt").write_str("keep").unwrap();
    temp.child("target/remove.txt").write_str("remove").unwrap();
    temp.child("outside.txt").write_str("outside").unwrap();
    let root = temp.path().join("target");

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--root", "target", "keep.txt"])
        .assert()
        .success();

    assert!(root.is_dir());
    temp.child("target/keep.txt").assert("keep");
    assert!(!root.join("remove.txt").exists());
    temp.child("outside.txt").assert("outside");
}

#[test]
// Verify --force with no matches preserves the root and removes everything beneath it.
fn force_with_no_matches_removes_all_items_under_selected_root() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("target/nested/remove.txt")
        .write_str("remove")
        .unwrap();
    let root = temp.path().join("target");

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--root", "target", "missing"])
        .assert()
        .success()
        .get_output()
        .clone();

    assert!(String::from_utf8_lossy(&output.stderr).contains("No items matched"));
    assert!(root.is_dir());
    assert!(!root.join("nested").exists());
}

#[test]
fn invalid_root_is_rejected_in_all_execution_modes() {
    let temp = assert_fs::TempDir::new().unwrap();
    let invalid_root = temp.child("not-a-directory");
    invalid_root.write_str("root sentinel").unwrap();
    temp.child("sentinel.txt").write_str("sentinel").unwrap();
    let answer = temp.child("answer.txt");
    answer.write_str("y\n").unwrap();
    let stdout = temp.child("stdout.txt");
    let stderr = temp.child("stderr.txt");

    for mode in [&[][..], &["--force"][..], &["--dry-run", "--force"][..]] {
        let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_remove-except"))
            .current_dir(temp.path())
            .arg("--root")
            .arg(invalid_root.path())
            .args(["--pager", "never", "keep-nothing"])
            .args(mode)
            .stdin(std::fs::File::open(answer.path()).unwrap())
            .stdout(std::fs::File::create(stdout.path()).unwrap())
            .stderr(std::fs::File::create(stderr.path()).unwrap())
            .spawn()
            .unwrap();
        let mut child = ScopedChild(&mut process);
        let status = child.wait_for_exit().unwrap();
        let output = std::fs::read(stdout.path()).unwrap();
        let errors = std::fs::read(stderr.path()).unwrap();
        assert_eq!(status.code(), Some(2), "{mode:?}: {errors:?}");
        assert!(output.is_empty(), "{mode:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&errors).contains("Root path is not a directory"),
            "{mode:?}: {errors:?}"
        );
        invalid_root.assert("root sentinel");
        temp.child("sentinel.txt").assert("sentinel");
    }
}

#[test]
fn isolated_child_is_terminated_and_reaped_on_panic() {
    let temp = assert_fs::TempDir::new().unwrap();
    let invalid_root = temp.child("not-a-directory");
    invalid_root.write_str("root sentinel").unwrap();
    let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_remove-except"))
        .current_dir(temp.path())
        .arg("--root")
        .arg(invalid_root.path())
        .arg("--patterns-from-stdin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let child = ScopedChild(&mut process);
    assert!(child.0.try_wait().unwrap().is_none());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _child = child;
        panic!("simulated test failure");
    }));
    assert!(result.is_err());
    let child = ScopedChild(&mut process);
    assert!(child.0.try_wait().unwrap().is_some());
    invalid_root.assert("root sentinel");
}

#[cfg(windows)]
#[test]
fn drive_relative_roots_and_patterns_are_rejected_by_cli() {
    let temp = assert_fs::TempDir::new().unwrap();

    let root_error = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--root", "C:folder", "keep.txt"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8_lossy(&root_error).contains("Drive-relative root"));

    let pattern_error = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "C:folder"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8_lossy(&pattern_error).contains("Drive-relative pattern"));
}

#[test]
// Verify a symbolic link used as the root is processed and displayed through its canonical target.
fn root_symlink_processes_and_displays_its_canonical_target() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("target/keep.txt").write_str("keep").unwrap();
    temp.child("target/remove.txt").write_str("remove").unwrap();
    let target = temp.path().join("target");
    let link = temp.path().join("target-link");

    #[cfg(unix)]
    let link_result = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let link_result = std::os::windows::fs::symlink_dir(&target, &link);

    if !support::symlink_fixture_available(link_result, "root symlink test") {
        return;
    }

    let canonical_target = std::fs::canonicalize(&target).unwrap();
    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--root", "target-link", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let output = String::from_utf8_lossy(&output);
    let root_line = output
        .lines()
        .find(|line| line.starts_with("Root"))
        .unwrap();
    assert!(
        root_line.ends_with(
            canonical_target
                .file_name()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        )
    );
    #[cfg(windows)]
    assert!(!root_line.contains(r"\\?\"));
    assert!(output.contains("remove.txt"));
    temp.child("target/remove.txt").assert("remove");
}

#[test]
// Verify file and directory links beneath the root are not followed and their targets survive deletion.
fn child_symlinks_are_not_traversed_or_removed_with_their_targets() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("root/keep.txt").write_str("keep").unwrap();
    temp.child("outside/nested/secret.txt")
        .write_str("secret")
        .unwrap();
    temp.child("outside-file.txt")
        .write_str("file target")
        .unwrap();
    let root = temp.path().join("root");
    let target = temp.path().join("outside");
    let directory_link = root.join("external");
    let file_target = temp.path().join("outside-file.txt");
    let file_link = root.join("external-file");

    #[cfg(unix)]
    let directory_link_result = std::os::unix::fs::symlink(&target, &directory_link);
    #[cfg(windows)]
    let directory_link_result = std::os::windows::fs::symlink_dir(&target, &directory_link);

    #[cfg(unix)]
    let file_link_result = std::os::unix::fs::symlink(&file_target, &file_link);
    #[cfg(windows)]
    let file_link_result = std::os::windows::fs::symlink_file(&file_target, &file_link);

    if !support::symlink_fixture_available(
        directory_link_result.and(file_link_result),
        "child symlink test",
    ) {
        return;
    }

    let preview = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--root", "root", "keep.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let preview = String::from_utf8_lossy(&preview);
    assert!(preview.contains("external@"));
    assert!(preview.contains("external-file@"));
    assert!(!preview.contains("secret.txt"));

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--root", "root", "keep.txt"])
        .assert()
        .success();

    assert_eq!(
        std::fs::symlink_metadata(&directory_link)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        std::fs::symlink_metadata(&file_link).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    temp.child("outside/nested/secret.txt").assert("secret");
    temp.child("outside-file.txt").assert("file target");
}

#[test]
fn deletion_guard_counts_symlink_without_touching_link_or_target() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("root/keep.txt").write_str("keep").unwrap();
    temp.child("outside/nested.txt")
        .write_str("outside")
        .unwrap();
    let root = temp.path().join("root");
    let target = temp.path().join("outside");
    let link = root.join("external");
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_dir(&target, &link);
    if !support::symlink_fixture_available(result, "guarded child symlink test") {
        return;
    }

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args([
            "--root",
            "root",
            "--force",
            "--max-delete-items",
            "0",
            "keep.txt",
        ])
        .assert()
        .code(3)
        .get_output()
        .clone();
    assert!(String::from_utf8_lossy(&output.stderr).contains("--max-delete-items"));
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    temp.child("root/keep.txt").assert("keep");
    temp.child("outside/nested.txt").assert("outside");
}

#[cfg(windows)]
#[test]
fn dangling_directory_symlink_is_removed_without_following_its_target() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("root/keep.txt").write_str("keep").unwrap();
    let target = temp.path().join("missing-target");
    let link = temp.path().join("root/dangling-directory-link");

    if !support::symlink_fixture_available(
        std::os::windows::fs::symlink_dir(&target, &link),
        "dangling directory symlink test",
    ) {
        return;
    }

    Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--force", "--root", "root", "keep.txt"])
        .assert()
        .success();

    assert_eq!(
        std::fs::symlink_metadata(&link).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(!target.exists());
    temp.child("root/keep.txt").assert("keep");
}

#[test]
// Verify the no-match warning names the selected processing root.
fn no_match_warning_names_selected_root() {
    let temp = assert_fs::TempDir::new().unwrap();
    temp.child("target/remove.txt").write_str("remove").unwrap();
    let canonical_root = std::fs::canonicalize(temp.path().join("target")).unwrap();

    let output = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--dry-run", "--root", "target", "missing"])
        .assert()
        .success()
        .get_output()
        .stderr
        .clone();

    assert!(
        String::from_utf8_lossy(&output).contains(
            canonical_root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .as_ref()
        )
    );
    temp.child("target/remove.txt").assert("remove");
}
