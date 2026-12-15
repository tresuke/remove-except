use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use assert_fs::prelude::*;
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, COORD, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
    ENABLE_PROCESSED_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo, INPUT_RECORD, KEY_EVENT,
    KEY_EVENT_RECORD, LEFT_CTRL_PRESSED, ReadConsoleOutputCharacterW, SHIFT_PRESSED, SMALL_RECT,
    SetConsoleWindowInfo, WriteConsoleInputW,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

const WORKER: &str = "REMOVE_EXCEPT_CONSOLE_WORKER_CASE";
const ROOT: &str = "REMOVE_EXCEPT_CONSOLE_WORKER_ROOT";
const WORKER_TEST: &str = "pager_console::console_worker";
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
    let mut session = Session::start(&root, case == "piped");
    session.viewer();
    match case.as_str() {
        "delete" => session.confirm("yes\r"),
        "piped" => session.confirm("n\r"),
        "q" => text(&session.input, "q"),
        "escape" => send(&session.input, 27, 27, 0),
        "ctrl-c" => send(&session.input, 0x43, 3, LEFT_CTRL_PRESSED),
        "too-small" => resize(&session.output, 100, 2),
        "navigation" => session.navigate_and_resize(),
        _ => panic!("unknown console case: {case}"),
    }
    let expected = match case.as_str() {
        "delete" => 0,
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
    if case == "delete" {
        assert!(!root.join("remove.txt").exists());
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
    for case in [
        "delete",
        "piped",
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
        let job = job();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", WORKER_TEST, "--nocapture"])
            .env(WORKER, case)
            .env(ROOT, root.path())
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
                panic!(
                    "console worker timed out: {case}\n{}\n{}",
                    stdout.join().unwrap(),
                    stderr.join().unwrap()
                );
            }
            thread::sleep(Duration::from_millis(20));
        }
        let stdout = stdout.join().unwrap();
        let stderr = stderr.join().unwrap();
        assert!(
            process.0.wait().unwrap().success(),
            "console case {case} failed:\n{stdout}\n{stderr}"
        );
        assert!(
            stdout.contains(&format!("worker case {case}: verified")),
            "{stdout}"
        );
        eprintln!("Windows real-console case {case}: passed\n{stderr}");
    }
}
