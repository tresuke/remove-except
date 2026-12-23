use super::args::Args;
use super::paths::escape_terminal_text;
use clap::CommandFactory;
use clap::builder::styling::{AnsiColor, Styles};
use std::io::{self, IsTerminal};
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;

const HELP_FALLBACK_WIDTH: usize = 80;
const HELP_MIN_WIDTH: usize = 40;
const HELP_ABOUT: &str = "Keep selected items and remove the rest under the processing root";
const HELP_FIRST_USE: &str =
    "First use --dry-run without --summary to review all kept items and deletion targets.";

pub(super) const HELP_STYLES: Styles = Styles::styled()
    .header(AnsiColor::Cyan.on_default().bold())
    .usage(AnsiColor::Cyan.on_default().bold())
    .literal(AnsiColor::Green.on_default().bold())
    .placeholder(AnsiColor::Yellow.on_default());

fn help_width(stdout_is_terminal: bool, terminal_width: Option<u16>) -> usize {
    if stdout_is_terminal {
        terminal_width
            .filter(|&width| width > 0)
            .map(usize::from)
            .unwrap_or(HELP_FALLBACK_WIDTH)
            .max(HELP_MIN_WIDTH)
    } else {
        HELP_FALLBACK_WIDTH
    }
}

pub(super) fn detected_help_width() -> usize {
    let stdout_is_terminal = io::stdout().is_terminal();
    let terminal_width = if stdout_is_terminal {
        console::Term::stdout()
            .size_checked()
            .map(|(_, width)| width)
    } else {
        None
    };
    help_width(stdout_is_terminal, terminal_width)
}

pub(super) fn invoked_binary_name() -> String {
    std::env::args_os()
        .next()
        .and_then(|argument| {
            Path::new(&argument)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| Args::command().get_name().to_owned())
}

fn wrap_help_text(text: &str, width: usize) -> String {
    let mut wrapped = String::new();
    for (paragraph_index, paragraph) in text.split("\n\n").enumerate() {
        if paragraph_index > 0 {
            wrapped.push_str("\n\n");
        }

        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty() && console::measure_text_width(&candidate) > width {
                wrapped.push_str(&line);
                wrapped.push('\n');
                line.clear();
                line.push_str(word);
            } else {
                line = candidate;
            }
        }
        wrapped.push_str(&line);
    }
    wrapped
}

pub(super) fn help_command(width: usize, bin_name: &str) -> clap::Command {
    let long_about = format!("{HELP_ABOUT}\n\n{HELP_FIRST_USE}");
    let name = escape_terminal_text(bin_name);
    let mut command = Args::command().bin_name(name.clone());
    command = command
        .term_width(width)
        .about(wrap_help_text(HELP_ABOUT, width))
        .long_about(wrap_help_text(&long_about, width))
        .after_help(wrap_help_text(HELP_FIRST_USE, width));
    if let Some(usage) = usage_override(&name, width) {
        command = command.override_usage(usage);
    }
    command
}

fn usage_override(name: &str, width: usize) -> Option<String> {
    let full_usage = format!("Usage: {name} [OPTIONS] [KEEP_PATTERN]...");
    if console::measure_text_width(&full_usage) <= width {
        return None;
    }

    let options_usage = format!("Usage: {name} [OPTIONS]");
    if console::measure_text_width(&options_usage) <= width {
        return Some(format!("{name} [OPTIONS]\n  [KEEP_PATTERN]..."));
    }

    let name_usage = format!("Usage: {name}");
    if console::measure_text_width(&name_usage) <= width {
        return Some(format!("{name}\n  [OPTIONS] [KEEP_PATTERN]..."));
    }

    let name_lines = wrap_usage_name(name, width.saturating_sub(2));
    Some(format!(
        "\n  {}\n  [OPTIONS] [KEEP_PATTERN]...",
        name_lines.join("\n  ")
    ))
}

fn wrap_usage_name(name: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut line_width = 0_usize;

    for grapheme in name.graphemes(true) {
        let grapheme_width = console::measure_text_width(grapheme);
        if !line.is_empty() && line_width.saturating_add(grapheme_width) > width {
            lines.push(std::mem::take(&mut line));
            line_width = 0;
        }
        line.push_str(grapheme);
        line_width += grapheme_width;
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

pub(super) fn long_help_details() -> clap::builder::StyledStr {
    let heading = HELP_STYLES.get_header();
    let warning = HELP_STYLES.get_placeholder();
    format!(
        "{heading}Keep conditions:{heading:#}\n\
  At least one pattern, modification-time bound, or file-size bound \
  is required. Patterns use OR; each active time or size range uses \
  AND with the other conditions. Kept items include direct matches \
  and their required ancestors.\n\n\
  With a time or size filter, only regular files directly match; \
  links and empty directories may be deleted.\n\
  {warning}WARNING:{warning:#} If nothing directly matches, everything under \
  the processing root becomes a deletion target.\n\n\
  The normalized processing root and scanned entry paths must be \
  representable as Unicode. Otherwise, nothing is printed to stdout \
  or deleted (exit code 1), even with --force.\n\n\
{heading}Safety guards:{heading:#}\n\
  Both guards may be used together. --force cannot bypass either. \
  A violation in a normal or force run is reported on stderr and \
  exits 3 before human preview, viewing, confirmation, or deletion. \
  JSON still emits the pre-deletion plan and guard information. \
  A dry-run violation does not itself change the exit code: \
  display or viewer completion exits 0, cancellation exits 3, and \
  viewer startup or terminal errors exit 1. Dry-run never deletes.\n\n\
{heading}Plan verification:{heading:#}\n\
  --verify-plan FILE requires --dry-run and may be specified once. \
  It reads a schema 2 JSON plan (maximum 16 MiB), rejects duplicate \
  keys at every depth, and compares it with a plan rebuilt from the \
  current arguments. The saved plan never supplies keep conditions \
  or deletion paths. Compared fields include root, selection, direct \
  match count, and plan items; pattern order and duplicates are \
  ignored, and guard settings are not compared. Results go to stderr; \
  stdout remains the ordinary plan, including JSON schema 2. A match \
  exits 0, differences or viewer cancellation exit 3, invalid plan \
  input exits 2, and output or terminal errors exit 1. Comparison is \
  not a filesystem snapshot or object-identity guarantee. Do not \
  redirect stdout to the same file passed to --verify-plan.\n\n\
  Status notifications follow successful display, safety-guard \
  rejection, and viewer cancellation. A notification write failure \
  exits 1; before deletion it prevents confirmation and deletion. A \
  completion-message failure after deletion cannot undo completed work.\n\n\
{heading}Output details:{heading:#}\n  - Tree: directories are blue, symlinks cyan, and kept parent \
    directories in the delete tree green when color is enabled. \
    Without color, directories end with /, symlinks with @, and \
    kept parents with +.\n  - Flat: ItemType identifies each entry. Without color, directories \
    end with / and symlinks with @. Flat has no kept-parent marker.\n  - Status: NO REMOVALS (green) means no deletion operations; \
    otherwise PREVIEW ONLY (cyan) means dry-run, CONFIRM TO DELETE \
    (yellow) means confirmation is required, and FORCE DELETE (red) \
    means --force. Color is automatic when the terminal supports it.\n\n\
{heading}Viewer and confirmation:{heading:#}\n  - Up/Down scroll; PageUp/PageDown page; Home/End move to the \
    beginning/end; Tab/Shift+Tab switch sections. Long paths wrap \
    without truncation.\n  - c finishes viewing; q/Esc/Ctrl+C cancel (code 3). Enter and y \
    never approve deletion in the viewer.\n  - Pending viewer input is discarded before a separate whole-line \
    terminal confirmation. Only newline-terminated y/yes confirms \
    (case-insensitive, surrounding whitespace ignored); anything \
    else, including EOF, cancels.\n  - Auto explains unavailable-terminal fallback on stderr; always \
    fails with code 1. Terminal errors after startup stop without \
    deletion. Human final confirmation repeats the processing root, \
    counts, and applicable warnings on stderr.\n\n\
{heading}Example:{heading:#}\n\
  remove-except --dry-run keep.txt\n\
  Review all kept items and deletion targets before deleting.\n\n\
{heading}Exit codes:{heading:#}\n\
  0  Plan shown or deletion completed.\n\
  1  Runtime error, including viewer errors.\n\
  2  Invalid arguments, input, root, patterns, times, or sizes.\n\
  3  Viewing cancelled, confirmation declined or unavailable, or \
     normal/force deletion rejected by a safety guard.\n\
  For a dry-run guard violation, successful display or viewer \
  completion exits 0, cancellation exits 3, and viewer errors exit 1."
    )
    .into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_and_usage_escape_invoked_name_once_with_and_without_color() {
        let name = "tool\n\u{1b}--\u{202e}\\name";
        let expected = r"tool\n\u{1b}--\u{202e}\\name";
        for color in [clap::ColorChoice::Never, clap::ColorChoice::Always] {
            for arguments in [
                vec!["tool", "-h"],
                vec!["tool", "--help"],
                vec!["tool", r"--\u{202e}"],
                vec!["tool", "--bad\n\u{1b}\u{202e}"],
            ] {
                let error = super::help_command(120, name)
                    .color(color)
                    .try_get_matches_from(arguments.clone())
                    .unwrap_err();
                let error = super::super::error::sanitize_clap_error(error);
                let styled = error.render();
                let rendered = if color == clap::ColorChoice::Always {
                    styled.ansi().to_string()
                } else {
                    styled.to_string()
                };
                let plain = console::strip_ansi_codes(&rendered);
                assert!(plain.contains(expected), "{plain:?}");
                assert!(!plain.contains('\u{202e}'), "{plain:?}");
                assert!(!plain.contains("tool\n"), "{plain:?}");
                let is_help = matches!(arguments[1], "-h" | "--help");
                assert_eq!(error.exit_code(), if is_help { 0 } else { 2 });
                assert_eq!(error.use_stderr(), !is_help);
                if color == clap::ColorChoice::Always {
                    assert!(rendered.contains('\u{1b}'));
                } else {
                    assert!(!rendered.contains('\u{1b}'));
                }
            }
        }
    }

    #[test]
    fn help_styles_can_be_forced_for_tty_rendering() {
        let package_name = env!("CARGO_PKG_NAME");
        let mut command = super::help_command(80, package_name).color(clap::ColorChoice::Always);
        let help = command.render_long_help().ansi().to_string();
        let heading = super::HELP_STYLES.get_header();
        let warning = super::HELP_STYLES.get_placeholder();
        assert!(help.contains(&format!("{heading}Keep conditions:{heading:#}")));
        assert!(help.contains(&format!("{heading}Exit codes:{heading:#}")));
        assert!(help.contains(&format!("{warning}WARNING:{warning:#}")));
        assert!(help.contains("--dry-run"));
        let short = super::help_command(80, package_name)
            .color(clap::ColorChoice::Always)
            .render_help()
            .ansi()
            .to_string();
        assert!(short.contains(&format!("{heading}Arguments:{heading:#}")));
        assert!(short.contains(&format!("{warning}[KEEP_PATTERN]...{warning:#}")));
        let plain = super::help_command(80, package_name)
            .color(clap::ColorChoice::Never)
            .render_long_help()
            .to_string();
        assert!(!plain.contains('\u{1b}'));
        assert!(plain.contains("WARNING:"));
    }

    #[test]
    fn help_width_uses_terminal_columns_with_a_fallback_and_minimum() {
        assert_eq!(super::help_width(true, Some(0)), 80);
        assert_eq!(super::help_width(true, Some(20)), 40);
        assert_eq!(super::help_width(true, Some(40)), 40);
        assert_eq!(super::help_width(true, Some(79)), 79);
        assert_eq!(super::help_width(true, Some(80)), 80);
        assert_eq!(super::help_width(true, Some(120)), 120);
        assert_eq!(super::help_width(true, None), 80);
        assert_eq!(super::help_width(false, Some(40)), 80);
        assert_eq!(super::help_width(false, None), 80);
    }

    #[test]
    fn help_usage_respects_width_with_a_windows_binary_name() {
        for width in 47..=53 {
            for rendered in [
                super::help_command(width, "remove-except.exe")
                    .color(clap::ColorChoice::Never)
                    .render_help()
                    .to_string(),
                super::help_command(width, "remove-except.exe")
                    .color(clap::ColorChoice::Never)
                    .render_long_help()
                    .to_string(),
            ] {
                assert!(rendered.contains("Usage: remove-except.exe"));
                let help = console::strip_ansi_codes(&rendered);
                for line in help.lines() {
                    let display_width = console::measure_text_width(line);
                    assert!(
                        display_width <= width,
                        "width {width}, display width {display_width}: {line}"
                    );
                }
            }
        }
    }

    #[test]
    fn help_usage_wraps_long_binary_names_within_the_width() {
        let names = [
            "abcdefghijklmnopqrstuvwx",
            "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwx",
        ];
        for name in names {
            for width in 40..=53 {
                for rendered in [
                    super::help_command(width, name)
                        .color(clap::ColorChoice::Never)
                        .render_help()
                        .to_string(),
                    super::help_command(width, name)
                        .color(clap::ColorChoice::Never)
                        .render_long_help()
                        .to_string(),
                ] {
                    let help = console::strip_ansi_codes(&rendered);
                    assert!(help.contains("Usage:"), "{help}");
                    for line in help.lines() {
                        let display_width = console::measure_text_width(line);
                        assert!(
                            display_width <= width,
                            "name {name:?}, width {width}, display width {display_width}: {line}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn usage_name_wrapping_preserves_graphemes_and_characters() {
        let name = format!("{}e\u{301}{}", "a".repeat(38), "b".repeat(20));
        let lines = super::wrap_usage_name(&name, 38);
        assert_eq!(lines.concat(), name);
        assert!(lines[0].ends_with(&"a".repeat(38)));
        assert!(lines[1].starts_with("e\u{301}"));
        assert!(
            lines
                .iter()
                .all(|line| console::measure_text_width(line) <= 38)
        );
    }

    #[test]
    fn long_help_is_readable_at_representative_widths() {
        for width in [40, 80, 120] {
            let rendered = super::help_command(width, env!("CARGO_PKG_NAME"))
                .color(clap::ColorChoice::Never)
                .render_long_help()
                .to_string();
            let help = console::strip_ansi_codes(&rendered);
            for line in help.lines() {
                let display_width = console::measure_text_width(line);
                assert!(
                    display_width <= width,
                    "width {width}, display width {display_width}: {line}"
                );
            }
        }
    }

    #[test]
    fn short_help_is_readable_at_representative_widths() {
        for width in [40, 80, 120] {
            let rendered = super::help_command(width, env!("CARGO_PKG_NAME"))
                .color(clap::ColorChoice::Never)
                .render_help()
                .to_string();
            assert!(!rendered.contains('\u{1b}'));
            let help = console::strip_ansi_codes(&rendered);
            for line in help.lines() {
                let display_width = console::measure_text_width(line);
                assert!(
                    display_width <= width,
                    "width {width}, display width {display_width}: {line}"
                );
            }
        }
    }

    #[test]
    fn help_reflows_soft_line_breaks_at_wider_widths() {
        let short_help = |width| {
            super::help_command(width, env!("CARGO_PKG_NAME"))
                .color(clap::ColorChoice::Never)
                .render_help()
                .to_string()
        };
        let long_help = |width| {
            super::help_command(width, env!("CARGO_PKG_NAME"))
                .color(clap::ColorChoice::Never)
                .render_long_help()
                .to_string()
        };
        let section_line_count = |text: &str, start: &str, end: &str| {
            let section = text.split_once(start).unwrap().1.split_once(end).unwrap().0;
            section.lines().count()
        };

        let short_80 = short_help(80);
        let short_120 = short_help(120);
        assert!(
            section_line_count(&short_120, "Arguments:", "Options:")
                < section_line_count(&short_80, "Arguments:", "Options:")
        );

        let long_80 = long_help(80);
        let long_120 = long_help(120);
        assert!(
            section_line_count(&long_120, "--patterns-from-stdin", "--modified-since")
                < section_line_count(&long_80, "--patterns-from-stdin", "--modified-since")
        );
    }
}
