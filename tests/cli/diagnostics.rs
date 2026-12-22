use super::*;

#[test]
fn clap_invalid_value_diagnostic_escapes_controls_and_literal_backslashes_distinctly() {
    let temp = assert_fs::TempDir::new().unwrap();
    let control_value = "1\n\u{202e}";
    let literal_value = r"1\n\u{202e}";

    let control = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--size-below", control_value])
        .assert()
        .code(2)
        .get_output()
        .clone();
    let control_stderr = String::from_utf8_lossy(&control.stderr);
    assert!(control.stdout.is_empty());
    assert!(control_stderr.contains(r"1\n\u{202e}"));
    assert!(!control_stderr.contains('\u{202e}'));

    let literal = Command::cargo_bin("remove-except")
        .unwrap()
        .current_dir(temp.path())
        .args(["--size-below", literal_value])
        .assert()
        .code(2)
        .get_output()
        .clone();
    let literal_stderr = String::from_utf8_lossy(&literal.stderr);
    assert!(literal.stdout.is_empty());
    assert!(literal_stderr.contains(r"1\\n\\u{202e}"));
    assert!(!literal_stderr.contains('\u{202e}'));
    assert_ne!(control_stderr, literal_stderr);
}

#[test]
fn invoked_name_is_safe_in_help_version_and_usage_errors() {
    #[cfg(unix)]
    use std::os::unix::process::CommandExt;

    let temp = assert_fs::TempDir::new().unwrap();
    #[cfg(unix)]
    let name = "tool\n\u{1b}--\u{202e}\\name";
    #[cfg(windows)]
    let name = "tool--\u{202e}name.exe";
    #[cfg(unix)]
    let expected = r"tool\n\u{1b}--\u{202e}\\name";
    #[cfg(windows)]
    let expected = r"tool--\u{202e}name.exe";

    #[cfg(windows)]
    let executable = {
        let path = temp.path().join(name);
        std::fs::copy(env!("CARGO_BIN_EXE_remove-except"), &path).unwrap();
        path
    };
    #[cfg(unix)]
    let executable = std::path::PathBuf::from(env!("CARGO_BIN_EXE_remove-except"));

    for args in [
        vec!["-h"],
        vec!["--help"],
        vec!["--version"],
        vec![r"--\u{202e}"],
        vec!["--bad\n\u{1b}\u{202e}"],
    ] {
        let mut command = std::process::Command::new(&executable);
        #[cfg(unix)]
        command.arg0(name);
        let output = command
            .current_dir(temp.path())
            .args(&args)
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let is_error = !matches!(args[0], "-h" | "--help" | "--version");
        assert_eq!(output.status.code(), Some(if is_error { 2 } else { 0 }));
        let (rendered, other) = if is_error {
            (&output.stderr, &output.stdout)
        } else {
            (&output.stdout, &output.stderr)
        };
        assert!(other.is_empty());
        let rendered = String::from_utf8_lossy(rendered);
        assert!(!rendered.contains('\u{202e}'), "{rendered:?}");
        assert!(!rendered.contains('\u{1b}'), "{rendered:?}");
        if args[0] != "--version" {
            assert!(rendered.contains(expected), "{rendered:?}");
            assert!(!rendered.contains("tool\n"), "{rendered:?}");
        }
    }
}
