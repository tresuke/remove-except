use assert_cmd::Command;

#[path = "cli/completion.rs"]
mod completion;
#[path = "cli/confirmation.rs"]
mod confirmation;
#[path = "cli/diagnostics.rs"]
mod diagnostics;
#[path = "cli/display.rs"]
mod display;
#[path = "cli/json.rs"]
mod json;
#[path = "cli/pager.rs"]
mod pager;
#[path = "cli/patterns.rs"]
mod patterns;
#[path = "cli/patterns_file.rs"]
mod patterns_file;
#[path = "cli/root.rs"]
mod root;
#[path = "cli/safety.rs"]
mod safety;
#[path = "cli/selection.rs"]
mod selection;
#[path = "cli/stdin.rs"]
mod stdin;
mod support;
#[path = "cli/unicode_help.rs"]
mod unicode_help;
#[path = "cli/verify_plan.rs"]
mod verify_plan;

#[test]
fn unavailable_symlink_fixture_is_fatal_only_when_required() {
    const PROBE: &str = "REMOVE_EXCEPT_SYMLINK_FIXTURE_TEST_PROBE";
    const REQUIRED: &str = "REMOVE_EXCEPT_REQUIRE_SYMLINK_TESTS";
    if std::env::var_os(PROBE).is_some() {
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "fixture denied");
        assert!(!support::symlink_fixture_available(Err(error), "probe"));
        return;
    }

    for required in [false, true] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "unavailable_symlink_fixture_is_fatal_only_when_required",
                "--nocapture",
            ])
            .env(PROBE, "1");
        if required {
            command.env(REQUIRED, "1");
        } else {
            command.env_remove(REQUIRED);
        }
        let output = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), !required, "{output:?}");
        assert!(stderr.contains("fixture denied"), "{stderr}");
        assert_eq!(stderr.contains("fixture is required"), required, "{stderr}");
    }
}

#[cfg(unix)]
#[path = "cli/pager_pty.rs"]
mod pager_pty;

#[cfg(windows)]
#[path = "cli/pager_console.rs"]
mod pager_console;

fn parse_json_stdout(output: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).expect("stdout must contain exactly one JSON value")
}

fn relative_paths(plan: &serde_json::Value, section: &str) -> Vec<String> {
    plan[section]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["relative_path"].as_str().unwrap().to_owned())
        .collect()
}

/// Builds a command that cannot open a controlling terminal for confirmation.
fn command_without_terminal() -> Command {
    let binary = assert_cmd::cargo::cargo_bin("remove-except");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let mut command = std::process::Command::new(binary);
        command.creation_flags(DETACHED_PROCESS);
        Command::from_std(command)
    }
    #[cfg(not(windows))]
    {
        let mut command = std::process::Command::new("setsid");
        command.arg(binary);
        Command::from_std(command)
    }
}
