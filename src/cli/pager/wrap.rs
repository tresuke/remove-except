use std::io;

use console::{AnsiCodeIterator, measure_text_width};
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn wrap_line(text: &str, width: usize) -> io::Result<Vec<String>> {
    let mut plain = String::new();
    let mut offsets = Vec::new();
    let mut original_offset = 0;
    // Map visible text boundaries back to the source so wrapping preserves ANSI styling.
    for (part, ansi) in AnsiCodeIterator::new(text) {
        if !ansi {
            for (index, character) in part.char_indices() {
                offsets.push((
                    plain.len() + index + character.len_utf8(),
                    original_offset + index + character.len_utf8(),
                ));
            }
            plain.push_str(part);
        }
        original_offset += part.len();
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut visible = String::new();
    let mut style = String::new();
    let mut original_start = 0;
    let mut ends = offsets.into_iter().peekable();
    for (start, cluster) in plain.grapheme_indices(true) {
        if measure_text_width(cluster) > width {
            return Err(io::Error::other(
                "A grapheme cluster is wider than the available viewer row",
            ));
        }
        let previous_length = visible.len();
        visible.push_str(cluster);
        if measure_text_width(&visible) > width {
            if !style.is_empty() {
                line.push_str("\x1b[0m");
            }
            lines.push(line);
            line = style.clone();
            visible.drain(..previous_length);
        }
        let end = start + cluster.len();
        while ends.peek().is_some_and(|(plain_end, _)| *plain_end < end) {
            ends.next();
        }
        let (_, original_end) = ends
            .next()
            .ok_or_else(|| io::Error::other("Invalid viewer text offset"))?;
        append_styled(&mut line, &mut style, &text[original_start..original_end]);
        original_start = original_end;
    }
    append_styled(&mut line, &mut style, &text[original_start..]);
    if !style.is_empty() {
        line.push_str("\x1b[0m");
    }
    lines.push(line);
    Ok(lines)
}

fn append_styled(line: &mut String, style: &mut String, text: &str) {
    for (part, ansi) in AnsiCodeIterator::new(text) {
        line.push_str(part);
        if ansi {
            if part == "\x1b[0m" || part == "\x1b[m" {
                style.clear();
            } else {
                style.push_str(part);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_without_losing_wide_or_combining_characters() {
        for text in ["abcdefghi", "日本語の長い名前", "e\u{301}e\u{301}e\u{301}"] {
            let lines = wrap_line(text, 4).unwrap();
            assert_eq!(lines.concat(), text);
            assert!(lines.iter().all(|line| measure_text_width(line) <= 4));
        }
        assert_eq!(wrap_line("abcd", 4).unwrap(), ["abcd"]);
        assert_eq!(wrap_line("abcde", 4).unwrap(), ["abcd", "e"]);
    }

    #[test]
    fn wrapped_colors_are_independently_reset() {
        let lines = wrap_line("\x1b[34mabcdef\x1b[0m", 3).unwrap();
        assert_eq!(lines, ["\x1b[34mabc\x1b[0m", "\x1b[34mdef\x1b[0m"]);
    }

    #[test]
    fn keycap_wrapping_respects_the_complete_line_width() {
        let text = format!("{}-end.txt", "1\u{fe0f}\u{20e3}".repeat(30));
        let lines = wrap_line(&text, 39).unwrap();
        assert_eq!(lines.concat(), text);
        assert!(lines.iter().all(|line| measure_text_width(line) <= 39));
    }

    #[test]
    fn wrapping_preserves_grapheme_boundaries_even_across_ansi() {
        for text in [
            "1\u{fe0f}\u{20e3}".repeat(9),
            "\u{1f469}\u{200d}\u{1f4bb}".repeat(9),
            "\u{1f1ef}\u{1f1f5}".repeat(9),
            "\u{1f44d}\u{1f3fd}".repeat(9),
            "e\u{301}日本abc".repeat(9),
            "\u{301}e\u{301}".to_owned(),
            "1\x1b[34m\u{fe0f}\u{20e3}\x1b[0m".repeat(9),
            String::new(),
        ] {
            let plain = console::strip_ansi_codes(&text);
            let mut boundaries: Vec<_> = plain.grapheme_indices(true).map(|(i, _)| i).collect();
            boundaries.push(plain.len());
            for width in [2, 3, 4, 7, 39] {
                let lines = wrap_line(&text, width).unwrap();
                let mut joined = String::new();
                for line in lines {
                    let visible = console::strip_ansi_codes(&line);
                    assert!(measure_text_width(&visible) <= width, "{line:?}");
                    joined.push_str(&visible);
                    assert!(boundaries.contains(&joined.len()), "{text:?}, {joined:?}");
                }
                assert_eq!(joined, plain);
            }
        }
    }
}
