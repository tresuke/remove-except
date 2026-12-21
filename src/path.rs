use anyhow::{Result, bail};
use std::path::{Component, Path};
#[cfg(windows)]
use unicode_casefold::{Locale, UnicodeCaseFold, Variant};

/// Normalizes a path for glob matching, including separators and extended-path notation on Windows.
pub(super) fn normalize_absolute_for_match(path: &str) -> String {
    let normalized = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    if cfg!(windows) {
        if let Some(unc_path) = normalized.strip_prefix("//?/UNC/") {
            return format!("//{unc_path}");
        }
        if let Some(path) = normalized.strip_prefix("//?/") {
            return path.to_owned();
        }
    }
    normalized
}

/// Checks whether a path is the specified directory or is beneath it.
pub(super) fn path_matches_prefix(path: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    strip_path_prefix(path, prefix)
        .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('/'))
}

pub(super) fn paths_equal(left: &str, right: &str) -> bool {
    #[cfg(windows)]
    {
        left.case_fold_with(Variant::Simple, Locale::NonTurkic)
            .eq(right.case_fold_with(Variant::Simple, Locale::NonTurkic))
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

pub(super) fn strip_path_prefix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let mut path_chars = path.char_indices();
    let mut prefix_bytes = 0;
    for _ in prefix.chars() {
        let (index, character) = path_chars.next()?;
        prefix_bytes = index + character.len_utf8();
    }
    paths_equal(&path[..prefix_bytes], prefix).then_some(&path[prefix_bytes..])
}

pub(super) fn is_absolute_pattern(pattern: &str) -> bool {
    Path::new(pattern).is_absolute()
        || (cfg!(windows)
            && (matches!(pattern.as_bytes().first(), Some(b'/' | b'\\'))
                || (pattern.as_bytes().get(1) == Some(&b':')
                    && pattern
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphabetic)
                    && pattern
                        .as_bytes()
                        .get(2)
                        .is_some_and(|separator| matches!(separator, b'/' | b'\\')))))
}

pub(super) fn is_drive_relative_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    cfg!(windows)
        && bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && !bytes
            .get(2)
            .is_some_and(|separator| matches!(separator, b'/' | b'\\'))
}

pub(super) fn is_filesystem_root(path: &Path) -> bool {
    path.components()
        .all(|component| !matches!(component, Component::Normal(_)))
}

pub(super) fn ensure_unicode_path(path: &Path) -> Result<()> {
    if path.to_str().is_none() {
        bail!("Path cannot be represented as Unicode; no plan was created: {path:?}");
    }
    Ok(())
}

/// Formats a relative path for display with platform-independent `/` separators.
pub(super) fn display_path(path: &Path) -> String {
    let mut display_path = String::with_capacity(path.as_os_str().len());
    for component in path.components() {
        if let Component::Normal(value) = component {
            if !display_path.is_empty() {
                display_path.push('/');
            }
            display_path.push_str(&value.to_string_lossy());
        }
    }
    display_path
}

#[cfg(test)]
mod tests {
    use super::{
        display_path, is_filesystem_root, path_matches_prefix, paths_equal, strip_path_prefix,
    };
    use std::path::Path;

    #[test]
    fn display_path_joins_normal_components_and_skips_others() {
        assert_eq!(
            display_path(Path::new("./keep/../nested/file.txt")),
            "keep/nested/file.txt"
        );
    }

    #[test]
    fn path_case_comparison_matches_platform_policy() {
        assert_eq!(paths_equal("Ä", "ä"), cfg!(windows));
        assert_eq!(path_matches_prefix("Ä/file.txt", "ä"), cfg!(windows));
        assert!(!path_matches_prefix("Äother/file.txt", "ä"));
    }

    #[test]
    fn prefix_matching_respects_component_boundaries() {
        assert!(path_matches_prefix("keep/file.txt", ""));
        assert!(path_matches_prefix("keep", "keep"));
        assert!(path_matches_prefix("keep/file.txt", "keep"));
        assert!(!path_matches_prefix("keeper/file.txt", "keep"));
        assert!(!path_matches_prefix("other/keep/file.txt", "keep"));
    }

    #[test]
    fn strip_path_prefix_preserves_suffix_and_rejects_short_paths() {
        assert_eq!(strip_path_prefix("keep", "keep"), Some(""));
        assert_eq!(
            strip_path_prefix("keep/file.txt", "keep"),
            Some("/file.txt")
        );
        assert_eq!(strip_path_prefix("kee", "keep"), None);
    }

    #[cfg(windows)]
    #[test]
    fn prefix_comparison_handles_different_utf8_byte_lengths() {
        assert!(path_matches_prefix("Keep/file.txt", "Keep"));
        assert!(path_matches_prefix("Keep", "Keep"));
        assert!(path_matches_prefix("Keep/file.txt", "Keep"));
        assert!(paths_equal("K", "k"));
        assert!(!paths_equal("ß", "SS"));
    }

    #[test]
    // Verify filesystem roots are identified correctly on Unix and Windows.
    fn identifies_filesystem_root_paths() {
        assert!(is_filesystem_root(Path::new("/")));
        assert!(!is_filesystem_root(Path::new("/folder")));

        #[cfg(windows)]
        {
            assert!(is_filesystem_root(Path::new("C:\\")));
            assert!(is_filesystem_root(Path::new("\\\\server\\share\\")));
            assert!(!is_filesystem_root(Path::new("C:\\folder")));
            assert!(is_filesystem_root(Path::new(r"\\?\C:\")));
            assert!(!is_filesystem_root(Path::new(r"\\?\C:\folder")));
            assert!(is_filesystem_root(Path::new(r"\\?\UNC\server\share\")));
            assert!(!is_filesystem_root(Path::new(
                r"\\?\UNC\server\share\folder"
            )));
        }
    }

    #[cfg(windows)]
    #[test]
    fn identifies_windows_drive_relative_paths() {
        assert!(super::is_drive_relative_path("C:folder"));
        assert!(!super::is_drive_relative_path("C:\\folder"));
        assert!(!super::is_drive_relative_path("\\\\server\\share\\folder"));
    }
}
