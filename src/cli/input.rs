use super::error::InputError;
use super::paths::{
    escape_input_diagnostic, is_drive_relative_path, same_path, truncate_input_diagnostic,
};
use anyhow::{Context, Result};
use remove_except::RemovalPlan;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(super) const MAX_PATTERN_FILE_BYTES: usize = 1024 * 1024;
pub(super) const MAX_VERIFY_PLAN_BYTES: usize = 16 * 1024 * 1024;
const MAX_FILE_DETAILS: usize = 10;

#[derive(Debug)]
pub(super) struct PatternFileInfo {
    path: PathBuf,
    pattern_count: usize,
    byte_count: usize,
    name_path: Option<PathBuf>,
    resolved_path: Option<PathBuf>,
}

#[derive(Debug)]
pub(super) struct VerifyPlanFileInfo {
    path: PathBuf,
    name_path: Option<PathBuf>,
    resolved_path: Option<PathBuf>,
}

/// Reads keep patterns, one per LF- or CRLF-terminated UTF-8 line.
///
/// A single leading byte-order mark is removed and completely empty lines are ignored.
/// Whitespace and `#` are kept as literal pattern characters. Invalid UTF-8 and NUL
/// characters, which typically indicate UTF-16 or binary input, are rejected.
pub(super) fn read_patterns(mut reader: impl Read) -> Result<Vec<String>> {
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .context("Failed to read keep patterns from standard input")?;
    parse_patterns(&bytes, "Standard input")
}

pub(super) fn read_pattern_files(
    paths: &[PathBuf],
    startup_directory: &Path,
) -> Result<(Vec<String>, Vec<PatternFileInfo>)> {
    read_pattern_files_with_opener(paths, startup_directory, open_input_file)
}

pub(super) fn read_verify_plan_file(
    path: &Path,
    startup_directory: &Path,
) -> Result<(Vec<u8>, VerifyPlanFileInfo)> {
    read_verify_plan_file_with_hooks(
        path,
        startup_directory,
        open_input_file,
        opened_file_is_regular,
        read_verify_plan_bytes,
    )
}

fn read_verify_plan_file_with_hooks(
    path: &Path,
    startup_directory: &Path,
    mut open: impl FnMut(&Path) -> io::Result<File>,
    mut inspect: impl FnMut(&File) -> io::Result<bool>,
    read: impl FnOnce(File) -> io::Result<Vec<u8>>,
) -> Result<(Vec<u8>, VerifyPlanFileInfo)> {
    if is_drive_relative_path(path) {
        return Err(InputError(format!(
            "Drive-relative plan file paths are not supported: {}",
            escape_input_diagnostic(&path.to_string_lossy())
        ))
        .into());
    }

    let absolute_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        startup_directory.join(path)
    };
    let displayed_path = escape_input_diagnostic(&path.to_string_lossy());
    let metadata = fs::metadata(&absolute_path).map_err(|error| {
        InputError(format!(
            "Plan file {displayed_path} cannot be accessed: {error}"
        ))
    })?;
    if !metadata.is_file() {
        return Err(InputError(format!("Plan file {displayed_path} is not a regular file")).into());
    }

    let file = open(&absolute_path).map_err(|error| {
        InputError(format!(
            "Plan file {displayed_path} cannot be opened: {error}"
        ))
    })?;
    if !inspect(&file)
        .with_context(|| format!("Failed to inspect opened plan file {displayed_path}"))?
    {
        return Err(InputError(format!("Plan file {displayed_path} is not a regular file")).into());
    }

    let metadata = file
        .metadata()
        .with_context(|| format!("Failed to inspect opened plan file {displayed_path}"))?;
    if metadata.len() > MAX_VERIFY_PLAN_BYTES as u64 {
        return Err(InputError(format!(
            "Plan file {displayed_path} exceeds the 16 MiB limit"
        ))
        .into());
    }

    let bytes = read(file).with_context(|| format!("Failed to read plan file {displayed_path}"))?;
    if bytes.len() > MAX_VERIFY_PLAN_BYTES {
        return Err(InputError(format!(
            "Plan file {displayed_path} exceeds the 16 MiB limit"
        ))
        .into());
    }

    let (name_path, resolved_path) = path_aliases(&absolute_path);
    Ok((
        bytes,
        VerifyPlanFileInfo {
            path: path.to_path_buf(),
            name_path,
            resolved_path,
        },
    ))
}

fn read_verify_plan_bytes(file: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_VERIFY_PLAN_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn read_pattern_files_with_opener(
    paths: &[PathBuf],
    startup_directory: &Path,
    mut open: impl FnMut(&Path) -> io::Result<File>,
) -> Result<(Vec<String>, Vec<PatternFileInfo>)> {
    read_pattern_files_with_hooks(
        paths,
        startup_directory,
        &mut open,
        opened_file_is_regular,
        read_pattern_file_bytes,
    )
}

fn read_pattern_files_with_hooks(
    paths: &[PathBuf],
    startup_directory: &Path,
    mut open: impl FnMut(&Path) -> io::Result<File>,
    mut validate_opened_file: impl FnMut(&File) -> io::Result<bool>,
    mut read_file: impl FnMut(File, usize, &str) -> Result<Vec<u8>>,
) -> Result<(Vec<String>, Vec<PatternFileInfo>)> {
    let mut remaining = MAX_PATTERN_FILE_BYTES;
    let mut patterns = Vec::new();
    let mut files = Vec::with_capacity(paths.len());

    for path in paths {
        let absolute_path = if path.is_absolute() {
            path.clone()
        } else {
            startup_directory.join(path)
        };
        let displayed_path = truncate_input_diagnostic(&path.to_string_lossy());
        if is_drive_relative_path(path) {
            return Err(InputError(format!(
                "Drive-relative pattern file paths are not supported: {displayed_path}"
            ))
            .into());
        }
        let metadata = fs::metadata(&absolute_path).map_err(|error| {
            InputError(format!(
                "Pattern file {displayed_path} cannot be accessed: {error}"
            ))
        })?;
        if !metadata.is_file() {
            return Err(InputError(format!(
                "Pattern file {displayed_path} is not a regular file"
            ))
            .into());
        }

        let file = open(&absolute_path).map_err(|error| {
            InputError(format!(
                "Pattern file {displayed_path} cannot be opened: {error}"
            ))
        })?;
        if !validate_opened_file(&file)
            .with_context(|| format!("Failed to inspect opened pattern file {displayed_path}"))?
        {
            return Err(InputError(format!(
                "Pattern file {displayed_path} is not a regular file"
            ))
            .into());
        }

        let (name_path, resolved_path) = path_aliases(&absolute_path);
        let bytes = read_file(file, remaining, &displayed_path)?;
        if bytes.len() > remaining {
            return Err(InputError(format!(
                "Pattern files exceed the cumulative 1 MiB limit at {displayed_path}"
            ))
            .into());
        }
        remaining -= bytes.len();
        let source = format!("Pattern file {displayed_path}");
        let file_patterns = parse_patterns(&bytes, &source)?;
        let pattern_count = file_patterns.len();
        patterns.extend(file_patterns);
        files.push(PatternFileInfo {
            path: path.clone(),
            pattern_count,
            byte_count: bytes.len(),
            name_path,
            resolved_path,
        });
    }

    Ok((patterns, files))
}

fn read_pattern_file_bytes(
    reader: impl Read,
    remaining: usize,
    displayed_path: &str,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(remaining as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("Failed to read pattern file {displayed_path}"))?;
    Ok(bytes)
}

fn parse_patterns(bytes: &[u8], source: &str) -> Result<Vec<String>> {
    let input = bytes
        .strip_prefix(b"\xEF\xBB\xBF".as_slice())
        .unwrap_or(bytes);

    let mut patterns = Vec::new();
    let mut lines = input.split(|byte| *byte == b'\n').peekable();
    let mut line_number = 0;
    while let Some(line) = lines.next() {
        line_number += 1;
        let line = if lines.peek().is_some() {
            line.strip_suffix(b"\r").unwrap_or(line)
        } else {
            line
        };
        let pattern = std::str::from_utf8(line)
            .map_err(|_| InputError(format!("{source} line {line_number} is not valid UTF-8")))?;
        if pattern.contains('\0') {
            return Err(InputError(format!(
                "{source} line {line_number} contains a NUL character; input must be UTF-8 text"
            ))
            .into());
        }
        if !pattern.is_empty() {
            patterns.push(pattern.to_owned());
        }
    }
    Ok(patterns)
}

fn path_aliases(path: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let name_path = path
        .file_name()
        .and_then(|name| path.parent().map(|parent| (parent, name)))
        .and_then(|(parent, name)| {
            fs::canonicalize(parent)
                .ok()
                .map(|parent| parent.join(name))
        });
    let resolved_path = fs::canonicalize(path).ok();
    (name_path, resolved_path)
}

fn open_input_file(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        File::open(path)
    }
}

#[cfg(windows)]
fn opened_file_is_regular(file: &File) -> io::Result<bool> {
    use std::os::windows::io::RawHandle;
    use windows_sys::Win32::Foundation::{GetLastError, NO_ERROR, SetLastError};
    use windows_sys::Win32::Storage::FileSystem::GetFileType;

    opened_file_is_regular_with_file_type(file, |handle: RawHandle| unsafe {
        SetLastError(NO_ERROR);
        let file_type = GetFileType(handle);
        if file_type == windows_sys::Win32::Storage::FileSystem::FILE_TYPE_UNKNOWN {
            let error = GetLastError();
            if error != NO_ERROR {
                return Err(io::Error::from_raw_os_error(error as i32));
            }
        }
        Ok(file_type)
    })
}

#[cfg(windows)]
fn opened_file_is_regular_with_file_type(
    file: &File,
    get_file_type: impl FnOnce(std::os::windows::io::RawHandle) -> io::Result<u32>,
) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::FILE_TYPE_DISK;

    let metadata = file.metadata()?;
    let file_type = get_file_type(file.as_raw_handle())?;
    Ok(file_type == FILE_TYPE_DISK && metadata.is_file())
}

#[cfg(unix)]
fn opened_file_is_regular(file: &File) -> io::Result<bool> {
    Ok(file.metadata()?.is_file())
}

pub(super) fn write_pattern_file_report(
    output: &mut impl Write,
    files: &[PatternFileInfo],
    plan: &RemovalPlan,
) -> io::Result<()> {
    if files.is_empty() {
        return Ok(());
    }

    let pattern_count: usize = files.iter().map(|file| file.pattern_count).sum();
    let byte_count: usize = files.iter().map(|file| file.byte_count).sum();
    writeln!(
        output,
        "Pattern files: {} file(s), {pattern_count} pattern(s), {byte_count} bytes total.",
        files.len()
    )?;
    for (index, file) in files.iter().take(MAX_FILE_DETAILS).enumerate() {
        writeln!(
            output,
            "  {}. {} ({} pattern(s))",
            index + 1,
            escape_input_diagnostic(&file.path.to_string_lossy()),
            file.pattern_count
        )?;
    }
    if files.len() > MAX_FILE_DETAILS {
        writeln!(
            output,
            "  ... {} additional pattern file(s) omitted.",
            files.len() - MAX_FILE_DETAILS
        )?;
    }

    let mut warnings = Vec::new();
    for file in files {
        let name_is_deleted = file
            .name_path
            .as_deref()
            .is_some_and(|path| is_deletion_target(path, plan));
        let resolved_is_deleted = file
            .resolved_path
            .as_deref()
            .is_some_and(|path| is_deletion_target(path, plan));
        let aliases_are_equal = file
            .name_path
            .as_deref()
            .zip(file.resolved_path.as_deref())
            .is_some_and(|(name, resolved)| same_path(name, resolved));

        if aliases_are_equal && (name_is_deleted || resolved_is_deleted) {
            warnings.push((
                &file.path,
                "its name and resolved target are deletion targets",
            ));
        } else {
            if name_is_deleted {
                warnings.push((&file.path, "its name is a deletion target"));
            }
            if resolved_is_deleted {
                warnings.push((&file.path, "its resolved target is a deletion target"));
            }
        }
    }

    for (path, reason) in warnings.iter().take(MAX_FILE_DETAILS) {
        writeln!(
            output,
            "WARNING: Pattern file {} may be deleted because {reason}.",
            escape_input_diagnostic(&path.to_string_lossy())
        )?;
    }
    if warnings.len() > MAX_FILE_DETAILS {
        writeln!(
            output,
            "WARNING: {} additional pattern-file deletion warning(s) omitted.",
            warnings.len() - MAX_FILE_DETAILS
        )?;
    }
    output.flush()
}

pub(super) fn write_verify_plan_file_warning(
    output: &mut impl Write,
    file: Option<&VerifyPlanFileInfo>,
    plan: &RemovalPlan,
) -> io::Result<()> {
    let Some(file) = file else {
        return Ok(());
    };

    let name_is_deleted = file
        .name_path
        .as_deref()
        .is_some_and(|path| is_deletion_target(path, plan));
    let resolved_is_deleted = file
        .resolved_path
        .as_deref()
        .is_some_and(|path| is_deletion_target(path, plan));
    let reason = if name_is_deleted && resolved_is_deleted {
        Some("its name and resolved target are deletion targets")
    } else if name_is_deleted {
        Some("its name is a deletion target")
    } else if resolved_is_deleted {
        Some("its resolved target is a deletion target")
    } else {
        None
    };

    if let Some(reason) = reason {
        writeln!(
            output,
            "WARNING: Plan file {} may be deleted because {reason}.",
            escape_input_diagnostic(&file.path.to_string_lossy())
        )?;
        output.flush()?;
    }
    Ok(())
}

fn is_deletion_target(path: &Path, plan: &RemovalPlan) -> bool {
    plan.delete_items()
        .iter()
        .any(|item| same_path(item.path(), path))
}

#[cfg(test)]
mod tests {
    use super::super::error::InputError;
    use super::{
        MAX_PATTERN_FILE_BYTES, MAX_VERIFY_PLAN_BYTES, open_input_file, opened_file_is_regular,
        read_pattern_file_bytes, read_pattern_files, read_pattern_files_with_hooks,
        read_pattern_files_with_opener, read_patterns, read_verify_plan_file,
        read_verify_plan_file_with_hooks, write_pattern_file_report,
    };
    use assert_fs::prelude::*;
    use remove_except::build_plan;
    use std::path::PathBuf;

    #[test]
    fn pattern_file_read_failure_is_a_runtime_error() {
        struct FailedReader;
        impl std::io::Read for FailedReader {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("injected read failure"))
            }
        }

        let error = read_pattern_file_bytes(FailedReader, 100, "patterns.txt").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Failed to read pattern file patterns.txt")
        );
        assert!(matches!(
            super::super::classify_run_error(error),
            super::super::CliError::Runtime(_)
        ));
    }

    #[test]
    fn verify_plan_file_enforces_the_exact_byte_limit() {
        let temp = assert_fs::TempDir::new().unwrap();
        let file = temp.child("plan.json");
        file.write_binary(&vec![b' '; MAX_VERIFY_PLAN_BYTES])
            .unwrap();

        let (bytes, _) =
            read_verify_plan_file(PathBuf::from("plan.json").as_path(), temp.path()).unwrap();
        assert_eq!(bytes.len(), MAX_VERIFY_PLAN_BYTES);

        file.write_binary(&vec![b' '; MAX_VERIFY_PLAN_BYTES + 1])
            .unwrap();
        let error = read_verify_plan_file(file.path(), temp.path()).unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
        assert!(error.to_string().contains("16 MiB limit"));
    }

    #[test]
    fn verify_plan_file_does_not_read_when_handle_inspection_fails_or_rejects() {
        let temp = assert_fs::TempDir::new().unwrap();
        let file = temp.child("plan.json");
        file.write_str("{}").unwrap();

        let error = read_verify_plan_file_with_hooks(
            PathBuf::from("plan.json").as_path(),
            temp.path(),
            open_input_file,
            |_| Err(std::io::Error::other("injected handle inspection failure")),
            |_| panic!("plan file must not be read after handle inspection fails"),
        )
        .unwrap_err();
        assert!(matches!(
            super::super::classify_run_error(error),
            super::super::CliError::Runtime(_)
        ));

        let error = read_verify_plan_file_with_hooks(
            PathBuf::from("plan.json").as_path(),
            temp.path(),
            open_input_file,
            |_| Ok(false),
            |_| panic!("plan file must not be read after a non-regular result"),
        )
        .unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
    }

    #[test]
    fn verify_plan_file_read_failure_is_a_runtime_error() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("plan.json").write_str("{}").unwrap();

        let error = read_verify_plan_file_with_hooks(
            PathBuf::from("plan.json").as_path(),
            temp.path(),
            open_input_file,
            |_| Ok(true),
            |_| Err(std::io::Error::other("injected plan read failure")),
        )
        .unwrap_err();
        assert!(matches!(
            super::super::classify_run_error(error),
            super::super::CliError::Runtime(_)
        ));
    }

    #[test]
    fn opened_handle_validation_accepts_regular_files() {
        let temp = assert_fs::TempDir::new().unwrap();
        let file = temp.child("regular.txt");
        file.write_str("keep\n").unwrap();
        assert!(opened_file_is_regular(&open_input_file(file.path()).unwrap()).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn opened_handle_validation_rejects_special_files() {
        let temp = assert_fs::TempDir::new().unwrap();
        let special = special_file(&temp);
        let file = open_input_file(&special).unwrap();
        assert!(!matches!(opened_file_is_regular(&file), Ok(true)));
    }

    #[test]
    fn pattern_file_reading_does_not_read_when_final_validation_fails() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("regular.txt").write_str("keep\n").unwrap();
        let mut read_attempted = false;
        let error = read_pattern_files_with_hooks(
            &[PathBuf::from("regular.txt")],
            temp.path(),
            open_input_file,
            |_| Ok(false),
            |_, _, _| {
                read_attempted = true;
                Ok(Vec::new())
            },
        )
        .unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
        assert!(!read_attempted);
    }

    #[test]
    fn pattern_file_reading_accepts_a_regular_opened_file() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("patterns.txt").write_str("keep.txt\n").unwrap();

        let (patterns, files) = read_pattern_files_with_opener(
            &[PathBuf::from("patterns.txt")],
            temp.path(),
            open_input_file,
        )
        .unwrap();

        assert_eq!(patterns, ["keep.txt"]);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].pattern_count, 1);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn pattern_file_reading_rechecks_the_opened_handle() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("regular.txt").write_str("keep\n").unwrap();
        let special = special_file(&temp);
        let mut opened = false;
        let error =
            read_pattern_files_with_opener(&[PathBuf::from("regular.txt")], temp.path(), |_| {
                opened = true;
                open_input_file(&special)
            })
            .unwrap_err();
        assert!(opened);
        assert!(
            error.downcast_ref::<InputError>().is_some()
                || error
                    .to_string()
                    .contains("Failed to inspect opened pattern file")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_non_disk_file_type_is_rejected_after_regular_metadata_passes() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_TYPE_CHAR, FILE_TYPE_DISK, GetFileType,
        };

        let temp = assert_fs::TempDir::new().unwrap();
        let file = temp.child("regular.txt");
        file.write_str("keep\n").unwrap();
        let opened = open_input_file(file.path()).unwrap();

        assert!(opened.metadata().unwrap().is_file());
        assert_eq!(
            unsafe { GetFileType(opened.as_raw_handle()) },
            FILE_TYPE_DISK
        );
        assert!(opened_file_is_regular(&opened).unwrap());

        let mut queried = false;
        let is_regular = super::opened_file_is_regular_with_file_type(&opened, |handle| {
            queried = true;
            assert_eq!(handle, opened.as_raw_handle());
            Ok(FILE_TYPE_CHAR)
        })
        .unwrap();
        assert!(queried);
        assert!(!is_regular);
    }

    #[cfg(windows)]
    #[test]
    fn windows_opened_handle_type_query_errors_are_runtime_errors() {
        let temp = assert_fs::TempDir::new().unwrap();
        let file = temp.child("regular.txt");
        file.write_str("keep\n").unwrap();
        let opened = open_input_file(file.path()).unwrap();

        let error = super::opened_file_is_regular_with_file_type(&opened, |_| {
            Err(std::io::Error::other("injected GetFileType failure"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "injected GetFileType failure");
    }

    #[cfg(unix)]
    fn special_file(temp: &assert_fs::TempDir) -> PathBuf {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let path = temp.path().join("input.fifo");
        let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        path
    }

    #[cfg(windows)]
    fn special_file(_: &assert_fs::TempDir) -> PathBuf {
        PathBuf::from("NUL")
    }

    #[test]
    // Verify stdin patterns strip only a leading BOM and line terminators and skip empty lines.
    fn read_patterns_parses_lines_literally() {
        let input = "\u{feff}a.txt\r\n\r\n\n  \n#b\n\u{feff}c\n tail \r\nlast".as_bytes();
        assert_eq!(
            read_patterns(input).unwrap(),
            ["a.txt", "  ", "#b", "\u{feff}c", " tail ", "last"]
        );
        assert!(read_patterns("\n\r\n".as_bytes()).unwrap().is_empty());
    }

    #[test]
    // Verify invalid UTF-8 reports the failing line as an input error.
    fn read_patterns_rejects_invalid_utf8() {
        let error = read_patterns(b"ok\r\nbad\xff\n".as_slice()).unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
        assert!(error.to_string().contains("line 2"));
    }

    #[test]
    fn read_patterns_keeps_a_final_unterminated_carriage_return() {
        assert_eq!(read_patterns("a\r".as_bytes()).unwrap(), ["a\r"]);
        assert_eq!(read_patterns("\r".as_bytes()).unwrap(), ["\r"]);
        assert_eq!(read_patterns("a\r\r\nb".as_bytes()).unwrap(), ["a\r", "b"]);
    }

    #[test]
    // Verify NUL characters, such as those from UTF-16 input without a BOM, are rejected.
    fn read_patterns_rejects_nul_characters() {
        let error = read_patterns(b"ok\nk\0e\0e\0p\0\n".as_slice()).unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
        assert!(
            error
                .to_string()
                .contains("line 2 contains a NUL character")
        );
    }

    #[test]
    fn pattern_files_share_the_stdin_format_and_count_raw_bytes() {
        let temp = assert_fs::TempDir::new().unwrap();
        let first = temp.child("first.txt");
        first
            .write_binary(b"\xef\xbb\xbfkeep.txt\r\n\r\n #literal\n")
            .unwrap();
        let empty = temp.child("empty.txt");
        empty.write_binary(b"").unwrap();

        let (patterns, files) = read_pattern_files(
            &[PathBuf::from("first.txt"), PathBuf::from("empty.txt")],
            temp.path(),
        )
        .unwrap();

        assert_eq!(patterns, ["keep.txt", " #literal"]);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].pattern_count, 2);
        assert_eq!(
            files[0].byte_count,
            b"\xef\xbb\xbfkeep.txt\r\n\r\n #literal\n".len()
        );
        assert_eq!(files[1].byte_count, 0);
    }

    #[test]
    fn pattern_files_accept_the_cumulative_byte_limit_and_empty_files_after_it() {
        let temp = assert_fs::TempDir::new().unwrap();
        let full = temp.child("full.txt");
        full.write_binary(&vec![b'\n'; MAX_PATTERN_FILE_BYTES])
            .unwrap();
        let empty = temp.child("empty.txt");
        empty.write_binary(b"").unwrap();

        let (patterns, files) = read_pattern_files(
            &[PathBuf::from("full.txt"), PathBuf::from("empty.txt")],
            temp.path(),
        )
        .unwrap();
        assert!(patterns.is_empty());
        assert_eq!(
            files.iter().map(|file| file.byte_count).sum::<usize>(),
            MAX_PATTERN_FILE_BYTES
        );

        let extra = temp.child("extra.txt");
        extra.write_binary(b"x").unwrap();
        let error = read_pattern_files(
            &[
                PathBuf::from("full.txt"),
                PathBuf::from("empty.txt"),
                PathBuf::from("extra.txt"),
            ],
            temp.path(),
        )
        .unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
        assert!(error.to_string().contains("extra.txt"));
    }

    #[test]
    fn pattern_files_reject_directories_and_report_invalid_lines() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("directory").create_dir_all().unwrap();
        let error = read_pattern_files(&[PathBuf::from("directory")], temp.path()).unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
        assert!(error.to_string().contains("not a regular file"));

        temp.child("invalid.txt")
            .write_binary(b"ok\nbad\xff\n")
            .unwrap();
        let error = read_pattern_files(&[PathBuf::from("invalid.txt")], temp.path()).unwrap_err();
        assert!(error.downcast_ref::<InputError>().is_some());
        assert!(error.to_string().contains("invalid.txt line 2"));
    }

    #[test]
    fn pattern_file_warning_reports_name_and_resolved_target_after_plan_input() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        let pattern_file = temp.child("patterns.txt");
        pattern_file.write_str("keep.txt\n").unwrap();
        let (patterns, files) =
            read_pattern_files(&[PathBuf::from("patterns.txt")], temp.path()).unwrap();
        let plan = build_plan(temp.path(), &patterns).unwrap();
        let mut report = Vec::new();

        write_pattern_file_report(&mut report, &files, &plan).unwrap();

        let report = String::from_utf8(report).unwrap();
        assert!(report.contains("Pattern files: 1 file(s), 1 pattern(s),"));
        assert!(report.contains("WARNING: Pattern file patterns.txt may be deleted because its name and resolved target are deletion targets."));
    }
}
