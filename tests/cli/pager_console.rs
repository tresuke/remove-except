use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use assert_fs::prelude::*;
use windows_sys::Win32::Foundation::{
    CompareObjectHandles, DUPLICATE_SAME_ACCESS, DuplicateHandle, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType, SYNCHRONIZE};
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, COORD, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
    ENABLE_PROCESSED_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD,
    KEY_EVENT, KEY_EVENT_RECORD, LEFT_CTRL_PRESSED, ReadConsoleOutputCharacterW, SHIFT_PRESSED,
    SMALL_RECT, STD_OUTPUT_HANDLE, SetConsoleWindowInfo, WriteConsoleInputW,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, PROCESS_DUP_HANDLE,
    PROCESS_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};

const WORKER: &str = "REMOVE_EXCEPT_CONSOLE_WORKER_CASE";
const ROOT: &str = "REMOVE_EXCEPT_CONSOLE_WORKER_ROOT";
const WORKER_TEST: &str = "pager_console::console_worker";
const DRIVER_TEST: &str = "pager_console::real_console_acceptance";
const CRASH_CONTROL: &str = "REMOVE_EXCEPT_CONSOLE_CRASH_CONTROL";
const DEADLINE: Duration = Duration::from_secs(20);

fn job() -> OwnedHandle {
    // Null attributes create a non-inheritable, unnamed job owned only by the parent.
    let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    assert!(
        !handle.is_null(),
        "CreateJobObjectW: {}",
        std::io::Error::last_os_error()
    );
    // CreateJobObjectW returned a new owned handle.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // limits has the declared structure size; the owned job stays alive.
    assert_ne!(
        unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        },
        0,
        "SetInformationJobObject: {}",
        std::io::Error::last_os_error()
    );
    job
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().expect("query owned child").is_none() {
            self.0.kill().expect("terminate owned child");
            self.0.wait().expect("reap owned child");
        }
    }
}

fn console_file(name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .unwrap_or_else(|error| panic!("open {name}: {error}"))
}

fn mode(input: &File) -> u32 {
    let mut mode = 0;
    // The file owns a console handle and mode is a writable output parameter.
    assert_ne!(
        unsafe { GetConsoleMode(input.as_raw_handle(), &mut mode) },
        0,
        "GetConsoleMode: {}",
        std::io::Error::last_os_error()
    );
    mode
}

fn screen_info(output: &File) -> CONSOLE_SCREEN_BUFFER_INFO {
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    // The output file remains open and info has space for the complete structure.
    assert_ne!(
        unsafe { GetConsoleScreenBufferInfo(output.as_raw_handle(), &mut info) },
        0,
        "GetConsoleScreenBufferInfo: {}",
        std::io::Error::last_os_error()
    );
    info
}

fn screen(output: &File) -> String {
    let info = screen_info(output);
    read_rows(output, &info, info.srWindow.Top, info.srWindow.Bottom)
}

fn history(output: &File) -> String {
    let info = screen_info(output);
    let end = info.dwCursorPosition.Y.max(info.srWindow.Bottom);
    read_rows(output, &info, end.saturating_sub(200).max(0), end)
}

fn read_rows(output: &File, info: &CONSOLE_SCREEN_BUFFER_INFO, top: i16, bottom: i16) -> String {
    let mut result = String::new();
    for y in top..=bottom {
        let mut row = vec![0u16; info.dwSize.X as usize];
        let mut read = 0;
        // row has exactly dwSize.X UTF-16 slots; the screen buffer owns these coordinates.
        assert_ne!(
            unsafe {
                ReadConsoleOutputCharacterW(
                    output.as_raw_handle(),
                    row.as_mut_ptr(),
                    row.len() as u32,
                    COORD { X: 0, Y: y },
                    &mut read,
                )
            },
            0,
            "ReadConsoleOutputCharacterW: {}",
            std::io::Error::last_os_error()
        );
        result.push_str(String::from_utf16_lossy(&row[..read as usize]).trim_end());
        result.push('\n');
    }
    result
}

fn resize(output: &File, width: i16, height: i16) {
    let window = SMALL_RECT {
        Left: 0,
        Top: 0,
        Right: width - 1,
        Bottom: height - 1,
    };
    // Change the visible viewport, not the scrollback buffer's minimum size.
    assert_ne!(
        unsafe { SetConsoleWindowInfo(output.as_raw_handle(), 1, &window) },
        0,
        "resize window: {}",
        std::io::Error::last_os_error()
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let actual = screen_info(output);
        let observed = (
            actual.srWindow.Right - actual.srWindow.Left + 1,
            actual.srWindow.Bottom - actual.srWindow.Top + 1,
        );
        if observed == (width, height) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "console host did not apply size {width}x{height}; observed {observed:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn send(input: &File, key: u16, character: u16, modifiers: u32) {
    let mut event = KEY_EVENT_RECORD {
        bKeyDown: 1,
        wRepeatCount: 1,
        wVirtualKeyCode: key,
        dwControlKeyState: modifiers,
        ..KEY_EVENT_RECORD::default()
    };
    event.uChar.UnicodeChar = character;
    let mut down = INPUT_RECORD {
        EventType: KEY_EVENT as u16,
        ..INPUT_RECORD::default()
    };
    down.Event.KeyEvent = event;
    event.bKeyDown = 0;
    let mut up = down;
    up.Event.KeyEvent = event;
    let records = [down, up];
    let mut written = 0;
    // records are initialized KEY_EVENT union values; the array is live during the call.
    assert_ne!(
        unsafe {
            WriteConsoleInputW(
                input.as_raw_handle(),
                records.as_ptr(),
                records.len() as u32,
                &mut written,
            )
        },
        0,
        "WriteConsoleInputW: {}",
        std::io::Error::last_os_error()
    );
    assert_eq!(written, records.len() as u32);
}

fn text(input: &File, text: &str) {
    assert!(text.is_ascii());
    for character in text.encode_utf16() {
        let key = if character == 13 {
            13
        } else {
            u16::from((character as u8).to_ascii_uppercase())
        };
        send(input, key, character, 0);
    }
}

fn position(screen: &str) -> Option<(usize, usize)> {
    let line = screen.lines().find(|line| line.contains(" | lines "))?;
    let (_, range) = line.split_once(" | lines ")?;
    let (range, total) = range.split_once(" / ")?;
    let (first, _) = range.split_once('-')?;
    Some((first.parse().ok()?, total.trim().parse().ok()?))
}

fn read_output(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut text = String::new();
        pipe.read_to_string(&mut text)
            .expect("read worker diagnostics");
        text
    })
}

fn join_output(
    stdout: thread::JoinHandle<String>,
    stderr: thread::JoinHandle<String>,
) -> Result<(String, String), String> {
    let stdout = stdout.join();
    let stderr = stderr.join();
    match (stdout, stderr) {
        (Ok(stdout), Ok(stderr)) => Ok((stdout, stderr)),
        (stdout, stderr) => {
            let describe = |result: thread::Result<String>| match result {
                Ok(text) => text,
                Err(error) => {
                    let reason = error
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| error.downcast_ref::<&str>().copied())
                        .unwrap_or("non-string panic");
                    format!("diagnostic reader panicked: {reason}")
                }
            };
            Err(format!(
                "stdout:\n{}\nstderr:\n{}",
                describe(stdout),
                describe(stderr)
            ))
        }
    }
}

#[test]
fn diagnostic_reader_failure_preserves_other_output() {
    for stdout_fails in [true, false] {
        let invalid = || read_output(std::io::Cursor::new(vec![0xff]));
        let valid = || read_output(std::io::Cursor::new(b"other diagnostic".to_vec()));
        let (stdout, stderr) = if stdout_fails {
            (invalid(), valid())
        } else {
            (valid(), invalid())
        };
        let error = join_output(stdout, stderr).expect_err("reader failure must fail the test");
        let (stdout, stderr) = error.split_once("\nstderr:\n").unwrap();
        let (failed, other) = if stdout_fails {
            (stdout, stderr)
        } else {
            (stderr, stdout)
        };
        assert!(failed.contains("diagnostic reader panicked: read worker diagnostics"));
        assert!(other.contains("other diagnostic"));
    }
}

struct Session {
    process: Process,
    input: File,
    output: File,
    original_mode: u32,
}

impl Session {
    fn start(root: &std::path::Path, piped_patterns: bool) -> Self {
        let input = console_file("CONIN$");
        let output = console_file("CONOUT$");
        let info = screen_info(&output);
        eprintln!(
            "console buffer {}x{}, window {}x{}",
            info.dwSize.X,
            info.dwSize.Y,
            info.srWindow.Right - info.srWindow.Left + 1,
            info.srWindow.Bottom - info.srWindow.Top + 1
        );
        let original_mode = mode(&input);
        let mut command = Command::new(assert_cmd::cargo::cargo_bin("remove-except"));
        command
            .arg("--root")
            .arg(root)
            .args(["--pager", "always"])
            .stdout(Stdio::from(output.try_clone().unwrap()))
            .stderr(Stdio::from(output.try_clone().unwrap()));
        if piped_patterns {
            command.arg("--patterns-from-stdin").stdin(Stdio::piped());
        } else {
            command.arg("keep.txt").stdin(input.try_clone().unwrap());
        }
        let mut process = Process(command.spawn().expect("spawn CLI in worker console"));
        if piped_patterns {
            process
                .0
                .stdin
                .take()
                .unwrap()
                .write_all(b"keep.txt\n")
                .unwrap();
        }
        Self {
            process,
            input,
            output,
            original_mode,
        }
    }

    fn wait_for(&mut self, label: &str, predicate: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let current = screen(&self.output);
            if predicate(&current) {
                return current;
            }
            assert!(
                self.process.0.try_wait().unwrap().is_none(),
                "CLI exited before {label}; screen:\n{current}"
            );
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {label}; mode={}; screen:\n{current}",
                mode(&self.input)
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn viewer(&mut self) {
        self.wait_for("viewer", |s| s.contains("c finish") && s.contains("cancel"));
        assert_eq!(
            mode(&self.input) & (ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT),
            0,
            "viewer must use raw console input"
        );
    }

    fn confirm(&mut self, answer: &str) {
        text(&self.input, "c");
        self.wait_for("confirmation", |s| s.contains("[y/N]"));
        assert_eq!(mode(&self.input), self.original_mode);
        text(&self.input, answer);
    }

    fn navigate_and_resize(&mut self) {
        let initial = self.wait_for("position", |s| position(s).is_some());
        let (_, total) = position(&initial).unwrap();
        for (key, character, modifiers, at_start) in [
            (0x28, 0, 0, false), // Down
            (0x26, 0, 0, true),  // Up
            (0x22, 0, 0, false), // PageDown
            (0x21, 0, 0, true),  // PageUp
            (0x23, 0, 0, false), // End
            (0x24, 0, 0, true),  // Home
        ] {
            send(&self.input, key, character, modifiers);
            self.wait_for(&format!("navigation key {key:#x}"), |s| {
                position(s).is_some_and(|(first, _)| (first == 1) == at_start)
            });
        }
        for modifiers in [0, SHIFT_PRESSED] {
            let before = position(&screen(&self.output)).unwrap().0;
            send(&self.input, 9, 9, modifiers);
            self.wait_for("section navigation", |s| {
                position(s).is_some_and(|(first, _)| first != before)
            });
        }
        resize(&self.output, 60, 20);
        self.wait_for("reflow", |s| {
            position(s).is_some_and(|(_, count)| count > total)
        });
        // Reflow preserves a source-line anchor, which may be inside the first filename.
        send(&self.input, 0x24, 0, 0);
        let filename = format!("remove-00-{}.txt", "long-name-".repeat(7));
        self.wait_for("complete wrapped filename at Home", |s| {
            position(s).is_some_and(|(first, count)| first == 1 && count > total)
                && s.replace('\n', "").contains(&filename)
        });
        self.confirm("n\r");
    }

    fn finish(&mut self, expected: i32) {
        let deadline = Instant::now() + DEADLINE;
        let status = loop {
            if let Some(status) = self.process.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "CLI did not exit; screen:\n{}",
                screen(&self.output)
            );
            thread::sleep(Duration::from_millis(20));
        };
        let final_screen = screen(&self.output);
        assert_eq!(status.code(), Some(expected), "{final_screen}");
        assert_eq!(
            mode(&self.input),
            self.original_mode,
            "console input mode not restored; screen:\n{final_screen}"
        );
    }
}

#[test]
#[ignore = "worker entry point; launched only by real_console_acceptance"]
fn console_worker() {
    let case =
        std::env::var(WORKER).expect("run real_console_acceptance, not this worker directly");
    // The parent assigns the worker to a kill-on-close job before allowing CLI creation.
    let mut ready = [0];
    std::io::stdin().read_exact(&mut ready).unwrap();
    assert_eq!(ready, [1]);
    let root = std::path::PathBuf::from(std::env::var_os(ROOT).unwrap());
    let mut session = Session::start(&root, matches!(case.as_str(), "piped" | "piped-yes"));
    session.viewer();
    if case == "abnormal" {
        let control = std::path::PathBuf::from(std::env::var_os(CRASH_CONTROL).unwrap());
        let stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) } as usize;
        std::fs::write(
            control.join("ready.tmp"),
            format!("{} {} {stdout}", std::process::id(), session.process.0.id()),
        )
        .unwrap();
        std::fs::rename(control.join("ready.tmp"), control.join("ready")).unwrap();
        let deadline = Instant::now() + DEADLINE;
        while !control.join("release").exists() {
            assert!(
                Instant::now() < deadline,
                "supervisor did not release worker"
            );
            thread::sleep(Duration::from_millis(20));
        }
        std::process::exit(97);
    }
    match case.as_str() {
        "delete" => session.confirm("yes\r"),
        "piped" => session.confirm("n\r"),
        "piped-yes" => session.confirm("yes\r"),
        "q" => text(&session.input, "q"),
        "escape" => send(&session.input, 27, 27, 0),
        "ctrl-c" => send(&session.input, 0x43, 3, LEFT_CTRL_PRESSED),
        "too-small" => resize(&session.output, 100, 2),
        "navigation" => session.navigate_and_resize(),
        _ => panic!("unknown console case: {case}"),
    }
    let expected = match case.as_str() {
        "delete" | "piped-yes" => 0,
        "too-small" => 1,
        _ => 3,
    };
    session.finish(expected);
    if matches!(case.as_str(), "q" | "escape" | "ctrl-c" | "too-small") {
        assert!(
            !screen(&session.output).contains("[y/N]"),
            "viewer cancellation/error must not prompt for confirmation"
        );
    }
    if case == "too-small" {
        let diagnostics = history(&session.output);
        assert!(
            diagnostics.contains("Terminal is too short"),
            "expected size error in console history:\n{diagnostics}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.join("keep.txt")).unwrap(),
        "keep"
    );
    if matches!(case.as_str(), "delete" | "piped-yes") {
        let error = std::fs::symlink_metadata(root.join("remove.txt"))
            .expect_err("deletion target still exists");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    } else {
        assert_eq!(
            std::fs::read_to_string(root.join("remove.txt")).unwrap(),
            "remove"
        );
    }
    if case == "navigation" {
        for index in 0..40 {
            assert_eq!(
                std::fs::read_to_string(
                    root.join(format!("remove-{index:02}-{}.txt", "long-name-".repeat(7)))
                )
                .unwrap(),
                "remove"
            );
        }
    }
    println!("worker case {case}: verified");
}

#[test]
#[ignore = "opens isolated Windows consoles; run explicitly as documented"]
fn real_console_acceptance() {
    if let Some(control) = std::env::var_os(CRASH_CONTROL) {
        let mut ready = [0];
        std::io::stdin().read_exact(&mut ready).unwrap();
        assert_eq!(ready, [1]);
        let root = std::path::PathBuf::from(control).join("fixture");
        run_case("abnormal", &root);
        return;
    }
    for case in [
        "delete",
        "piped",
        "piped-yes",
        "q",
        "escape",
        "ctrl-c",
        "navigation",
        "too-small",
    ] {
        let root = assert_fs::TempDir::new().unwrap();
        root.child("keep.txt").write_str("keep").unwrap();
        root.child("remove.txt").write_str("remove").unwrap();
        if case == "navigation" {
            for index in 0..40 {
                root.child(format!("remove-{index:02}-{}.txt", "long-name-".repeat(7)))
                    .write_str("remove")
                    .unwrap();
            }
        }
        run_case(case, root.path());
    }
    abnormal_worker_cleanup();
}

fn run_case(case: &str, root: &std::path::Path) {
    let job = job();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", WORKER_TEST, "--nocapture"])
        .env(WORKER, case)
        .env(ROOT, root)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW allocates an isolated, hidden console.
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .expect("create isolated console worker");
    let mut process = Process(child);
    // The worker is blocked on stdin and cannot create descendants until assigned.
    assert_ne!(
        unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.0.as_raw_handle()) },
        0,
        "AssignProcessToJobObject: {}",
        std::io::Error::last_os_error()
    );
    process.0.stdin.take().unwrap().write_all(&[1]).unwrap();
    let stdout = read_output(process.0.stdout.take().unwrap());
    let stderr = read_output(process.0.stderr.take().unwrap());
    let deadline = Instant::now() + DEADLINE * 4;
    while process.0.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            process.0.kill().expect("terminate timed-out worker");
            process.0.wait().expect("reap timed-out worker");
            drop(job);
            let diagnostics = match join_output(stdout, stderr) {
                Ok((stdout, stderr)) => format!("stdout:\n{stdout}\nstderr:\n{stderr}"),
                Err(diagnostics) => diagnostics,
            };
            panic!("console worker timed out: {case}\n{diagnostics}");
        }
        thread::sleep(Duration::from_millis(20));
    }
    if case == "abnormal" {
        let control = std::path::PathBuf::from(std::env::var_os(CRASH_CONTROL).unwrap());
        std::fs::write(control.join("joining"), b"worker exited").unwrap();
    }
    drop(job);
    let status = process.0.wait().unwrap();
    let (stdout, stderr) = join_output(stdout, stderr).unwrap_or_else(|diagnostics| {
        panic!(
            "console case {case}; worker exit: {:?}:\n{diagnostics}",
            status.code()
        )
    });
    assert!(
        status.success(),
        "console case {case} failed; worker exit: {:?}:\n{stdout}\n{stderr}",
        status.code()
    );
    assert!(
        stdout.contains(&format!("worker case {case}: verified")),
        "{stdout}"
    );
    eprintln!("Windows real-console case {case}: passed\n{stderr}");
}

fn open_process(id: u32) -> OwnedHandle {
    let handle = unsafe {
        OpenProcess(
            PROCESS_DUP_HANDLE | PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE,
            0,
            id,
        )
    };
    assert!(
        !handle.is_null(),
        "OpenProcess({id}): {}",
        std::io::Error::last_os_error()
    );
    unsafe { OwnedHandle::from_raw_handle(handle) }
}

fn duplicate_from(process: &OwnedHandle, handle: usize) -> OwnedHandle {
    let mut copy = std::ptr::null_mut();
    assert_ne!(
        unsafe {
            DuplicateHandle(
                process.as_raw_handle(),
                handle as _,
                GetCurrentProcess(),
                &mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        },
        0,
        "DuplicateHandle: {}",
        std::io::Error::last_os_error()
    );
    unsafe { OwnedHandle::from_raw_handle(copy) }
}

fn abnormal_worker_cleanup() {
    let control = assert_fs::TempDir::new().unwrap();
    let root = control.child("fixture");
    root.create_dir_all().unwrap();
    root.child("keep.txt").write_str("keep").unwrap();
    root.child("remove.txt").write_str("remove").unwrap();
    let job = job();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", DRIVER_TEST, "--nocapture"])
        .env(CRASH_CONTROL, control.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn supervised crash driver");
    let mut driver = Process(child);
    assert_ne!(
        unsafe { AssignProcessToJobObject(job.as_raw_handle(), driver.0.as_raw_handle()) },
        0,
        "assign supervisor job: {}",
        std::io::Error::last_os_error()
    );
    let stdout = read_output(driver.0.stdout.take().unwrap());
    let stderr = read_output(driver.0.stderr.take().unwrap());
    let mut cli_handle = None;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        driver.0.stdin.take().unwrap().write_all(&[1]).unwrap();
        let deadline = Instant::now() + DEADLINE * 2;
        let ready = control.path().join("ready");
        while !ready.exists() {
            assert!(
                driver.0.try_wait().unwrap().is_none(),
                "crash driver exited before readiness"
            );
            assert!(
                Instant::now() < deadline,
                "crash worker did not reach viewer"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let data = std::fs::read_to_string(&ready).unwrap();
        let fields = data
            .split_whitespace()
            .map(|s| s.parse::<usize>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(fields.len(), 3);
        let worker = open_process(u32::try_from(fields[0]).unwrap());
        cli_handle = Some(open_process(u32::try_from(fields[1]).unwrap()));
        let cli = cli_handle.as_ref().unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(worker.as_raw_handle(), 0) },
            WAIT_TIMEOUT
        );
        assert_eq!(
            unsafe { WaitForSingleObject(cli.as_raw_handle(), 0) },
            WAIT_TIMEOUT
        );
        {
            let worker_pipe = duplicate_from(&worker, fields[2]);
            let cli_pipe = duplicate_from(cli, fields[2]);
            assert_eq!(
                unsafe { GetFileType(worker_pipe.as_raw_handle()) },
                FILE_TYPE_PIPE
            );
            assert_ne!(
                unsafe {
                    CompareObjectHandles(worker_pipe.as_raw_handle(), cli_pipe.as_raw_handle())
                },
                0,
                "CLI did not inherit the worker diagnostic pipe"
            );
        }
        std::fs::write(control.path().join("release"), b"go").unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(worker.as_raw_handle(), 5000) },
            WAIT_OBJECT_0
        );
        let mut worker_exit = 0;
        assert_ne!(
            unsafe { GetExitCodeProcess(worker.as_raw_handle(), &mut worker_exit) },
            0,
            "GetExitCodeProcess: {}",
            std::io::Error::last_os_error()
        );
        assert_eq!(worker_exit, 97, "worker did not exit at the intended point");
        while driver.0.try_wait().unwrap().is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let finished = driver.0.try_wait().unwrap().is_some();
        if !finished {
            let joining = control.path().join("joining").exists();
            let cli_was_alive =
                unsafe { WaitForSingleObject(cli.as_raw_handle(), 0) } == WAIT_TIMEOUT;
            panic!(
                "crash driver timed out after worker exit; joining={joining}, \
             CLI alive before cleanup={cli_was_alive}"
            );
        }
        let status = driver.0.wait().unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(worker.as_raw_handle(), 5000) },
            WAIT_OBJECT_0
        );
        assert_eq!(
            unsafe { WaitForSingleObject(cli.as_raw_handle(), 5000) },
            WAIT_OBJECT_0
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("keep.txt")).unwrap(),
            "keep"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("remove.txt")).unwrap(),
            "remove"
        );
        status
    }));
    drop(job);
    let reason = result.as_ref().err().map(|error| {
        error
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| error.downcast_ref::<&str>().copied())
            .unwrap_or("non-string panic")
    });
    assert_eq!(
        unsafe { WaitForSingleObject(driver.0.as_raw_handle(), 5000) },
        WAIT_OBJECT_0,
        "supervised crash driver did not terminate after job close; original failure: {reason:?}"
    );
    if let Some(cli) = cli_handle {
        assert_eq!(
            unsafe { WaitForSingleObject(cli.as_raw_handle(), 5000) },
            WAIT_OBJECT_0,
            "supervised CLI did not terminate after job close; original failure: {reason:?}"
        );
    }
    driver.0.wait().expect("reap supervised crash driver");
    let deadline = Instant::now() + Duration::from_secs(5);
    while (!stdout.is_finished() || !stderr.is_finished()) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        stdout.is_finished() && stderr.is_finished(),
        "diagnostic readers did not finish after job close; original failure: {reason:?}"
    );
    let (stdout, stderr) = join_output(stdout, stderr).unwrap_or_else(|diagnostics| {
        panic!("crash supervision failed; original failure: {reason:?}\n{diagnostics}")
    });
    let status = match &result {
        Ok(status) => *status,
        Err(_) => panic!(
            "crash supervision failed: {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            reason.unwrap_or("unknown failure")
        ),
    };
    assert!(
        !status.success(),
        "crash driver unexpectedly succeeded:\n{stdout}\n{stderr}"
    );
    assert!(
        stderr.contains("console case abnormal failed; worker exit: Some(97):"),
        "{stdout}\n{stderr}"
    );
    eprintln!("Windows abnormal-worker cleanup: passed (worker, inherited pipe, CLI termination)");
}
