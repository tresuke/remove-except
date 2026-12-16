use super::error::InputError;
use anyhow::{Context, Result};
use std::io::Read;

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
    let input = bytes
        .strip_prefix(b"\xEF\xBB\xBF".as_slice())
        .unwrap_or(&bytes);

    let mut patterns = Vec::new();
    let mut lines = input.split(|byte| *byte == b'\n').peekable();
    let mut line_number = 0;
    while let Some(line) = lines.next() {
        line_number += 1;
        // Only a carriage return that forms CRLF is a terminator; a final unterminated line keeps it.
        let line = if lines.peek().is_some() {
            line.strip_suffix(b"\r").unwrap_or(line)
        } else {
            line
        };
        let pattern = std::str::from_utf8(line).map_err(|_| {
            InputError(format!(
                "Standard input line {line_number} is not valid UTF-8"
            ))
        })?;
        if pattern.contains('\0') {
            return Err(InputError(format!(
                "Standard input line {line_number} contains a NUL character; input must be UTF-8 text"
            ))
            .into());
        }
        if !pattern.is_empty() {
            patterns.push(pattern.to_owned());
        }
    }
    Ok(patterns)
}

#[cfg(test)]
mod tests {
    use super::super::error::InputError;
    use super::read_patterns;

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
    // Verify a carriage return is removed only as part of CRLF, not at the end of unterminated input.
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
}
