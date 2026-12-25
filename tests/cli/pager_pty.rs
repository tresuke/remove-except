use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use assert_fs::prelude::*;

/// How the child process receives standard input.
#[derive(Clone, Copy, PartialEq)]
enum Input {
    /// Positional `keep.txt`, with stdin on the PTY.
    Terminal,
    /// `--patterns-from-stdin` fed from a pipe.
    PipedPatterns,
    /// Positional `keep.txt`, with stdin redirected from the null device.
    Null,
}

struct Setup {
    input: Input,
    size: (u16, u16),
    readonly_stdout: bool,
    /// Whether the PTY becomes the child's controlling terminal after setsid.
    controlling_terminal: bool,
}

#[derive(Debug)]
struct Status {
    label: String,
    first: usize,
    last: usize,
    total: usize,
}

struct Session {
    child: Child,
    master: File,
    slave: File,
    original: libc::termios,
    output: String,
}

fn poll_until(
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut poll: impl FnMut(i32) -> io::Result<i32>,
) -> io::Result<i32> {
    loop {
        let remaining = deadline.saturating_duration_since(now());
        let timeout = i32::try_from(remaining.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX);
        match poll(timeout) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if now() >= deadline {
                    return Ok(0);
                }
            }
            result => return result,
        }
    }
}

fn poll_pty(descriptor: &mut libc::pollfd, deadline: Instant) -> io::Result<i32> {
    poll_until(deadline, Instant::now, |timeout| {
        // descriptor references one valid PTY descriptor.
        let ready = unsafe { libc::poll(descriptor, 1, timeout) };
        if ready < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(ready)
        }
    })
}

#[test]
fn pty_poll_handles_interruptions_without_extending_deadline_or_hiding_errors() {
    let start = Instant::now();
    let deadline = start + Duration::from_secs(1);
    let now = std::cell::Cell::new(start);
    let mut timeouts = Vec::new();
    let ready = poll_until(
        deadline,
        || now.get(),
        |timeout| {
            timeouts.push(timeout);
            match timeouts.len() {
                1 => {
                    now.set(start + Duration::from_millis(400));
                    Err(io::Error::from_raw_os_error(libc::EINTR))
                }
                2 => {
                    now.set(start + Duration::from_millis(700));
                    Err(io::Error::from_raw_os_error(libc::EINTR))
                }
                _ => Ok(1),
            }
        },
    )
    .unwrap();
    assert_eq!(ready, 1);
    assert_eq!(timeouts, [1000, 600, 300]);

    now.set(start);
    let mut calls = 0;
    let timeout = poll_until(
        deadline,
        || now.get(),
        |timeout| {
            assert_eq!(timeout, 1000);
            calls += 1;
            assert_eq!(calls, 1, "poll must not be retried after the deadline");
            now.set(deadline + Duration::from_millis(1));
            Err(io::Error::from_raw_os_error(libc::EINTR))
        },
    )
    .unwrap();
    assert_eq!(timeout, 0);
    assert_eq!(calls, 1);

    let error = poll_until(
        deadline,
        || start,
        |_| Err(io::Error::from_raw_os_error(libc::EBADF)),
    )
    .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EBADF));
}

impl Session {
    fn start(root: &std::path::Path, extra: &[&str], piped_patterns: bool) -> Self {
        Self::start_with_size(root, extra, piped_patterns, 24, 100)
    }

    fn start_with_size(
        root: &std::path::Path,
        extra: &[&str],
        piped_patterns: bool,
        rows: u16,
        columns: u16,
    ) -> Self {
        Self::start_configured(root, extra, piped_patterns, (rows, columns), |_| {})
    }

    fn start_configured(
        root: &std::path::Path,
        extra: &[&str],
        piped_patterns: bool,
        size: (u16, u16),
        configure: impl FnOnce(&mut Command),
    ) -> Self {
        let input = if piped_patterns {
            Input::PipedPatterns
        } else {
            Input::Terminal
        };
        Self::start_setup(
            root,
            extra,
            Setup {
                input,
                size,
                readonly_stdout: false,
                controlling_terminal: true,
            },
            configure,
        )
    }

    fn start_setup(
        root: &std::path::Path,
        extra: &[&str],
        setup: Setup,
        configure: impl FnOnce(&mut Command),
    ) -> Self {
        let mut master = -1;
        let mut slave = -1;
        let size = libc::winsize {
            ws_row: setup.size.0,
            ws_col: setup.size.1,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // openpty writes two new owned descriptors and reads the initialized size.
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    &size,
                )
            },
            0,
            "openpty: {}",
            std::io::Error::last_os_error()
        );
        // Each descriptor returned by openpty is transferred to one File.
        let master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        let mut original = std::mem::MaybeUninit::uninit();
        // tcgetattr initializes original on success.
        assert_eq!(
            unsafe { libc::tcgetattr(slave.as_raw_fd(), original.as_mut_ptr()) },
            0
        );
        let original = unsafe { original.assume_init() };
        let mut command = Command::new(env!("CARGO_BIN_EXE_remove-except"));
        command
            .current_dir(root)
            .args(extra)
            .env("TERM", "xterm")
            .stderr(Stdio::from(slave.try_clone().unwrap()));
        let stdout = if setup.readonly_stdout {
            let mut name = [0 as libc::c_char; 1024];
            assert_eq!(
                unsafe { libc::ttyname_r(slave.as_raw_fd(), name.as_mut_ptr(), name.len()) },
                0
            );
            let path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) };
            let path = std::ffi::OsStr::from_bytes(path.to_bytes());
            Stdio::from(std::fs::OpenOptions::new().read(true).open(path).unwrap())
        } else {
            Stdio::from(slave.try_clone().unwrap())
        };
        command.stdout(stdout);
        match setup.input {
            Input::PipedPatterns => {
                command.arg("--patterns-from-stdin").stdin(Stdio::piped());
            }
            Input::Terminal => {
                command
                    .arg("keep.txt")
                    .stdin(Stdio::from(slave.try_clone().unwrap()));
            }
            Input::Null => {
                command.arg("keep.txt").stdin(Stdio::null());
            }
        }
        configure(&mut command);
        // Acquire the PTY through a descriptor that refers to it: stdin when it is the
        // PTY, otherwise stdout.
        let control_fd = if setup.input == Input::Terminal { 0 } else { 1 };
        let controlling_terminal = setup.controlling_terminal;
        // Only async-signal-safe libc calls run between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                // Without TIOCSCTTY the new session has no controlling terminal, so
                // opening /dev/tty fails even though stdio descriptors are TTYs.
                if controlling_terminal && libc::ioctl(control_fd, libc::TIOCSCTTY, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().unwrap();
        if setup.input == Input::PipedPatterns {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"keep.txt\n")
                .unwrap();
        }
        Self {
            child,
            master,
            slave,
            original,
            output: String::new(),
        }
    }

    fn send(&mut self, keys: &[u8]) {
        self.master.write_all(keys).unwrap();
        self.master.flush().unwrap();
    }

    fn input_is_raw(&self) -> bool {
        let mut mode = std::mem::MaybeUninit::uninit();
        // The parent retains a valid slave descriptor for checking the current mode.
        if unsafe { libc::tcgetattr(self.slave.as_raw_fd(), mode.as_mut_ptr()) } == -1 {
            return false;
        }
        unsafe { mode.assume_init().c_lflag != self.original.c_lflag }
    }

    fn wait_for(&mut self, marker: &str) {
        self.wait_until(marker, |session| {
            session.output.contains(marker)
                || console::strip_ansi_codes(&session.output).contains(marker)
        });
    }

    /// Waits until the latest complete status line satisfies `done`, then returns it.
    fn wait_for_status(&mut self, what: &str, done: impl Fn(&Status) -> bool) -> Status {
        self.wait_until(what, |session| {
            session.last_status().is_some_and(|status| done(&status))
        });
        self.last_status().unwrap()
    }

    fn wait_until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        loop {
            if done(self) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "Missing {what:?}: {}",
                self.output
            );
            let mut descriptor = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let deadline =
                (Instant::now() + Duration::from_millis(100)).min(start + Duration::from_secs(10));
            let ready = poll_pty(&mut descriptor, deadline)
                .unwrap_or_else(|error| panic!("PTY poll failed before {what:?}: {error}"));
            if ready > 0 {
                let mut bytes = [0; 16384];
                match self.master.read(&mut bytes) {
                    Ok(0) => panic!("PTY closed before {what:?}: {}", self.output),
                    Ok(read) => self
                        .output
                        .push_str(&String::from_utf8_lossy(&bytes[..read])),
                    Err(error) => {
                        panic!("PTY read failed before {what:?}: {error}; {}", self.output)
                    }
                }
            }
        }
    }

    fn exit(&mut self, expected: i32) {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert_eq!(status.code(), Some(expected), "{}", self.output);
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "Process did not exit: {}",
                self.output
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut restored = std::mem::MaybeUninit::uninit();
        // The parent retains a valid slave descriptor for checking restoration.
        assert_eq!(
            unsafe { libc::tcgetattr(self.slave.as_raw_fd(), restored.as_mut_ptr()) },
            0
        );
        let restored = unsafe { restored.assume_init() };
        assert_eq!(restored.c_lflag, self.original.c_lflag);
        assert_eq!(restored.c_iflag, self.original.c_iflag);
        assert_eq!(restored.c_oflag, self.original.c_oflag);
    }

    /// Waits for exit, then collects output that was already written to the PTY.
    fn exit_and_drain(&mut self, expected: i32) {
        self.exit(expected);
        loop {
            let mut descriptor = libc::pollfd {
                fd: self.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = poll_pty(&mut descriptor, Instant::now() + Duration::from_millis(200))
                .unwrap_or_else(|error| panic!("PTY poll failed while draining: {error}"));
            if ready == 0 {
                return;
            }
            let mut bytes = [0; 16384];
            match self.master.read(&mut bytes) {
                Ok(0) => return,
                Ok(read) => self
                    .output
                    .push_str(&String::from_utf8_lossy(&bytes[..read])),
                Err(error) => panic!("PTY read failed: {error}; {}", self.output),
            }
        }
    }

    /// Parses the most recent complete viewer status line.
    fn last_status(&self) -> Option<Status> {
        let clean = console::strip_ansi_codes(&self.output);
        let index = clean.rfind(" | lines ")?;
        let label = clean[..index].rsplit('\n').next()?.trim().to_owned();
        let rest = &clean[index + " | lines ".len()..];
        // Ignore a status line whose numbers have not been completely written yet.
        let numbers = &rest[..rest.find('\n')?];
        let (range, total) = numbers.split_once(" / ")?;
        let (first, last) = range.split_once('-')?;
        Some(Status {
            label,
            first: first.trim().parse().ok()?,
            last: last.trim().parse().ok()?,
            total: total.trim().parse().ok()?,
        })
    }

    fn resize(&self, rows: u16, columns: u16) {
        let size = libc::winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // TIOCSWINSZ reads the initialized winsize from the provided pointer.
        assert_eq!(
            unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) },
            0
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
            self.child.wait().unwrap();
        }
    }
}

fn fixture() -> assert_fs::TempDir {
    let root = assert_fs::TempDir::new().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child(format!("{}-path-end.txt", "日本語".repeat(12)))
        .write_str("remove")
        .unwrap();
    for index in 0..60 {
        root.child(format!("remove-{index:02}.txt"))
            .write_str("remove")
            .unwrap();
    }
    root
}

#[test]
fn pty_help_wraps_to_detected_terminal_width() {
    let root = fixture();
    for help_arg in ["-h", "--help"] {
        let mut output_by_width = Vec::new();
        for columns in [40, 80, 120] {
            let mut session =
                Session::start_with_size(root.path(), &[help_arg], false, 24, columns);
            session.exit_and_drain(0);
            let output = console::strip_ansi_codes(&session.output).into_owned();
            let widest_line = output
                .lines()
                .map(|line| console::measure_text_width(line.trim_end_matches('\r')))
                .max()
                .unwrap_or(0);
            assert!(
                widest_line <= usize::from(columns),
                "{help_arg} exceeded {columns} columns:\n{output}"
            );
            if columns == 40 && help_arg == "--help" {
                let output_details = output
                    .split_once("Output details:")
                    .unwrap()
                    .1
                    .split_once("Viewer and confirmation:")
                    .unwrap()
                    .0;
                let tree_lines = output_details
                    .lines()
                    .skip_while(|line| !line.contains("- Tree:"))
                    .take_while(|line| !line.contains("- Flat:"))
                    .collect::<Vec<_>>();
                assert!(
                    tree_lines.len() > 1 && tree_lines[1].starts_with("  "),
                    "Tree bullet continuation lost its indentation:\n{output_details}"
                );
            }
            output_by_width.push(output);
        }
        assert!(
            output_by_width[2].lines().count() < output_by_width[1].lines().count(),
            "{help_arg} did not reflow to use the detected 120-column width"
        );
    }
}

#[test]
fn pty_help_with_unavailable_width_matches_80_columns_and_redirected_output() {
    let root = fixture();
    for help_arg in ["-h", "--help"] {
        let redirected = Command::new(env!("CARGO_BIN_EXE_remove-except"))
            .current_dir(root.path())
            .arg(help_arg)
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env_remove("CLICOLOR_FORCE")
            .output()
            .unwrap();
        assert!(redirected.status.success());
        assert!(redirected.stderr.is_empty());
        let redirected = String::from_utf8(redirected.stdout).unwrap();
        assert!(!redirected.contains('\x1b'));

        for size in [(24, 80), (0, 0), (24, 0)] {
            let mut session =
                Session::start_configured(root.path(), &[help_arg], false, size, |command| {
                    command.env("NO_COLOR", "1").env_remove("CLICOLOR_FORCE");
                });
            session.exit_and_drain(0);
            assert!(!session.output.contains('\x1b'));
            assert_eq!(
                session.output.replace("\r\n", "\n"),
                redirected,
                "{help_arg} output differs for PTY size {size:?}"
            );
        }

        let mut narrower =
            Session::start_configured(root.path(), &[help_arg], false, (24, 79), |command| {
                command.env("NO_COLOR", "1").env_remove("CLICOLOR_FORCE");
            });
        narrower.exit_and_drain(0);
        assert_ne!(
            narrower.output.replace("\r\n", "\n"),
            redirected,
            "{help_arg} output did not distinguish 79 and 80 columns"
        );
    }
}

#[test]
fn pty_shows_modification_bounds_and_repeats_them_before_confirmation() {
    let root = fixture();
    let mut session = Session::start(
        root.path(),
        &[
            "--pager",
            "always",
            "--modified-since",
            "1601-01-01T00:00:00Z",
        ],
        false,
    );
    session.wait_for("c finish");
    session.wait_for("Modified since (inclusive): 1601-01-01T00:00:00Z");
    session.output.clear();
    session.send(b"c");
    session.wait_for("[y/N]");
    assert!(
        session
            .output
            .contains("Modified since (inclusive): 1601-01-01T00:00:00Z")
    );
    session.send(b"n\n");
    session.exit(3);
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_navigation_input_discard_and_independent_confirmation() {
    let root = fixture();
    let mut session = Session::start(root.path(), &["--pager", "always"], false);
    session.wait_for("c finish");
    session.send(b"y\n");
    std::thread::sleep(Duration::from_millis(150));
    assert!(session.child.try_wait().unwrap().is_none());
    root.child("remove-00.txt").assert("remove");
    let at_end = |status: &Status| status.label == "DELETE" && status.last == status.total;
    session.output.clear();
    session.send(b"\x1b[F");
    let before = session.wait_for_status("end before resize", at_end);
    let rows = before.last - before.first + 1;
    // End is sent last, so no earlier navigation frame can satisfy the wait.
    session.output.clear();
    session.send(b"\x1b[H\t\x1b[Z\x1b[6~\x1b[5~\x1b[B\x1b[A\x1b[F");
    let repeated = session.wait_for_status("end after navigation", at_end);
    assert_eq!(
        (repeated.first, repeated.total),
        (before.first, before.total)
    );
    session.resize(20, 70);
    session.output.clear();
    session.send(b"\x1b[H");
    let top = session.wait_for_status("top after resize", |status| status.first == 1);
    assert!(top.label.starts_with("KEEP"), "{top:?}");
    let resized_rows = top.last - top.first + 1;
    assert!(resized_rows < rows, "{top:?} {before:?}");
    // The long Japanese path needs an extra row at the narrower width.
    assert!(top.total > before.total, "{top:?} {before:?}");
    session.output.clear();
    session.send(b"\x1b[F");
    let end = session.wait_for_status("end after resize", at_end);
    assert_eq!(end.total, top.total);
    assert_eq!(end.last - end.first + 1, resized_rows);
    // Send finish and answer in one write; queue timing is not observed.
    session.send(b"cyes\n");
    session.wait_for("[y/N]");
    std::thread::sleep(Duration::from_millis(200));
    assert!(session.child.try_wait().unwrap().is_none());
    root.child("remove-00.txt").assert("remove");
    session.send(b"n\n");
    session.exit(3);
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_confirmation_uses_terminal_after_stdin_patterns() {
    let root = fixture();
    let mut session = Session::start(root.path(), &["--pager", "always"], true);
    session.wait_for("c finish");
    session.send(b"c");
    session.wait_for("[y/N]");
    assert!(session.output.contains("Review before deletion:"));
    session.send(b"yes\n");
    session.exit(0);
    root.child("keep.txt").assert("keep");
    assert!(!root.child("remove-00.txt").path().exists());
}

#[test]
fn pty_cancellation_and_dry_run_restore_terminal_without_deleting() {
    for key in [b"q".as_slice(), b"\x1b".as_slice(), b"\x03".as_slice()] {
        let root = fixture();
        let mut session = Session::start(root.path(), &["--pager", "always"], false);
        session.wait_for("c finish");
        session.send(key);
        session.exit(3);
        root.child("remove-00.txt").assert("remove");
    }
    let root = fixture();
    let mut session = Session::start(root.path(), &["--dry-run"], false);
    session.wait_for("PREVIEW ONLY");
    session.wait_for("c finish");
    session.send(b"c");
    session.exit(0);
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_pattern_file_report_follows_viewer_completion_and_cancellation() {
    for (key, expected) in [(b"c".as_slice(), 0), (b"q".as_slice(), 3)] {
        let root = fixture();
        root.child("patterns.txt").write_str("keep.txt\n").unwrap();
        let mut session = Session::start(
            root.path(),
            &[
                "--dry-run",
                "--pager",
                "always",
                "--patterns-file",
                "patterns.txt",
            ],
            false,
        );
        session.wait_for("c finish");
        session.send(key);
        session.exit_and_drain(expected);

        let output = console::strip_ansi_codes(&session.output);
        let viewer_finished = output.rfind("c finish").unwrap();
        let summary = output.find("Pattern files: 1 file(s)").unwrap();
        let warning = output.find("WARNING: Pattern file patterns.txt").unwrap();
        assert!(viewer_finished < summary);
        assert!(summary < warning);
        if expected == 3 {
            let aborted = output.rfind("Aborted.").unwrap();
            assert!(warning < aborted);
        }
        root.child("remove-00.txt").assert("remove");
        root.child("patterns.txt").assert("keep.txt\n");
    }
}

#[test]
fn pty_plan_verification_report_follows_viewer_completion_or_cancellation() {
    for (saved_pattern, key, expected) in [
        ("keep.txt", b"c".as_slice(), 0),
        ("missing.txt", b"c".as_slice(), 3),
        ("missing.txt", b"q".as_slice(), 3),
    ] {
        let root = fixture();
        let saved_name = format!(
            "{}-saved-plan.json",
            root.path().file_name().unwrap().to_string_lossy()
        );
        let saved_path = root.path().parent().unwrap().join(saved_name);
        let saved = std::process::Command::new(env!("CARGO_BIN_EXE_remove-except"))
            .current_dir(root.path())
            .args(["--dry-run", "--format", "json", saved_pattern])
            .output()
            .unwrap();
        assert!(saved.status.success());
        std::fs::write(&saved_path, saved.stdout).unwrap();

        let plan_path = saved_path.to_str().unwrap();
        let mut session = Session::start(
            root.path(),
            &["--dry-run", "--pager", "always", "--verify-plan", plan_path],
            false,
        );
        session.wait_for("c finish");
        session.send(key);
        session.exit_and_drain(expected);

        let output = console::strip_ansi_codes(&session.output);
        let viewer_finished = output.rfind("c finish").unwrap();
        let verification = output.find("Plan verification:").unwrap();
        let status_text = if key == b"q" {
            "Status: plan viewing cancelled; no deletion was performed."
        } else {
            "Status: plan displayed; no deletion was performed."
        };
        let status = output.find(status_text).unwrap();
        assert!(viewer_finished < verification);
        assert!(verification < status);
        if key == b"q" {
            assert!(status < output.rfind("Aborted.").unwrap());
        }
        std::fs::remove_file(saved_path).unwrap();
        root.child("remove-00.txt").assert("remove");
    }
}

#[test]
fn pty_dry_run_guard_violation_preserves_viewer_completion_and_cancellation_codes() {
    for (key, expected) in [(b"c".as_slice(), 0), (b"q".as_slice(), 3)] {
        let root = fixture();
        let mut session = Session::start(
            root.path(),
            &["--dry-run", "--max-delete-items", "0", "--pager", "always"],
            false,
        );
        session.wait_for("SAFETY GUARD");
        session.wait_for("c finish");
        session.send(key);
        session.exit(expected);
        assert!(session.output.contains("exceed the maximum of 0"));
        root.child("remove-00.txt").assert("remove");
    }
}

#[test]
fn pty_resize_failure_stops_without_deleting_and_restores_input() {
    let root = fixture();
    let mut session = Session::start(root.path(), &["--pager", "always"], false);
    session.wait_for("c finish");
    session.resize(2, 2);
    session.exit(1);
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_no_removals_and_flat_summary_finish_without_confirmation() {
    for extra in [
        vec!["--pager", "always", "."],
        vec!["--pager", "always", "--dry-run", "--layout", "flat"],
        vec!["--pager", "always", "--dry-run", "--summary", "both"],
    ] {
        let root = fixture();
        let mut session = Session::start(root.path(), &extra, false);
        session.wait_for("c finish");
        session.send(b"c");
        session.exit(0);
        root.child("remove-00.txt").assert("remove");
    }
}

#[test]
fn pty_short_delete_section_tabs_back_to_keep_and_labels_both() {
    let root = fixture();
    let mut session = Session::start(
        root.path(),
        &["--pager", "always", "remove-*", "*path-end.txt"],
        false,
    );
    session.wait_for("c finish");
    session.output.clear();
    session.send(b"\t");
    session.wait_for("KEEP | lines");
    session.output.clear();
    session.send(b"\t");
    session.wait_for("KEEP + DELETE | lines");
    session.output.clear();
    session.send(b"\t");
    session.wait_for("KEEP | lines");
    session.output.clear();
    session.send(b"\x1b[Z");
    session.wait_for("KEEP + DELETE | lines");
    session.send(b"q");
    session.exit(3);
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_grapheme_paths_wrap_into_bounded_complete_frames() {
    let root = fixture();
    let name = format!("zz-{}-cluster-end.txt", "1\u{fe0f}\u{20e3}".repeat(20));
    root.child(&name).write_str("remove").unwrap();
    let mut session = Session::start(root.path(), &["--dry-run", "--pager", "always"], false);
    session.wait_for("c finish");
    session.resize(24, 40);
    session.output.clear();
    session.send(b"\x1b[F");
    session.wait_for("cluster-end.txt");
    session.wait_for("cancel\r\n");
    let clean = console::strip_ansi_codes(&session.output);
    for line in clean.lines() {
        assert!(
            console::measure_text_width(line.trim_end_matches('\r')) <= 39,
            "{line:?}"
        );
    }
    // Each redraw ends after exactly rows-1 newlines, with no implicit line overflow.
    let mut complete_frames = 0;
    for frame in session.output.split("\x1b[2J").skip(1) {
        if frame.contains("cancel") {
            assert_eq!(frame.bytes().filter(|byte| *byte == b'\n').count(), 23);
            complete_frames += 1;
        }
    }
    assert!(complete_frames > 0, "No complete viewer frame was captured");
    session.send(b"c");
    session.exit(0);
    root.child(&name).assert("remove");
}

#[test]
fn pty_oversized_cluster_falls_back_only_before_auto_startup() {
    let root = fixture();
    root.child("\u{17d8}.txt").write_str("remove").unwrap();
    for (mode, expected) in [("auto", 0), ("always", 1)] {
        let mut session =
            Session::start_with_size(root.path(), &["--dry-run", "--pager", mode], false, 200, 3);
        session.wait_for("A grapheme cluster is wider than the available viewer row");
        if mode == "auto" {
            session.wait_for("Using normal output.");
            session.wait_for("PREVIEW ONLY");
        }
        session.exit(expected);
        root.child("\u{17d8}.txt").assert("remove");
    }
    let mut session = Session::start(root.path(), &["--pager", "always"], false);
    session.wait_for("c finish");
    session.output.clear();
    session.resize(200, 3);
    session.wait_for("A grapheme cluster is wider than the available viewer row");
    assert!(!session.output.contains("Using normal output."));
    session.exit(1);
    root.child("\u{17d8}.txt").assert("remove");
}

#[test]
fn pty_colors_viewer_and_recap_but_no_color_keeps_them_plain() {
    for colored in [true, false] {
        let root = fixture();
        let mut session = Session::start_configured(
            root.path(),
            &["--pager", "always"],
            false,
            (24, 100),
            |command| {
                command.env_remove("CLICOLOR_FORCE").env_remove("NO_COLOR");
                if colored {
                    command.env("CLICOLOR_FORCE", "1");
                } else {
                    command.env("NO_COLOR", "1");
                }
            },
        );
        session.wait_for("c finish");
        session.output.clear();
        session.send(b"\x1b[F");
        session.wait_for("DELETE | lines");
        if colored {
            assert!(
                session
                    .output
                    .contains("\x1b[31m\x1b[1mDELETE\x1b[0m | lines")
            );
        } else {
            assert!(!session.output.contains("\x1b[31m"));
            assert!(!session.output.contains("\x1b[1m"));
        }
        session.output.clear();
        session.send(b"c");
        session.wait_for("[y/N]");
        if colored {
            assert!(
                session
                    .output
                    .contains("\x1b[33m\x1b[1mReview before deletion:\x1b[0m")
            );
            assert!(session.output.contains("\x1b[32m\x1b[1mKEEP:\x1b[0m"));
            assert!(session.output.contains("\x1b[31m\x1b[1mDELETE:\x1b[0m"));
        } else {
            let recap = &session.output[session.output.find("Review before deletion:").unwrap()..];
            assert!(!recap.contains('\x1b'));
        }
        session.send(b"n\n");
        session.exit(3);
        root.child("remove-00.txt").assert("remove");
    }
}

#[test]
fn pty_auto_viewer_handles_escaped_path_wrapping_cancel_and_confirmation() {
    let root = assert_fs::TempDir::new().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    let name = format!("{}-remove.txt", "\u{202e}".repeat(16));
    root.child(&name).write_str("remove").unwrap();

    let mut cancelled = Session::start_with_size(root.path(), &["--pager", "auto"], false, 12, 40);
    cancelled.wait_for("PLAN | lines");
    cancelled.send(b"\x1b[F");
    cancelled.wait_for("DELETE | lines");
    let visible = console::strip_ansi_codes(&cancelled.output);
    assert!(visible.contains(r"\u{202e}"));
    assert!(!visible.contains('\u{202e}'));
    cancelled.send(b"q");
    cancelled.exit(3);
    root.child(&name).assert("remove");

    let mut finished = Session::start_with_size(root.path(), &["--pager", "auto"], false, 12, 40);
    finished.wait_for("PLAN | lines");
    finished.send(b"c");
    finished.wait_for("[y/N]");
    finished.send(b"n\n");
    finished.exit(3);
    root.child(&name).assert("remove");
}

#[test]
fn pty_recap_color_detection_is_independent_of_stdout() {
    let root = fixture();
    let mut session = Session::start_configured(
        root.path(),
        &["--pager", "never"],
        false,
        (24, 100),
        |command| {
            command
                .env_remove("NO_COLOR")
                .env("CLICOLOR_FORCE", "1")
                .stdout(Stdio::null());
        },
    );
    session.wait_for("[y/N]");
    assert!(
        session
            .output
            .contains("\x1b[33m\x1b[1mReview before deletion:\x1b[0m")
    );
    session.send(b"n\n");
    session.exit(3);
    root.child("remove-00.txt").assert("remove");

    let capture = assert_fs::NamedTempFile::new("stderr.txt").unwrap();
    let mut session = Session::start_configured(
        root.path(),
        &["--pager", "always"],
        false,
        (24, 100),
        |command| {
            command
                .env_remove("NO_COLOR")
                .env("CLICOLOR_FORCE", "1")
                .stderr(File::create(capture.path()).unwrap());
        },
    );
    session.wait_for("c finish");
    session.output.clear();
    session.send(b"\x1b[F");
    session.wait_for("DELETE | lines");
    assert!(
        session
            .output
            .contains("\x1b[31m\x1b[1mDELETE\x1b[0m | lines")
    );
    session.send(b"c");
    let start = Instant::now();
    loop {
        let stderr = std::fs::read_to_string(capture.path()).unwrap();
        if stderr.contains("[y/N]") {
            assert!(stderr.contains("Review before deletion:"));
            assert!(!stderr.contains('\x1b'));
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{stderr}");
        std::thread::sleep(Duration::from_millis(20));
    }
    session.send(b"n\n");
    session.exit(3);
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_without_controlling_terminal_cannot_open_viewer_input() {
    let root = fixture();
    for (extra, expected) in [
        (["--pager", "always"], 1),
        (["--dry-run", "--pager=auto"], 0),
    ] {
        // stdin and stdout are PTY descriptors, but setsid without TIOCSCTTY leaves the
        // process without a controlling terminal.
        let mut session = Session::start_setup(
            root.path(),
            &extra,
            Setup {
                input: Input::Terminal,
                size: (24, 100),
                readonly_stdout: false,
                controlling_terminal: false,
            },
            |_| {},
        );
        session.wait_for("Cannot open the controlling terminal for viewer input");
        if expected == 1 {
            session.wait_for("Cannot start the requested viewer");
        } else {
            session.wait_for("Using normal output.");
        }
        session.exit_and_drain(expected);
        for other_reason in [
            "Standard input is redirected",
            "Standard output is not a supported",
            "Cannot determine terminal size",
            "Terminal is too",
        ] {
            assert!(!session.output.contains(other_reason), "{}", session.output);
        }
        assert!(!session.output.contains("c finish"));
        assert_eq!(session.output.contains("PREVIEW ONLY"), expected == 0);
        root.child("remove-00.txt").assert("remove");
    }
}

#[test]
fn pty_ctrl_d_and_alt_letters_are_ignored_by_the_viewer() {
    let root = fixture();
    let mut session = Session::start(root.path(), &["--pager", "always"], false);
    session.wait_for("c finish");
    session.output.clear();
    // Ctrl+D is a raw key here, and Alt+c / Alt+q arrive as ESC-prefixed letters.
    session.send(b"\x04");
    session.send(b"\x1bc");
    session.send(b"\x1bq");
    session.send(b"\x1b[F");
    session.wait_for("DELETE | lines");
    assert!(session.child.try_wait().unwrap().is_none());
    assert!(!session.output.contains("[y/N]"));
    session.send(b"q");
    session.exit(3);
    root.child("keep.txt").assert("keep");
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_viewer_stdout_write_failure_stops_before_confirmation_or_deletion() {
    let root = fixture();
    let mut session = Session::start_setup(
        root.path(),
        &["--pager", "always"],
        Setup {
            input: Input::Terminal,
            size: (24, 100),
            readonly_stdout: true,
            controlling_terminal: true,
        },
        |_| {},
    );

    session.wait_until("viewer output failure or active viewer", |session| {
        session.output.contains("[y/N]")
            || session.output.contains("Failed to display the plan viewer")
            || session.input_is_raw()
    });
    if session.input_is_raw() {
        session.send(b"c");
        session.wait_until("viewer output failure or confirmation", |session| {
            session.output.contains("[y/N]")
                || session.output.contains("Failed to display the plan viewer")
        });
    }
    let confirmation_was_requested = session.output.contains("[y/N]");
    if confirmation_was_requested {
        session.send(b"n\n");
    }
    session.exit_and_drain(if confirmation_was_requested { 3 } else { 1 });

    assert!(
        !confirmation_was_requested,
        "confirmation followed a failed viewer output: {}",
        session.output
    );
    assert!(
        session.output.contains("Failed to display the plan viewer"),
        "{}",
        session.output
    );
    root.child("keep.txt").assert("keep");
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_redirected_stdin_allows_viewer_only_without_confirmation() {
    let null_input = || Setup {
        input: Input::Null,
        size: (24, 100),
        readonly_stdout: false,
        controlling_terminal: true,
    };
    for extra in [
        vec!["--pager", "always", "--dry-run"],
        vec!["--pager", "always", "."],
    ] {
        let root = fixture();
        let mut session = Session::start_setup(root.path(), &extra, null_input(), |_| {});
        session.wait_for("c finish");
        session.send(b"c");
        session.exit_and_drain(0);
        assert!(!session.output.contains("Standard input is redirected"));
        assert!(!session.output.contains("[y/N]"));
        root.child("remove-00.txt").assert("remove");
    }

    let root = fixture();
    let mut session =
        Session::start_setup(root.path(), &["--pager", "always"], null_input(), |_| {});
    session.wait_for("Standard input is redirected for confirmation");
    session.exit_and_drain(1);
    assert!(!session.output.contains("c finish"));
    root.child("remove-00.txt").assert("remove");

    // Auto falls back, and the confirmation answer is still read from redirected stdin.
    let mut session = Session::start_setup(root.path(), &["--pager", "auto"], null_input(), |_| {});
    session.wait_for("Standard input is redirected for confirmation");
    session.wait_for("Using normal output.");
    session.exit_and_drain(3);
    assert!(!session.output.contains("c finish"));
    assert!(session.output.contains("[y/N]"));
    root.child("remove-00.txt").assert("remove");
}

#[test]
fn pty_short_auto_plan_prints_normal_output_without_viewer() {
    let root = assert_fs::TempDir::new().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child("remove.txt").write_str("remove").unwrap();
    let mut session = Session::start(root.path(), &["--dry-run"], false);
    session.wait_for("PREVIEW ONLY");
    session.exit_and_drain(0);
    let clean = console::strip_ansi_codes(&session.output);
    assert!(clean.contains("remove.txt"), "{clean}");
    for viewer_only in ["c finish", " | lines ", "Viewer unavailable", "\x1b[2J"] {
        assert!(!session.output.contains(viewer_only), "{}", session.output);
    }
    root.child("remove.txt").assert("remove");
}
