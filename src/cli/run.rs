use std::io::{self, IsTerminal, Write};
use std::path::Path;

use anyhow::{Context, Result};
use remove_except::{PlanOptions, PlannedItem, RemovalPlan, build_plan_with_options};

use super::args::{Args, Layout, OutputFormat, PagerMode, SummarySection};
use super::confirmation::{
    confirm_deletion, confirm_on_terminal, confirmation_prompt,
    write_confirmation_recap_with_selection,
};
use super::deletion;
use super::display::{self, PlanRenderOptions};
use super::input::{self, read_patterns};
use super::json;
use super::pager;
use super::paths::{display_root_path, escape_terminal_text, resolve_root};
use super::plan_verify;
use super::safety::{self, SafetyGuardViolation};
use super::selection;
use super::{FallibleStderr, FallibleStdout};

/// Result of a run that did not fail.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    /// The plan was shown, or deletion completed.
    Completed,
    /// Nothing was deleted: a safety guard rejected the plan, viewing was cancelled,
    /// or confirmation was declined or unavailable.
    NotExecuted,
}

pub(super) fn run(args: Args) -> Result<Outcome> {
    if args.format == OutputFormat::Json {
        let mut output = FallibleStdout::default();
        return run_with_plan_builder(args, build_plan_with_options, &mut output);
    }

    let mut output = FallibleStdout::default();
    let mut completion_output = io::stdout();
    run_with_plan_builder_and_remover_and_file_report(
        args,
        build_plan_with_options,
        &mut output,
        |files, plan| {
            let mut stderr = FallibleStderr::default();
            input::write_pattern_file_report(&mut stderr, files, plan)
        },
        |summary| writeln!(FallibleStderr::default(), "{summary}"),
        deletion::remove_item,
        Some(&mut completion_output),
    )
}

fn run_with_plan_builder(
    args: Args,
    build_plan: impl FnOnce(&Path, &[String], &PlanOptions) -> Result<RemovalPlan>,
    output: &mut impl Write,
) -> Result<Outcome> {
    run_with_plan_builder_and_remover(
        args,
        build_plan,
        output,
        |summary| writeln!(FallibleStderr::default(), "{summary}"),
        deletion::remove_item,
    )
}

fn run_with_plan_builder_and_remover(
    args: Args,
    build_plan: impl FnOnce(&Path, &[String], &PlanOptions) -> Result<RemovalPlan>,
    output: &mut impl Write,
    report_deletion: impl FnMut(&str) -> io::Result<()>,
    remove: impl FnMut(&PlannedItem) -> io::Result<()>,
) -> Result<Outcome> {
    run_with_plan_builder_and_remover_and_file_report(
        args,
        build_plan,
        output,
        |files, plan| {
            let mut stderr = FallibleStderr::default();
            input::write_pattern_file_report(&mut stderr, files, plan)
        },
        report_deletion,
        remove,
        None,
    )
}

fn run_with_plan_builder_and_remover_and_file_report(
    args: Args,
    build_plan: impl FnOnce(&Path, &[String], &PlanOptions) -> Result<RemovalPlan>,
    output: &mut impl Write,
    report_pattern_files: impl FnMut(&[input::PatternFileInfo], &RemovalPlan) -> io::Result<()>,
    report_deletion: impl FnMut(&str) -> io::Result<()>,
    remove: impl FnMut(&PlannedItem) -> io::Result<()>,
    completion_output: Option<&mut dyn Write>,
) -> Result<Outcome> {
    run_with_plan_builder_and_reports(
        args,
        build_plan,
        output,
        &mut FallibleStderr::default(),
        report_pattern_files,
        |file, plan| {
            let mut stderr = FallibleStderr::default();
            input::write_verify_plan_file_warning(&mut stderr, file, plan)
        },
        |report| {
            let mut stderr = FallibleStderr::default();
            stderr.write_all(report.as_bytes())?;
            stderr.flush()
        },
        write_run_notification,
        report_deletion,
        remove,
        completion_output,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_with_plan_builder_and_reports(
    args: Args,
    build_plan: impl FnOnce(&Path, &[String], &PlanOptions) -> Result<RemovalPlan>,
    output: &mut impl Write,
    diagnostics: &mut impl Write,
    mut report_pattern_files: impl FnMut(&[input::PatternFileInfo], &RemovalPlan) -> io::Result<()>,
    mut report_verify_plan_file: impl FnMut(
        Option<&input::VerifyPlanFileInfo>,
        &RemovalPlan,
    ) -> io::Result<()>,
    mut report_comparison: impl FnMut(&str) -> io::Result<()>,
    mut report_notification: impl FnMut(&mut dyn Write, bool, &str) -> io::Result<()>,
    report_deletion: impl FnMut(&str) -> io::Result<()>,
    remove: impl FnMut(&PlannedItem) -> io::Result<()>,
    completion_output: Option<&mut dyn Write>,
) -> Result<Outcome> {
    let json_output = args.format == OutputFormat::Json;
    let selection = selection::resolve(&args)?;
    let mut patterns = args.patterns.clone();
    let file_patterns_start = patterns.len();
    let mut pattern_files = Vec::new();
    let mut startup_directory = None;
    let resolved_root = if args.patterns_file.is_empty() && args.verify_plan.is_empty() {
        None
    } else {
        let current_dir = std::env::current_dir().context("Failed to get current directory")?;
        startup_directory = Some(current_dir.clone());
        let root = resolve_root(&current_dir, args.root.clone())?;
        Some(root)
    };
    if !args.patterns_file.is_empty() {
        let (file_patterns, files) = input::read_pattern_files(
            &args.patterns_file,
            startup_directory
                .as_deref()
                .expect("pattern files resolve the startup directory"),
        )?;
        patterns.extend(file_patterns);
        pattern_files = files;
    }
    let file_patterns_end = patterns.len();
    let verify_plan = if let Some(path) = args.verify_plan.first() {
        let (bytes, file) = input::read_verify_plan_file(
            path,
            startup_directory
                .as_deref()
                .expect("--verify-plan resolves the startup directory"),
        )?;
        let saved = plan_verify::parse_saved_plan(&bytes)?;
        Some((saved, file))
    } else {
        None
    };
    if args.patterns_from_stdin {
        let stdin = io::stdin();
        if stdin.is_terminal() {
            let end_of_input = if cfg!(windows) {
                "Ctrl+Z, then Enter"
            } else {
                "Ctrl+D"
            };
            write_diagnostic(
                diagnostics,
                &format!(
                    "Reading keep patterns from the terminal, one per line. Finish with {end_of_input}."
                ),
            )?;
        }
        patterns.extend(read_patterns(stdin.lock())?);
    }
    let root = match resolved_root {
        Some(root) => root,
        None => {
            let current_dir = std::env::current_dir().context("Failed to get current directory")?;
            resolve_root(&current_dir, args.root.clone())?
        }
    };
    let plan = build_plan(&root, &patterns, &selection.options).map_err(|error| {
        super::error::limit_file_pattern_error(
            error,
            &patterns,
            file_patterns_start..file_patterns_end,
        )
    })?;
    let comparison = verify_plan
        .as_ref()
        .map(|(saved, _)| plan_verify::compare(saved, &plan, &patterns, &selection))
        .transpose()?;
    let guard_settings = safety::GuardSettings {
        require_match: args.require_match,
        max_delete_items: args.max_delete_items.first().copied(),
    };
    let guard_violations = safety::evaluate(&plan, &guard_settings);
    // Serialize before printing anything so an unrepresentable path never yields partial JSON.
    let json_plan = if json_output {
        Some(json::json_plan_text(
            &plan,
            &patterns,
            &selection,
            guard_settings.into(),
            &guard_violations,
        )?)
    } else {
        None
    };

    if plan.direct_match_count() == 0 {
        let conditions = if selection.is_active() {
            "keep conditions"
        } else {
            "keep patterns"
        };
        write_diagnostic(
            diagnostics,
            &format!(
                "WARNING: No items matched the {conditions}. Everything under {} would be removed.",
                escape_terminal_text(&display_root_path(plan.root()))
            ),
        )?;
    }

    report_safety_guard_violations(diagnostics, &guard_violations)?;

    if !guard_violations.is_empty() && !args.dry_run {
        if let Some(json_plan) = json_plan.as_deref() {
            output.write_all(json_plan.as_bytes())?;
            output.flush()?;
        }
        write_pattern_file_activity(&mut report_pattern_files, &pattern_files, &plan)?;
        report_verify_plan_file(verify_plan.as_ref().map(|(_, file)| file), &plan)
            .context("Failed to write plan-file diagnostics")?;
        if let Some(comparison) = &comparison {
            report_comparison(&comparison.report)
                .context("Failed to write plan-comparison report")?;
        }
        report_run_notification(
            &mut report_notification,
            output,
            json_output,
            run_notification(&args, &plan, true),
        )?;
        write_diagnostic(
            diagnostics,
            "Deletion rejected by safety guards; nothing was removed.",
        )?;
        return Ok(Outcome::NotExecuted);
    }

    let (keep_summary, delete_summary) = match args.summary {
        Some(SummarySection::Keep) => (true, false),
        Some(SummarySection::Delete) => (false, true),
        Some(SummarySection::Both) => (true, true),
        None => (false, false),
    };
    let display_options = PlanRenderOptions {
        dry_run: args.dry_run,
        force: args.force,
        keep_summary,
        delete_summary,
        flat: args.layout == Some(Layout::Flat),
        sort_by_type: args.sort_by_type,
        colors_enabled: io::stdout().is_terminal() && console::colors_enabled(),
        selection: Some(&selection),
    };

    let mut viewed = false;
    let mut viewer_cancelled = false;
    if let Some(json_plan) = json_plan {
        output.write_all(json_plan.as_bytes())?;
        output.flush()?;
    } else if args.pager != PagerMode::Never && !args.force {
        let mut text = Vec::new();
        let sections = display::render_plan_with_selection(&mut text, &plan, &display_options)?;
        let document = pager::Document {
            text: String::from_utf8(text).context("Human plan is not valid UTF-8")?,
            sections,
            root: escape_terminal_text(&display_root_path(plan.root())),
            status: if plan.delete_roots().is_empty() {
                "NO REMOVALS"
            } else if args.dry_run {
                "PREVIEW ONLY"
            } else {
                "CONFIRM TO DELETE"
            },
            warning: plan.direct_match_count() == 0,
        };
        // Only a run that will read its confirmation from stdin keeps stdin away from
        // the viewer; dry runs and plans without removals never read an answer.
        let reads_confirmation_from_stdin =
            !args.dry_run && !plan.delete_roots().is_empty() && !args.patterns_from_stdin;
        let available = if reads_confirmation_from_stdin && !io::stdin().is_terminal() {
            Err(io::Error::other(
                "Standard input is redirected for confirmation",
            ))
        } else {
            pager::Viewer::prepare(&document)
        };
        match available {
            Ok(viewer) if args.pager == PagerMode::Always || viewer.needs_paging() => {
                viewed = true;
                if viewer
                    .show(&document)
                    .context("Failed to display the plan viewer")?
                    == pager::ViewerOutcome::Cancelled
                {
                    viewer_cancelled = true;
                }
            }
            Ok(_) => {
                output.write_all(document.text.as_bytes())?;
                output.flush()?;
            }
            Err(error) if args.pager == PagerMode::Auto => {
                write_diagnostic(
                    diagnostics,
                    &format!("Viewer unavailable: {error}. Using normal output."),
                )?;
                output.write_all(document.text.as_bytes())?;
                output.flush()?;
            }
            Err(error) => return Err(error).context("Cannot start the requested viewer"),
        }
    } else {
        display::print_plan(output, &plan, &display_options)?;
    }

    write_pattern_file_activity(&mut report_pattern_files, &pattern_files, &plan)?;
    report_verify_plan_file(verify_plan.as_ref().map(|(_, file)| file), &plan)
        .context("Failed to write plan-file diagnostics")?;
    if let Some(comparison) = &comparison {
        report_comparison(&comparison.report).context("Failed to write plan-comparison report")?;
    }
    if viewer_cancelled {
        report_run_notification(
            &mut report_notification,
            output,
            json_output,
            "Status: plan viewing cancelled; no deletion was performed.",
        )?;
        report_status(output, false, "Aborted.")?;
        return Ok(Outcome::NotExecuted);
    }

    if args.dry_run || plan.delete_roots().is_empty() {
        report_run_notification(
            &mut report_notification,
            output,
            json_output,
            "Status: plan displayed; no deletion was performed.",
        )?;
        if comparison.is_some_and(|comparison| !comparison.matches) {
            return Ok(Outcome::NotExecuted);
        }
        return Ok(Outcome::Completed);
    }

    report_run_notification(
        &mut report_notification,
        output,
        json_output,
        run_notification(&args, &plan, false),
    )?;

    if !args.force {
        let has_summaries = keep_summary || delete_summary;
        if !json_output {
            write_confirmation_recap_with_selection(
                &mut FallibleStderr::default(),
                &plan,
                has_summaries,
                io::stderr().is_terminal() && console::colors_enabled_stderr(),
                Some(&selection),
            )?;
        }
        let confirmed = if args.patterns_from_stdin || viewed {
            match confirm_on_terminal(confirmation_prompt(has_summaries))? {
                Some(confirmed) => confirmed,
                None => {
                    write_diagnostic(
                        diagnostics,
                        "No terminal is available to confirm deletion; nothing was removed. Use --dry-run to preview or --force to delete without confirmation.",
                    )?;
                    return Ok(Outcome::NotExecuted);
                }
            }
        } else {
            confirm_deletion(has_summaries)?
        };
        if !confirmed {
            report_status(output, json_output, "Aborted.")?;
            return Ok(Outcome::NotExecuted);
        }
    }

    deletion::execute(plan.delete_roots(), report_deletion, remove)?;

    match completion_output {
        Some(completion_output) => {
            report_status(completion_output, json_output, "Removal complete.")?
        }
        None => report_status(output, json_output, "Removal complete.")?,
    }
    Ok(Outcome::Completed)
}

fn write_pattern_file_activity(
    report: &mut impl FnMut(&[input::PatternFileInfo], &RemovalPlan) -> io::Result<()>,
    files: &[input::PatternFileInfo],
    plan: &RemovalPlan,
) -> Result<()> {
    report(files, plan).context("Failed to write pattern-file diagnostics")
}

fn run_notification(args: &Args, plan: &RemovalPlan, guard_rejected: bool) -> &'static str {
    if guard_rejected {
        "Status: deletion rejected by safety guards; nothing was removed."
    } else if args.force {
        "Status: force deletion is starting."
    } else if plan.delete_roots().is_empty() {
        "Status: plan displayed; no deletion was performed."
    } else {
        "Status: deletion plan is ready; confirmation is next."
    }
}

fn report_run_notification(
    report: &mut impl FnMut(&mut dyn Write, bool, &str) -> io::Result<()>,
    output: &mut impl Write,
    json_output: bool,
    message: &str,
) -> Result<()> {
    report(output, json_output, message).context("Failed to write run status notification")
}

fn write_run_notification(
    output: &mut dyn Write,
    json_output: bool,
    message: &str,
) -> io::Result<()> {
    if json_output {
        let mut stderr = FallibleStderr::default();
        writeln!(stderr, "{message}")?;
        stderr.flush()
    } else {
        writeln!(output, "{message}")?;
        output.flush()
    }
}

fn write_diagnostic(output: &mut impl Write, message: &str) -> io::Result<()> {
    writeln!(output, "{message}")?;
    output.flush()
}

fn report_safety_guard_violations(
    output: &mut impl Write,
    violations: &[SafetyGuardViolation],
) -> io::Result<()> {
    for violation in violations {
        match violation {
            SafetyGuardViolation::RequireMatch => {
                write_diagnostic(
                    output,
                    "SAFETY GUARD: --require-match rejected the plan because direct keep matches are 0.",
                )?;
            }
            SafetyGuardViolation::MaxDeleteItems { actual, maximum } => {
                write_diagnostic(
                    output,
                    &format!(
                        "SAFETY GUARD: --max-delete-items rejected the plan: {actual} deletion items exceed the maximum of {maximum}."
                    ),
                )?;
            }
        }
    }
    Ok(())
}

/// Writes a final status message, keeping stdout reserved for JSON in JSON mode.
fn report_status(output: &mut (impl Write + ?Sized), json: bool, message: &str) -> io::Result<()> {
    if json {
        let mut stderr = FallibleStderr::default();
        writeln!(stderr, "{message}")?;
        stderr.flush()
    } else {
        writeln!(output, "{message}")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        run_with_plan_builder, run_with_plan_builder_and_remover,
        run_with_plan_builder_and_remover_and_file_report,
    };
    use crate::cli::args::Args;
    use crate::cli::{CliError, classify_run_error};
    use assert_fs::prelude::*;
    use clap::Parser;
    use remove_except::build_plan_with_options;
    use std::cell::RefCell;
    use std::io::{self, Write};
    use std::rc::Rc;

    struct SharedOutput(Rc<RefCell<Vec<u8>>>);

    impl Write for SharedOutput {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn diagnostic_failures_stop_before_confirmation_or_deletion() {
        struct FailingDiagnostic {
            bytes: Vec<u8>,
            completed: usize,
            fail_at: usize,
            fail_flush: bool,
        }

        impl Write for FailingDiagnostic {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.completed == self.fail_at && !self.fail_flush {
                    return Err(io::Error::other("injected diagnostic write failure"));
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                if self.completed == self.fail_at && self.fail_flush {
                    return Err(io::Error::other("injected diagnostic flush failure"));
                }
                self.completed += 1;
                Ok(())
            }
        }

        for (extra, pattern, fail_at, preceding) in [
            (vec![], "missing.txt", 0, ""),
            (vec!["--require-match"], "missing.txt", 1, "WARNING:"),
            (
                vec!["--force", "--max-delete-items", "0"],
                "keep.txt",
                0,
                "",
            ),
            (
                vec!["--require-match"],
                "missing.txt",
                2,
                "SAFETY GUARD: --require-match",
            ),
            (
                vec!["--dry-run", "--require-match"],
                "missing.txt",
                1,
                "WARNING:",
            ),
            (
                vec!["--format", "json", "--require-match"],
                "missing.txt",
                1,
                "WARNING:",
            ),
        ] {
            for fail_flush in [false, true] {
                let temp = assert_fs::TempDir::new().unwrap();
                temp.child("keep.txt").write_str("keep").unwrap();
                temp.child("remove.txt").write_str("remove").unwrap();
                let mut arguments = vec![
                    std::ffi::OsString::from("remove-except"),
                    "--root".into(),
                    temp.path().as_os_str().to_owned(),
                    "--pager".into(),
                    "never".into(),
                    pattern.into(),
                ];
                arguments.extend(extra.iter().map(std::ffi::OsString::from));
                let args = Args::try_parse_from(arguments).unwrap();
                let mut output = Vec::new();
                let mut diagnostics = FailingDiagnostic {
                    bytes: Vec::new(),
                    completed: 0,
                    fail_at,
                    fail_flush,
                };
                let error = super::run_with_plan_builder_and_reports(
                    args,
                    build_plan_with_options,
                    &mut output,
                    &mut diagnostics,
                    |_, _| {
                        assert_eq!(fail_at, 2, "diagnostic failure must stop before reporting");
                        Ok(())
                    },
                    |_, _| Ok(()),
                    |_| Ok(()),
                    |_, _, _| Ok(()),
                    |_| panic!("deletion report must not run"),
                    |_| panic!("deletion must not run"),
                    None,
                )
                .unwrap_err();
                assert!(matches!(classify_run_error(error), CliError::Runtime(_)));
                assert_eq!(diagnostics.completed, fail_at);
                assert!(String::from_utf8_lossy(&diagnostics.bytes).contains(preceding));
                assert!(!String::from_utf8_lossy(&output).contains("Are you sure"));
                temp.child("keep.txt").assert("keep");
                temp.child("remove.txt").assert("remove");
            }
        }
    }

    #[test]
    fn stdout_write_and_flush_failures_stop_before_confirmation_or_deletion() {
        struct FailingOutput {
            fail_write: bool,
            fail_flush: bool,
        }

        impl Write for FailingOutput {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.fail_write {
                    return Err(io::Error::other("injected stdout write failure"));
                }
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                if self.fail_flush {
                    return Err(io::Error::other("injected stdout flush failure"));
                }
                Ok(())
            }
        }

        for (extra, fail_write, fail_flush) in [
            (&[][..], true, false),
            (&["--force"][..], false, true),
            (&["--dry-run"][..], true, false),
        ] {
            let temp = assert_fs::TempDir::new().unwrap();
            temp.child("remove.txt").write_str("remove").unwrap();
            let mut arguments = vec![
                std::ffi::OsString::from("remove-except"),
                "--root".into(),
                temp.path().as_os_str().to_owned(),
                "--pager".into(),
                "never".into(),
                "missing.txt".into(),
            ];
            arguments.extend(extra.iter().map(std::ffi::OsString::from));
            let args = Args::try_parse_from(arguments).unwrap();
            let mut output = FailingOutput {
                fail_write,
                fail_flush,
            };
            let mut removal_calls = 0;
            let error = super::run_with_plan_builder_and_remover(
                args,
                build_plan_with_options,
                &mut output,
                |_| Ok(()),
                |_| {
                    removal_calls += 1;
                    Ok(())
                },
            )
            .unwrap_err();

            assert!(matches!(classify_run_error(error), CliError::Runtime(_)));
            assert_eq!(removal_calls, 0, "{extra:?}");
            temp.child("remove.txt").assert("remove");
        }
    }

    #[test]
    fn invalid_root_stops_all_modes_before_deletion() {
        let temp = assert_fs::TempDir::new().unwrap();
        let invalid_root = temp.child("not-a-directory");
        invalid_root.write_str("sentinel").unwrap();

        for (mode, dry_run, force) in [
            (&[][..], false, false),
            (&["--force"][..], false, true),
            (&["--dry-run", "--force"][..], true, true),
        ] {
            let mut arguments = vec![
                std::ffi::OsString::from("remove-except"),
                "--root".into(),
                temp.path().as_os_str().to_owned(),
                "--pager".into(),
                "never".into(),
                "keep.txt".into(),
            ];
            arguments.extend(mode.iter().map(std::ffi::OsString::from));
            let args = Args::try_parse_from(arguments).unwrap();
            assert_eq!(args.dry_run, dry_run);
            assert_eq!(args.force, force);

            let mut stdout = Vec::new();
            let mut builder_calls = 0;
            let mut remover_calls = 0;
            let error = run_with_plan_builder_and_remover(
                args,
                |root, patterns, options| {
                    builder_calls += 1;
                    assert_eq!(root, temp.path());
                    assert_eq!(patterns, ["keep.txt"]);
                    build_plan_with_options(invalid_root.path(), patterns, options)
                },
                &mut stdout,
                |_| panic!("no deletion report should be written"),
                |_| {
                    remover_calls += 1;
                    Ok(())
                },
            )
            .unwrap_err();
            assert!(
                error
                    .downcast_ref::<remove_except::ValidationError>()
                    .is_some()
            );
            assert!(matches!(
                classify_run_error(error),
                CliError::InvalidInput(_)
            ));
            assert_eq!(builder_calls, 1);
            assert_eq!(remover_calls, 0);
            assert!(stdout.is_empty());
            invalid_root.assert("sentinel");
        }
    }

    #[test]
    fn plan_generation_failure_stops_before_output_or_deletion() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();

        for format in ["human", "json"] {
            for mode in [None, Some("--dry-run"), Some("--force")] {
                let mut arguments = vec![
                    std::ffi::OsString::from("remove-except"),
                    "--root".into(),
                    temp.path().as_os_str().to_owned(),
                    "--pager".into(),
                    "never".into(),
                    "--format".into(),
                    format.into(),
                    "--modified-since".into(),
                    "1601-01-01T00:00:00Z".into(),
                    "keep.txt".into(),
                ];
                arguments.extend(mode.map(std::ffi::OsString::from));
                let args = Args::try_parse_from(arguments).unwrap();
                let mut output = Vec::new();
                let error = run_with_plan_builder(
                    args,
                    |root, patterns, options| {
                        let plan = build_plan_with_options(root, patterns, options)?;
                        assert_eq!(plan.delete_roots().len(), 1);
                        Err(anyhow::anyhow!("injected plan generation failure"))
                    },
                    &mut output,
                )
                .unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("injected plan generation failure")
                );
                assert!(matches!(classify_run_error(error), CliError::Runtime(_)));
                assert!(output.is_empty(), "{format} {mode:?}");
                temp.child("keep.txt").assert("keep");
                temp.child("remove.txt").assert("remove");
            }
        }
    }

    #[test]
    fn deletion_failure_keeps_the_cli_plan_and_reports_runtime_error() {
        for format in ["human", "json"] {
            let temp = assert_fs::TempDir::new().unwrap();
            temp.child("keep.txt").write_str("keep").unwrap();
            temp.child("remove.txt").write_str("remove").unwrap();
            let args = Args::try_parse_from(vec![
                std::ffi::OsString::from("remove-except"),
                "--root".into(),
                temp.path().as_os_str().to_owned(),
                "--pager".into(),
                "never".into(),
                "--force".into(),
                "--format".into(),
                format.into(),
                "keep.txt".into(),
            ])
            .unwrap();
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();

            let error = run_with_plan_builder_and_remover(
                args,
                build_plan_with_options,
                &mut stdout,
                |summary| writeln!(stderr, "{summary}"),
                |_| Err(io::Error::other("injected CLI deletion failure")),
            )
            .unwrap_err();

            assert!(
                error
                    .chain()
                    .any(|cause| cause.to_string() == "injected CLI deletion failure")
            );
            assert!(matches!(classify_run_error(error), CliError::Runtime(_)));
            let stdout = String::from_utf8(stdout).unwrap();
            let stderr = String::from_utf8(stderr).unwrap();
            assert!(stdout.contains("keep.txt"));
            assert!(!stdout.contains("Removal complete."));
            assert!(stderr.contains("Deletion stopped: 0 completed, 1 failed, and 0 not started"));
            assert!(stderr.contains("failed target:"));
            temp.child("remove.txt").assert("remove");

            if format == "json" {
                let plan: serde_json::Value = serde_json::from_str(&stdout).unwrap();
                assert_eq!(plan["schema_version"], 2);
                assert_eq!(plan["delete_items"].as_array().unwrap().len(), 1);
            }
        }
    }

    #[test]
    fn pattern_file_report_failure_stops_before_deletion() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let pattern_file = temp.child("patterns.txt");
        pattern_file.write_str("keep.txt\n").unwrap();
        let args = Args::try_parse_from(vec![
            std::ffi::OsString::from("remove-except"),
            "--root".into(),
            temp.path().as_os_str().to_owned(),
            "--pager".into(),
            "never".into(),
            "--force".into(),
            "--patterns-file".into(),
            pattern_file.path().as_os_str().to_owned(),
        ])
        .unwrap();
        let mut output = Vec::new();
        let mut report_called = false;
        let mut remover_called = false;

        let error = run_with_plan_builder_and_remover_and_file_report(
            args,
            build_plan_with_options,
            &mut output,
            |files, plan| {
                report_called = true;
                assert_eq!(files.len(), 1);
                assert!(
                    plan.delete_items()
                        .iter()
                        .any(|item| item.relative_path() == "remove.txt")
                );
                Err(io::Error::other("injected pattern-file report failure"))
            },
            |_| panic!("no deletion status should be written"),
            |_| {
                remover_called = true;
                Ok(())
            },
            None,
        )
        .unwrap_err();

        assert!(
            error
                .chain()
                .any(|cause| cause.to_string() == "injected pattern-file report failure")
        );
        assert!(report_called);
        assert!(!remover_called);
        temp.child("remove.txt").assert("remove");
    }

    #[test]
    fn pattern_file_report_follows_json_plan_output() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        let pattern_file = temp.child("patterns.txt");
        pattern_file.write_str("keep.txt\n").unwrap();
        let args = Args::try_parse_from(vec![
            std::ffi::OsString::from("remove-except"),
            "--root".into(),
            temp.path().as_os_str().to_owned(),
            "--dry-run".into(),
            "--format".into(),
            "json".into(),
            "--pager".into(),
            "never".into(),
            "--patterns-file".into(),
            pattern_file.path().as_os_str().to_owned(),
        ])
        .unwrap();
        let output = Rc::new(RefCell::new(Vec::new()));
        let mut output_writer = SharedOutput(Rc::clone(&output));
        let mut report_called = false;

        let outcome = run_with_plan_builder_and_remover_and_file_report(
            args,
            build_plan_with_options,
            &mut output_writer,
            |files, _| {
                report_called = true;
                assert_eq!(files.len(), 1);
                let plan: serde_json::Value = serde_json::from_slice(&output.borrow()).unwrap();
                assert_eq!(plan["schema_version"], 2);
                assert_eq!(
                    plan["selection"]["patterns"],
                    serde_json::json!(["keep.txt"])
                );
                Ok(())
            },
            |_| panic!("dry-run does not report deletion"),
            |_| panic!("dry-run does not remove items"),
            None,
        )
        .unwrap();

        assert_eq!(outcome, super::Outcome::Completed);
        assert!(report_called);
    }

    #[test]
    fn notification_write_failure_stops_before_force_deletion() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let args = Args::try_parse_from(vec![
            std::ffi::OsString::from("remove-except"),
            "--root".into(),
            temp.path().as_os_str().to_owned(),
            "--pager".into(),
            "never".into(),
            "--force".into(),
            "keep.txt".into(),
        ])
        .unwrap();
        let mut output = Vec::new();
        let mut remover_called = false;
        let error = super::run_with_plan_builder_and_reports(
            args,
            build_plan_with_options,
            &mut output,
            &mut io::sink(),
            |_, _| Ok(()),
            |_, _| Ok(()),
            |_| Ok(()),
            |_, _, _| Err(io::Error::other("injected notification failure")),
            |_| Ok(()),
            |_| {
                remover_called = true;
                Ok(())
            },
            None,
        )
        .unwrap_err();

        assert!(matches!(classify_run_error(error), CliError::Runtime(_)));
        assert!(!remover_called);
        temp.child("remove.txt").assert("remove");
    }

    #[test]
    fn post_delete_completion_uses_separate_output() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let args = Args::try_parse_from(vec![
            std::ffi::OsString::from("remove-except"),
            "--root".into(),
            temp.path().as_os_str().to_owned(),
            "--pager".into(),
            "never".into(),
            "--force".into(),
            "keep.txt".into(),
        ])
        .unwrap();
        let mut output = Vec::new();
        let mut completion_output = Vec::new();

        let outcome = run_with_plan_builder_and_remover_and_file_report(
            args,
            build_plan_with_options,
            &mut output,
            |_, _| Ok(()),
            |_| Ok(()),
            |item| std::fs::remove_file(item.path()),
            Some(&mut completion_output),
        )
        .unwrap();

        assert_eq!(outcome, super::Outcome::Completed);
        assert!(!String::from_utf8_lossy(&output).contains("Removal complete."));
        assert_eq!(
            String::from_utf8(completion_output).unwrap(),
            "Removal complete.\n"
        );
        assert!(!temp.path().join("remove.txt").exists());
    }

    #[test]
    fn completion_message_failure_does_not_undo_completed_deletion() {
        struct FailOnCompletion(Vec<u8>);

        impl Write for FailOnCompletion {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes
                    .windows(b"Removal complete.".len())
                    .any(|window| window == b"Removal complete.")
                {
                    return Err(io::Error::other("injected completion-message failure"));
                }
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let args = Args::try_parse_from(vec![
            std::ffi::OsString::from("remove-except"),
            "--root".into(),
            temp.path().as_os_str().to_owned(),
            "--pager".into(),
            "never".into(),
            "--force".into(),
            "keep.txt".into(),
        ])
        .unwrap();
        let mut output = FailOnCompletion(Vec::new());
        let error = super::run_with_plan_builder_and_reports(
            args,
            build_plan_with_options,
            &mut output,
            &mut io::sink(),
            |_, _| Ok(()),
            |_, _| Ok(()),
            |_| Ok(()),
            |_, _, _| Ok(()),
            |_| Ok(()),
            |item| std::fs::remove_file(item.path()),
            None,
        )
        .unwrap_err();

        assert!(
            error
                .chain()
                .any(|cause| cause.to_string() == "injected completion-message failure")
        );
        assert!(matches!(classify_run_error(error), CliError::Runtime(_)));
        assert!(String::from_utf8_lossy(&output.0).contains("remove.txt"));
        assert!(!temp.path().join("remove.txt").exists());
    }

    #[test]
    fn verification_reports_follow_json_plan_and_precede_status() {
        let temp = assert_fs::TempDir::new().unwrap();
        let root = temp.child("root");
        root.create_dir_all().unwrap();
        root.child("keep.txt").write_str("keep").unwrap();
        root.child("remove.txt").write_str("remove").unwrap();
        let root_path = std::fs::canonicalize(root.path()).unwrap();
        let saved = serde_json::json!({
            "schema_version": 2,
            "root": root_path.to_str().unwrap(),
            "direct_match_count": 1,
            "selection": {
                "patterns": ["keep.txt"],
                "modified_since": null,
                "modified_before": null,
                "size_at_least": null,
                "size_below": null
            },
            "keep_items": [{"relative_path": "keep.txt", "type": "file"}],
            "delete_items": [{"relative_path": "remove.txt", "type": "file"}],
            "delete_roots": [{"relative_path": "remove.txt", "type": "file"}]
        });
        temp.child("saved.json")
            .write_str(&saved.to_string())
            .unwrap();
        let args = Args::try_parse_from(vec![
            std::ffi::OsString::from("remove-except"),
            "--root".into(),
            root_path.as_os_str().to_owned(),
            "--dry-run".into(),
            "--format".into(),
            "json".into(),
            "--pager".into(),
            "never".into(),
            "--verify-plan".into(),
            temp.path().join("saved.json").as_os_str().to_owned(),
            "keep.txt".into(),
        ])
        .unwrap();
        let shared_output = Rc::new(RefCell::new(Vec::new()));
        let mut output_writer = SharedOutput(Rc::clone(&shared_output));
        let events = Rc::new(RefCell::new(Vec::new()));
        let pattern_events = Rc::clone(&events);
        let file_events = Rc::clone(&events);
        let comparison_events = Rc::clone(&events);
        let status_events = Rc::clone(&events);

        let outcome =
            super::run_with_plan_builder_and_reports(
                args,
                build_plan_with_options,
                &mut output_writer,
                &mut io::sink(),
                |files, _| {
                    assert!(files.is_empty());
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&shared_output.borrow())
                            .unwrap()["schema_version"],
                        2
                    );
                    pattern_events.borrow_mut().push("pattern report");
                    Ok(())
                },
                |file, _| {
                    assert!(file.is_some());
                    file_events.borrow_mut().push("plan-file warning");
                    Ok(())
                },
                |report| {
                    assert!(report.contains("Plan verification: compared fields match."));
                    comparison_events.borrow_mut().push("comparison");
                    Ok(())
                },
                |_, json, message| {
                    assert!(json);
                    assert!(message.contains("no deletion"));
                    status_events.borrow_mut().push("status");
                    Ok(())
                },
                |_| panic!("dry-run does not report deletion"),
                |_| panic!("dry-run does not remove items"),
                None,
            )
            .unwrap();

        assert_eq!(outcome, super::Outcome::Completed);
        assert_eq!(
            *events.borrow(),
            [
                "pattern report",
                "plan-file warning",
                "comparison",
                "status"
            ]
        );
        let output = shared_output.borrow();
        let plan: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(plan["schema_version"], 2);
        assert!(!String::from_utf8_lossy(&output).contains("Plan verification"));
        root.child("remove.txt").assert("remove");
    }
}
