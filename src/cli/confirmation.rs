use super::display::write_selection_bounds;
use super::paths::{display_root_path, escape_control_characters};
use super::selection::Selection;
use anyhow::{Context, Result};
use remove_except::RemovalPlan;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};

pub(super) fn confirmation_prompt(has_summaries: bool) -> &'static str {
    if has_summaries {
        "Delete the plan? Summary sections do not list item paths."
    } else {
        "Are you sure you want to delete the above items?"
    }
}

#[cfg(test)]
fn write_confirmation_recap(
    output: &mut impl Write,
    plan: &RemovalPlan,
    has_summaries: bool,
    colors_enabled: bool,
) -> io::Result<()> {
    write_confirmation_recap_with_selection(output, plan, has_summaries, colors_enabled, None)
}

pub(super) fn write_confirmation_recap_with_selection(
    output: &mut impl Write,
    plan: &RemovalPlan,
    has_summaries: bool,
    colors_enabled: bool,
    selection: Option<&Selection>,
) -> io::Result<()> {
    let style = console::Style::new()
        .for_stderr()
        .force_styling(colors_enabled);
    let bold = style.clone().bold();
    writeln!(
        output,
        "{}",
        bold.clone().yellow().apply_to("Review before deletion:")
    )?;
    writeln!(
        output,
        "  {} {}",
        bold.apply_to("Root:"),
        escape_control_characters(&display_root_path(plan.root()))
    )?;
    write_selection_bounds(output, selection)?;
    writeln!(
        output,
        "  {} {} items (including required ancestors); {} direct matches",
        bold.clone().green().apply_to("KEEP:"),
        plan.keep_items().len(),
        plan.direct_match_count()
    )?;
    writeln!(
        output,
        "  {} {} items; {} top-level deletion operations",
        bold.clone().red().apply_to("DELETE:"),
        plan.delete_items().len(),
        plan.delete_roots().len()
    )?;
    if plan.direct_match_count() == 0 {
        writeln!(
            output,
            "{} {}",
            bold.clone().yellow().apply_to("WARNING:"),
            style
                .clone()
                .yellow()
                .apply_to("No keep matches. Everything under the root is a deletion target.")
        )?;
    }
    if has_summaries {
        writeln!(
            output,
            "{} {}",
            bold.yellow().apply_to("Summary sections omit paths."),
            style
                .yellow()
                .apply_to("Run --dry-run without --summary to review every item before deleting.")
        )?;
    }
    output.flush()
}

pub(super) fn confirm_deletion(has_summaries: bool) -> Result<bool> {
    let prompt = confirmation_prompt(has_summaries);
    write_prompt(prompt)?;
    read_confirmation(io::stdin().lock()).context("Failed to read confirmation")
}

fn write_prompt(prompt: &str) -> io::Result<()> {
    let mut prompt_output = io::stderr().lock();
    write!(prompt_output, "{prompt} [y/N] ")?;
    prompt_output.flush()
}

/// Reads one full answer line, so a partial `y` keypress never confirms on its own.
///
/// Input that is not valid UTF-8, such as a non-UTF-8 console code page, is decoded
/// lossily; an unterminated answer at EOF and anything other than `y` or `yes` decline.
pub(super) fn read_confirmation(mut input: impl BufRead) -> io::Result<bool> {
    let mut answer = Vec::new();
    input.read_until(b'\n', &mut answer)?;
    Ok(answer.last() == Some(&b'\n') && is_affirmative(&String::from_utf8_lossy(&answer)))
}

fn is_affirmative(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Asks for confirmation on the controlling terminal instead of standard input.
///
/// Returns `Ok(None)` when no terminal can be opened, so the caller can stop without
/// deleting anything. Failures after the terminal is open are returned as errors.
pub(super) fn confirm_on_terminal(prompt: &str) -> Result<Option<bool>> {
    #[cfg(windows)]
    const TERMINAL_INPUT: &str = "CONIN$";
    #[cfg(not(windows))]
    const TERMINAL_INPUT: &str = "/dev/tty";

    let Ok(terminal) = fs::OpenOptions::new().read(true).open(TERMINAL_INPUT) else {
        return Ok(None);
    };
    write_prompt(prompt)?;
    let confirmed = read_confirmation(BufReader::new(terminal))
        .context("Failed to read confirmation from the terminal")?;
    Ok(Some(confirmed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::prelude::*;
    use remove_except::build_plan;

    #[test]
    // Verify only a newline-terminated `y` or `yes` line confirms.
    fn read_confirmation_requires_a_full_affirmative_line() {
        for answer in ["y\n", "YES\r\n", " yes \n"] {
            assert!(read_confirmation(answer.as_bytes()).unwrap(), "{answer:?}");
        }
        for answer in [
            "",
            "y",
            "yes",
            "n\n",
            "maybe\n",
            "yes please\n",
            "ye\n",
            "y es\n",
            "y\r",
        ] {
            assert!(!read_confirmation(answer.as_bytes()).unwrap(), "{answer:?}");
        }
        assert!(!read_confirmation(b"\xff\xfe\n".as_slice()).unwrap());
        assert!(!read_confirmation("n\ny\n".as_bytes()).unwrap());
    }

    #[test]
    fn confirmation_recap_styles_labels_and_warnings_without_changing_text() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        for pattern in ["keep.txt", "missing"] {
            let plan = build_plan(temp.path(), &[pattern.to_owned()]).unwrap();
            for summaries in [false, true] {
                let mut plain = Vec::new();
                let mut colored = Vec::new();
                super::write_confirmation_recap(&mut plain, &plan, summaries, false).unwrap();
                super::write_confirmation_recap(&mut colored, &plan, summaries, true).unwrap();
                let plain = String::from_utf8(plain).unwrap();
                let colored = String::from_utf8(colored).unwrap();
                assert!(!plain.contains('\x1b'));
                assert_eq!(console::strip_ansi_codes(&colored), plain);
                for (color, text) in [
                    (33, "Review before deletion:"),
                    (32, "KEEP:"),
                    (31, "DELETE:"),
                ] {
                    assert!(colored.contains(&format!("\x1b[{color}m\x1b[1m{text}\x1b[0m")));
                }
                assert!(colored.contains("\x1b[1mRoot:\x1b[0m "));
                assert!(colored.contains(&format!(
                    "Root:\x1b[0m {}\n",
                    super::escape_control_characters(&super::display_root_path(plan.root()))
                )));
                if pattern == "missing" {
                    assert!(colored.contains("\x1b[33m\x1b[1mWARNING:\x1b[0m"));
                }
                if summaries {
                    assert!(colored.contains("\x1b[33m\x1b[1mSummary sections omit paths.\x1b[0m"));
                }
            }
        }
    }
}
