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
use super::safety::{self, SafetyGuardViolation};
use super::selection;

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
    run_with_plan_builder(args, build_plan_with_options, &mut io::stdout())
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
        |summary| writeln!(io::stderr().lock(), "{summary}"),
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
            let mut stderr = io::stderr().lock();
            input::write_pattern_file_report(&mut stderr, files, plan)
        },
        report_deletion,
        remove,
    )
}

fn run_with_plan_builder_and_remover_and_file_report(
    args: Args,
    build_plan: impl FnOnce(&Path, &[String], &PlanOptions) -> Result<RemovalPlan>,
    output: &mut impl Write,
    mut report_pattern_files: impl FnMut(&[input::PatternFileInfo], &RemovalPlan) -> io::Result<()>,
    report_deletion: impl FnMut(&str) -> io::Result<()>,
    remove: impl FnMut(&PlannedItem) -> io::Result<()>,
) -> Result<Outcome> {
    let json_output = args.format == OutputFormat::Json;
    let selection = selection::resolve(&args)?;
    let mut patterns = args.patterns.clone();
    let file_patterns_start = patterns.len();
    let mut pattern_files = Vec::new();
    let resolved_root = if args.patterns_file.is_empty() {
        None
    } else {
        let current_dir = std::env::current_dir().context("Failed to get current directory")?;
        let root = resolve_root(&current_dir, args.root.clone())?;
        let (file_patterns, files) = input::read_pattern_files(&args.patterns_file, &current_dir)?;
        patterns.extend(file_patterns);
        pattern_files = files;
        Some(root)
    };
    let file_patterns_end = patterns.len();
    if args.patterns_from_stdin {
        let stdin = io::stdin();
        if stdin.is_terminal() {
            let end_of_input = if cfg!(windows) {
                "Ctrl+Z, then Enter"
            } else {
                "Ctrl+D"
            };
            eprintln!(
                "Reading keep patterns from the terminal, one per line. Finish with {end_of_input}."
            );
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
        eprintln!(
            "WARNING: No items matched the {conditions}. Everything under {} would be removed.",
            escape_terminal_text(&display_root_path(plan.root()))
        );
    }

    report_safety_guard_violations(&guard_violations);

    if !guard_violations.is_empty() && !args.dry_run {
        if let Some(json_plan) = json_plan.as_deref() {
            output.write_all(json_plan.as_bytes())?;
            output.flush()?;
        }
        write_pattern_file_activity(&mut report_pattern_files, &pattern_files, &plan)?;
        eprintln!("Deletion rejected by safety guards; nothing was removed.");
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
                eprintln!("Viewer unavailable: {error}. Using normal output.");
                output.write_all(document.text.as_bytes())?;
                output.flush()?;
            }
            Err(error) => return Err(error).context("Cannot start the requested viewer"),
        }
    } else {
        display::print_plan(output, &plan, &display_options)?;
    }

    write_pattern_file_activity(&mut report_pattern_files, &pattern_files, &plan)?;
    if viewer_cancelled {
        report_status(output, false, "Aborted.")?;
        return Ok(Outcome::NotExecuted);
    }

    if args.dry_run || plan.delete_roots().is_empty() {
        return Ok(Outcome::Completed);
    }

    if !args.force {
        let has_summaries = keep_summary || delete_summary;
        if !json_output {
            write_confirmation_recap_with_selection(
                &mut io::stderr().lock(),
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
                    eprintln!(
                        "No terminal is available to confirm deletion; nothing was removed. Use --dry-run to preview or --force to delete without confirmation."
                    );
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

    report_status(output, json_output, "Removal complete.")?;
    Ok(Outcome::Completed)
}

fn write_pattern_file_activity(
    report: &mut impl FnMut(&[input::PatternFileInfo], &RemovalPlan) -> io::Result<()>,
    files: &[input::PatternFileInfo],
    plan: &RemovalPlan,
) -> Result<()> {
    report(files, plan).context("Failed to write pattern-file diagnostics")
}

fn report_safety_guard_violations(violations: &[SafetyGuardViolation]) {
    for violation in violations {
        match violation {
            SafetyGuardViolation::RequireMatch => {
                eprintln!(
                    "SAFETY GUARD: --require-match rejected the plan because direct keep matches are 0."
                );
            }
            SafetyGuardViolation::MaxDeleteItems { actual, maximum } => {
                eprintln!(
                    "SAFETY GUARD: --max-delete-items rejected the plan: {actual} deletion items exceed the maximum of {maximum}."
                );
            }
        }
    }
}

/// Writes a final status message, keeping stdout reserved for JSON in JSON mode.
fn report_status(output: &mut impl Write, json: bool, message: &str) -> io::Result<()> {
    if json {
        eprintln!("{message}");
        Ok(())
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
        )
        .unwrap();

        assert_eq!(outcome, super::Outcome::Completed);
        assert!(report_called);
    }
}
