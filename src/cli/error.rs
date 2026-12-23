use std::fmt;

use anyhow::Error;
use clap::error::ContextValue;

use super::paths::{escape_formatted_diagnostic, escape_terminal_text, truncate_input_diagnostic};

/// Invalid command-line input detected by the CLI rather than the library.
#[derive(Debug)]
pub(super) struct InputError(pub(super) String);

impl fmt::Display for InputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for InputError {}

#[derive(Debug)]
struct FilePatternDiagnostic {
    message: String,
    cause: Option<String>,
}

impl fmt::Display for FilePatternDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

pub(super) fn limit_file_pattern_error(
    error: Error,
    patterns: &[String],
    file_range: std::ops::Range<usize>,
) -> Error {
    let Some(validation) = error.downcast_ref::<remove_except::ValidationError>() else {
        return error;
    };
    let message = validation.to_string();
    let Some((prefix, pattern)) = [
        "Parent directory traversal is not allowed in pattern: ",
        "Invalid glob pattern: ",
        "Drive-relative patterns are not supported: ",
        "Absolute pattern is outside the processing root: ",
    ]
    .into_iter()
    .find_map(|prefix| {
        message
            .strip_prefix(prefix)
            .map(|pattern| (prefix, pattern))
    }) else {
        return error;
    };
    let Some(index) = patterns.iter().position(|candidate| candidate == pattern) else {
        return error;
    };
    let limited = truncate_input_diagnostic(pattern);
    if !file_range.contains(&index) || limited == pattern {
        return error;
    }
    let cause = error
        .downcast_ref::<globset::Error>()
        .map(|glob| truncate_input_diagnostic(&glob.kind().to_string()));
    error.context(FilePatternDiagnostic {
        message: format!("{prefix}{limited}"),
        cause,
    })
}

pub(super) fn sanitize_clap_error(mut error: clap::Error) -> clap::Error {
    let contexts: Vec<_> = error
        .context()
        .map(|(kind, value)| (kind, value.clone()))
        .collect();
    let mut input_values: Vec<_> = contexts
        .iter()
        .filter(|(kind, _)| {
            matches!(
                kind,
                clap::error::ContextKind::InvalidArg
                    | clap::error::ContextKind::InvalidSubcommand
                    | clap::error::ContextKind::InvalidValue
            )
        })
        .flat_map(|(_, value)| match value {
            ContextValue::String(text) => vec![text.clone()],
            ContextValue::Strings(texts) => texts.clone(),
            _ => Vec::new(),
        })
        .filter(|value| !value.is_empty())
        .collect();
    input_values.sort_by_key(|value| std::cmp::Reverse(value.len()));

    for (kind, value) in contexts {
        // Usage comes from the command, whose invoked name is already escaped.
        if kind == clap::error::ContextKind::Usage {
            continue;
        }
        let safe_value = match value {
            ContextValue::String(text) => ContextValue::String(escape_terminal_text(&text)),
            ContextValue::Strings(texts) => ContextValue::Strings(
                texts
                    .into_iter()
                    .map(|text| escape_terminal_text(&text))
                    .collect(),
            ),
            ContextValue::StyledStr(text) => {
                ContextValue::StyledStr(sanitize_styled_text(text, &input_values))
            }
            ContextValue::StyledStrs(texts) => ContextValue::StyledStrs(
                texts
                    .into_iter()
                    .map(|text| sanitize_styled_text(text, &input_values))
                    .collect(),
            ),
            _ => value,
        };
        error.insert(kind, safe_value);
    }
    error
}

fn sanitize_styled_text(
    text: clap::builder::StyledStr,
    input_values: &[String],
) -> clap::builder::StyledStr {
    let mut formatted = text.ansi().to_string();
    for input in input_values {
        formatted = formatted.replace(input, &escape_terminal_text(input));
    }
    clap::builder::StyledStr::from(formatted)
}

pub(super) fn format_anyhow_diagnostic(error: &Error) -> String {
    if let Some(diagnostic) = error.downcast_ref::<FilePatternDiagnostic>() {
        let mut formatted = escape_terminal_text(&diagnostic.message);
        if let Some(cause) = &diagnostic.cause {
            formatted.push_str("\n\nCaused by:\n    ");
            formatted.push_str(&escape_terminal_text(cause));
        }
        return formatted;
    }
    let mut causes = error.chain();
    let message = causes.next().expect("anyhow errors always have a message");
    let mut formatted = escape_terminal_text(&message.to_string());
    let causes: Vec<_> = causes.map(ToString::to_string).collect();
    if !causes.is_empty() {
        formatted.push_str("\n\nCaused by:\n");
        let multiple = causes.len() > 1;
        for (index, cause) in causes.iter().enumerate() {
            if index > 0 {
                formatted.push('\n');
            }
            if multiple {
                formatted.push_str(&format!("{index:>5}: "));
            } else {
                formatted.push_str("    ");
            }
            formatted.push_str(&escape_terminal_text(cause));
        }
    }

    if error.backtrace().status() == std::backtrace::BacktraceStatus::Captured {
        let backtrace = error.backtrace().to_string();
        let mut backtrace = escape_formatted_diagnostic(backtrace.trim_end());
        formatted.push_str("\n\n");
        if backtrace.starts_with("stack backtrace:") {
            backtrace.replace_range(..1, "S");
            formatted.push_str(&backtrace);
        } else {
            formatted.push_str("Stack backtrace:\n");
            formatted.push_str(&backtrace);
        }
    }
    formatted
}

#[cfg(test)]
mod tests {
    use super::format_anyhow_diagnostic;

    #[test]
    fn formats_error_chain_without_raw_input_controls() {
        let error = anyhow::anyhow!("first\nsecond\u{202e}")
            .context("inner context")
            .context("outer context");

        let diagnostic = format_anyhow_diagnostic(&error);

        assert!(diagnostic.contains("outer context"));
        assert!(diagnostic.contains("inner context"));
        assert!(
            diagnostic.starts_with(
                "outer context\n\nCaused by:\n    0: inner context\n    1: first\\nsecond\\u{202e}"
            ),
            "{diagnostic:?}"
        );
        assert!(!diagnostic.contains('\u{202e}'));
        assert!(diagnostic.contains("Caused by:"));
        if error.backtrace().status() == std::backtrace::BacktraceStatus::Captured {
            assert!(diagnostic.contains("Stack backtrace:"));
        }
    }

    #[test]
    fn formats_a_single_cause_without_a_numbered_prefix() {
        let error = anyhow::anyhow!("source error").context("top-level error");

        let diagnostic = format_anyhow_diagnostic(&error);

        assert!(diagnostic.starts_with("top-level error\n\nCaused by:\n    source error"));
    }

    #[test]
    fn sanitizes_clap_string_contexts_without_changing_error_kind() {
        let mut raw = clap::Error::raw(clap::error::ErrorKind::ValueValidation, "invalid value");
        raw.insert(
            clap::error::ContextKind::InvalidValue,
            super::ContextValue::String("bad\n\u{202e}".to_owned()),
        );
        let styled = clap::builder::StyledStr::from("\u{1b}[31mUsage\u{1b}[0m");
        raw.insert(
            clap::error::ContextKind::Usage,
            super::ContextValue::StyledStr(styled.clone()),
        );
        let invalid_subcommand = "bad\n\u{202e}\\name";
        raw.insert(
            clap::error::ContextKind::InvalidSubcommand,
            super::ContextValue::String(invalid_subcommand.to_owned()),
        );
        let styled_suggestion =
            clap::builder::StyledStr::from(format!("\u{1b}[31m{invalid_subcommand}\u{1b}[0m"));
        raw.insert(
            clap::error::ContextKind::Suggested,
            super::ContextValue::StyledStrs(vec![styled_suggestion]),
        );
        let safe = super::sanitize_clap_error(raw);

        assert_eq!(safe.kind(), clap::error::ErrorKind::ValueValidation);
        assert_eq!(safe.exit_code(), 2);
        let value = safe
            .context()
            .find_map(|(kind, value)| {
                (kind == clap::error::ContextKind::InvalidValue).then_some(value)
            })
            .unwrap();
        let super::ContextValue::String(text) = value else {
            panic!("invalid value context should remain a string");
        };
        assert_eq!(text, r"bad\n\u{202e}");
        let usage = safe
            .context()
            .find_map(|(kind, value)| (kind == clap::error::ContextKind::Usage).then_some(value))
            .unwrap();
        assert_eq!(usage, &super::ContextValue::StyledStr(styled));

        let super::ContextValue::StyledStrs(suggestions) = safe
            .context()
            .find_map(|(kind, value)| {
                (kind == clap::error::ContextKind::Suggested).then_some(value)
            })
            .unwrap()
        else {
            panic!("suggested context should remain styled strings");
        };
        assert!(suggestions[0].ansi().to_string().contains("\u{1b}[31m"));
        assert_eq!(
            suggestions[0].to_string(),
            super::escape_terminal_text(invalid_subcommand)
        );
    }
}
