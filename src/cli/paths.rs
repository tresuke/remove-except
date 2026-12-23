use super::error::InputError;
use anyhow::Result;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use unicode_casefold::{Locale, UnicodeCaseFold, Variant};
use unicode_segmentation::UnicodeSegmentation;

const INPUT_DIAGNOSTIC_MAX_GRAPHEMES: usize = 200;
const INPUT_DIAGNOSTIC_MAX_BYTES: usize = 512;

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

pub(super) fn is_drive_relative_path(path: &Path) -> bool {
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
        // Keep the prefix when stripping it would make trailing spaces or periods ambiguous.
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

pub(super) fn escape_terminal_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        escape_terminal_character(&mut escaped, character);
    }
    escaped
}

pub(super) fn escape_input_diagnostic(text: &str) -> String {
    escape_terminal_text(&truncate_input_diagnostic(text))
}

pub(super) fn truncate_input_diagnostic(text: &str) -> String {
    let mut limited = String::new();
    let mut graphemes = text.graphemes(true);
    let mut truncated = false;

    for (count, grapheme) in graphemes.by_ref().enumerate() {
        if count == INPUT_DIAGNOSTIC_MAX_GRAPHEMES
            || limited.len().saturating_add(grapheme.len()) > INPUT_DIAGNOSTIC_MAX_BYTES
        {
            truncated = true;
            break;
        }
        limited.push_str(grapheme);
    }

    truncated |= graphemes.next().is_some();
    if truncated {
        limited.push_str("...");
    }
    limited
}

pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    let left = normalize_path_for_comparison(left);
    let right = normalize_path_for_comparison(right);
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

fn normalize_path_for_comparison(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    {
        let path = path.replace('\\', "/");
        if let Some(unc_path) = path.strip_prefix("//?/UNC/") {
            return format!("//{unc_path}");
        }
        if let Some(path) = path.strip_prefix("//?/") {
            return path.to_owned();
        }
        path
    }
    #[cfg(not(windows))]
    {
        path.into_owned()
    }
}

pub(super) fn escape_formatted_diagnostic(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\n' {
            escaped.push(character);
        } else {
            escape_terminal_character(&mut escaped, character);
        }
    }
    escaped
}

fn escape_terminal_character(escaped: &mut String, character: char) {
    if character == '\\' {
        escaped.push_str("\\\\");
    } else if character.is_control() {
        escaped.extend(character.escape_debug());
    } else if is_bidi_control(character) {
        escaped.extend(character.escape_unicode());
    } else {
        escaped.push(character);
    }
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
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
    fn escape_terminal_text_keeps_paths_on_one_terminal_line() {
        assert_eq!(
            super::escape_terminal_text("bad\n\u{1b}[31mname.txt"),
            r"bad\n\u{1b}[31mname.txt"
        );
    }

    #[test]
    fn escapes_bidirectional_controls_with_one_backslash() {
        assert_eq!(
            super::escape_terminal_text(
                "\u{061c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}"
            ),
            r"\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}"
        );
    }

    #[test]
    fn distinguishes_control_and_bidi_escapes_from_literal_backslash_text() {
        assert_ne!(
            super::escape_terminal_text("line\n"),
            super::escape_terminal_text(r"line\n")
        );
        assert_ne!(
            super::escape_terminal_text("\u{202e}"),
            super::escape_terminal_text(r"\u{202e}")
        );
        assert_eq!(super::escape_terminal_text(r"\u{202e}"), r"\\u{202e}");
    }

    #[test]
    fn formatted_diagnostics_keep_formatter_newlines_and_escape_text() {
        assert_eq!(
            super::escape_formatted_diagnostic("first\nbad\u{202e}\\name"),
            "first\nbad\\u{202e}\\\\name"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_root_display_distinguishes_bidi_controls_from_literal_escapes() {
        let control_path = std::path::Path::new("/tmp/a\u{202e}b");
        let literal_path = std::path::Path::new(r"/tmp/a\u{202e}b");
        let control_display = super::escape_terminal_text(&super::display_root_path(control_path));
        let literal_display = super::escape_terminal_text(&super::display_root_path(literal_path));

        assert_ne!(control_display, literal_display);
        assert!(control_display.ends_with(r"a\u{202e}b"));
        assert!(literal_display.ends_with(r"a\\u{202e}b"));
    }

    #[test]
    fn keeps_joiners_combining_marks_and_variation_selectors() {
        let text = "👩‍💻e\u{301}✈️";
        assert_eq!(super::escape_terminal_text(text), text);
    }

    #[test]
    fn truncates_input_diagnostics_before_escaping_at_grapheme_and_byte_limits() {
        let grapheme_limited = "a".repeat(201);
        assert_eq!(
            super::truncate_input_diagnostic(&grapheme_limited),
            format!("{}...", "a".repeat(200))
        );

        let byte_limited = format!("{}tail", "😀".repeat(129));
        assert_eq!(
            super::truncate_input_diagnostic(&byte_limited),
            format!("{}...", "😀".repeat(128))
        );

        let cluster = "👩‍💻";
        assert_eq!(
            super::truncate_input_diagnostic(&format!("{cluster}tail")),
            format!("{cluster}tail")
        );
        let oversized_cluster = format!("a{}\u{301}tail", "\u{301}".repeat(300));
        assert_eq!(super::truncate_input_diagnostic(&oversized_cluster), "...");
        assert_eq!(
            super::escape_input_diagnostic("bad\n\u{202e}"),
            r"bad\n\u{202e}"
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

    #[cfg(windows)]
    #[test]
    fn windows_root_display_distinguishes_bidi_controls_from_literal_escapes() {
        let control_path = std::path::Path::new("S:\\work\\a\u{202e}b");
        let literal_path = std::path::Path::new(r"S:\work\a\u{202e}b");
        let control_display = super::escape_terminal_text(&super::display_root_path(control_path));
        let literal_display = super::escape_terminal_text(&super::display_root_path(literal_path));

        assert_ne!(control_display, literal_display);
        assert_eq!(control_display, r"S:\\work\\a\u{202e}b");
        assert_eq!(literal_display, r"S:\\work\\a\\u{202e}b");
    }

    #[cfg(windows)]
    #[test]
    fn windows_unc_and_extended_roots_distinguish_separator_from_bidi_escape() {
        let cases = [
            (
                "\\\\server\\share\\a\u{202e}b",
                r"\\server\share\a\u{202e}b",
                r"\\\\server\\share\\a\u{202e}b",
                r"\\\\server\\share\\a\\u{202e}b",
            ),
            (
                "\\\\?\\S:\\work\\a\u{202e}b",
                r"\\?\S:\work\a\u{202e}b",
                r"S:\\work\\a\u{202e}b",
                r"S:\\work\\a\\u{202e}b",
            ),
            (
                "\\\\?\\S:\\work.\\a\u{202e}b",
                r"\\?\S:\work.\a\u{202e}b",
                r"\\\\?\\S:\\work.\\a\u{202e}b",
                r"\\\\?\\S:\\work.\\a\\u{202e}b",
            ),
            (
                "\\\\?\\UNC\\server\\share.\\a\u{202e}b",
                r"\\?\UNC\server\share.\a\u{202e}b",
                r"\\\\?\\UNC\\server\\share.\\a\u{202e}b",
                r"\\\\?\\UNC\\server\\share.\\a\\u{202e}b",
            ),
            (
                "\\\\?\\UNC\\server\\share\\a\u{202e}b",
                r"\\?\UNC\server\share\a\u{202e}b",
                r"\\\\server\\share\\a\u{202e}b",
                r"\\\\server\\share\\a\\u{202e}b",
            ),
        ];
        for (control, separated, expected_control, expected_separated) in cases {
            let display =
                |path| super::escape_terminal_text(&display_root_path(std::path::Path::new(path)));
            assert_eq!(display(control), expected_control);
            assert_eq!(display(separated), expected_separated);
            assert_ne!(display(control), display(separated));
        }
    }
}
