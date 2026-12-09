use super::InputError;
use anyhow::Result;
use std::path::{Path, PathBuf};

pub(super) fn resolve_root(current_dir: &Path, root: Option<PathBuf>) -> Result<PathBuf> {
    let Some(root) = root else {
        return Ok(current_dir.to_path_buf());
    };

    if is_drive_relative_path(&root) {
        return Err(InputError(format!(
            "Drive-relative root paths are not supported: {}",
            root.display()
        ))
        .into());
    }

    if root.is_absolute() {
        Ok(root)
    } else {
        Ok(current_dir.join(root))
    }
}

fn is_drive_relative_path(path: &Path) -> bool {
    let path = path.as_os_str().to_string_lossy();
    let bytes = path.as_bytes();
    cfg!(windows)
        && bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && !bytes
            .get(2)
            .is_some_and(|separator| matches!(separator, b'/' | b'\\'))
}

pub(super) fn display_root_path(path: &Path) -> String {
    let path_text = path.to_string_lossy();

    #[cfg(windows)]
    {
        if let Some(extended_path) = path_text.strip_prefix("\\\\?\\") {
            let unc_path = extended_path.strip_prefix("UNC\\").or_else(|| {
                extended_path
                    .get(..4)
                    .filter(|prefix| prefix.eq_ignore_ascii_case("UNC\\"))
                    .map(|_| &extended_path[4..])
            });
            if let Some(unc_path) = unc_path.filter(|unc_path| {
                is_plain_windows_display_path(unc_path)
                    && unc_path.split('\\').filter(|part| !part.is_empty()).count() >= 2
            }) {
                return format!("\\\\{unc_path}");
            }

            let bytes = extended_path.as_bytes();
            if bytes.first().is_some_and(u8::is_ascii_alphabetic)
                && bytes.get(1) == Some(&b':')
                && bytes.get(2) == Some(&b'\\')
                && is_plain_windows_display_path(extended_path)
            {
                return extended_path.to_owned();
            }
        }
    }

    path_text.into_owned()
}

pub(super) fn escape_control_characters(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            escaped.extend(character.escape_debug());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

#[cfg(windows)]
fn is_plain_windows_display_path(path: &str) -> bool {
    path.split(['\\', '/']).all(|component| {
        component.is_empty() || (!component.ends_with(' ') && !component.ends_with('.'))
    })
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::display_root_path;

    #[test]
    fn escape_control_characters_keeps_paths_on_one_terminal_line() {
        assert_eq!(
            super::escape_control_characters("bad\n\u{1b}[31mname.txt"),
            r"bad\n\u{1b}[31mname.txt"
        );
    }

    #[cfg(windows)]
    #[test]
    fn display_root_path_shortens_standard_extended_drive_and_unc_paths() {
        assert_eq!(
            display_root_path(std::path::Path::new(r"\\?\S:\work\project")),
            r"S:\work\project"
        );
        assert_eq!(
            display_root_path(std::path::Path::new(r"\\?\UNC\server\share\project")),
            r"\\server\share\project"
        );
    }

    #[cfg(windows)]
    #[test]
    fn display_root_path_preserves_extended_prefix_for_special_components() {
        let special_path = r"\\?\S:\work\name.";
        assert_eq!(
            display_root_path(std::path::Path::new(special_path)),
            special_path
        );
    }
}
