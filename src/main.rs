//! Displays a keep/deletion plan beneath the current directory and deletes items after confirmation.

#[path = "cli/completion.rs"]
mod completion;
#[path = "cli/confirmation.rs"]
mod confirmation;
#[path = "cli/datetime.rs"]
mod datetime;
#[path = "cli/display.rs"]
mod display;
#[path = "cli/help.rs"]
mod help;
#[path = "cli/input.rs"]
mod input;
#[path = "cli/json.rs"]
mod json;
#[path = "cli/pager.rs"]
mod pager;
#[path = "cli/paths.rs"]
mod paths;

use std::fmt;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};
use completion::CompletionShell;
use confirmation::{
    confirm_deletion, confirm_on_terminal, confirmation_prompt,
    write_confirmation_recap_with_selection,
};
use display::{print_plan, render_plan_with_selection};
use help::{
    HELP_STYLES, detected_help_width, help_command, invoked_binary_name, long_help_details,
};
use input::read_patterns;
use json::json_plan_text;
use paths::{display_root_path, escape_control_characters, resolve_root};
use remove_except::{
    ItemType, PlanOptions, PlannedItem, RemovalPlan, SizeRange, ValidationError,
    build_plan_with_options,
};

const EXIT_RUNTIME_ERROR: u8 = 1;
const EXIT_INVALID_INPUT: u8 = 2;
const EXIT_NOT_EXECUTED: u8 = 3;
#[derive(Debug, Parser)]
#[command(
    version,
    about = "Keep selected items and remove the rest under the processing root",
    after_help = "First use --dry-run without --summary to review all kept items and deletion targets.",
    long_about = "Keep selected items and remove the rest under the processing root.\n\nFirst use --dry-run without --summary to review all kept items and deletion targets.",
    after_long_help = long_help_details(),
    styles = HELP_STYLES,
    next_line_help = true
)]
struct Args {
    #[arg(
        long,
        value_name = "PATH",
        help_heading = "Selection",
        help = "Processing root (default: current directory at startup)"
    )]
    root: Option<PathBuf>,

    #[arg(
        short = 'n',
        long,
        help_heading = "Execution and safety",
        help = "Show the plan without confirmation or deletion"
    )]
    dry_run: bool,

    #[arg(
        short = 'f',
        long,
        help_heading = "Execution and safety",
        help = "Skip the confirmation prompt, not validation or safety guards",
        long_help = "Skip the confirmation prompt, not validation or safety guards."
    )]
    force: bool,

    #[arg(
        long,
        help_heading = "Selection",
        help = "Also read keep patterns from standard input, one per line",
        long_help = concat!(
            "Also read keep patterns from standard input, one UTF-8 ",
            "pattern per line (LF or CRLF). A leading BOM is removed, ",
            "empty lines are ignored, other whitespace is kept, and # ",
            "has no special meaning. Invalid UTF-8 or NUL characters ",
            "(for example, UTF-16 input) are rejected. When confirmation ",
            "is required, read it from the controlling terminal; without ",
            "one, nothing is deleted. --force skips confirmation."
        )
    )]
    patterns_from_stdin: bool,

    #[arg(
        long,
        help_heading = "Execution and safety",
        help = "Reject deletion unless at least one item directly matches all keep conditions",
        long_help = "Reject deletion when the direct keep-match count is zero, including when there are no deletion targets."
    )]
    require_match: bool,

    #[arg(
        long,
        value_name = "N",
        value_parser = parse_delete_item_limit,
        action = clap::ArgAction::Append,
        help_heading = "Execution and safety",
        help = "Reject deletion when more than N items, including descendants, would be deleted",
        long_help = "Reject deletion when delete_items contains more than N items; directory descendants count."
    )]
    max_delete_items: Vec<u64>,

    #[arg(
        long,
        value_name = "DATE_TIME",
        help_heading = "Selection",
        help = "Modification-time lower bound, inclusive",
        long_help = concat!(
            "Modification-time lower bound, inclusive. Either time ",
            "bound may be used alone. Accept YYYY-MM-DD, ",
            "YYYY-MM-DDTHH:MM[:SS], or YYYY-MM-DD HH:MM[:SS]. ",
            "Date-times may include Z or +/-HH:MM. Date-only and ",
            "offset-free date-times use local time. Fractional seconds ",
            "and ambiguous local times are rejected."
        )
    )]
    modified_since: Option<String>,

    #[arg(
        long,
        value_name = "DATE_TIME",
        help_heading = "Selection",
        help = "Modification-time upper bound, exclusive"
    )]
    modified_before: Option<String>,

    #[arg(
        long,
        value_name = "BYTES",
        value_parser = parse_size_bound,
        help_heading = "Selection",
        help = "Logical file-size lower bound in bytes, inclusive",
        long_help = concat!(
            "Logical file-size lower bound in bytes from metadata, ",
            "inclusive; 0 includes empty files. Either size bound may ",
            "be used alone. If both are specified, the lower bound must ",
            "be less than the upper bound. Values are ASCII decimal ",
            "byte counts in the u64 range; leading zeroes are allowed, ",
            "but signs, whitespace, and unit suffixes are not."
        )
    )]
    size_at_least: Option<u64>,

    #[arg(
        long,
        value_name = "BYTES",
        value_parser = parse_size_bound,
        help_heading = "Selection",
        help = "Logical file-size upper bound in bytes, exclusive",
        long_help = "Logical file-size upper bound in bytes, exclusive; 0 is invalid."
    )]
    size_below: Option<u64>,

    #[arg(
        long,
        value_enum,
        value_name = "FORMAT",
        default_value = "human",
        help_heading = "Output",
        help = "Plan output format: human or json",
        long_help = concat!(
            "Plan output format: human or json. JSON writes exactly ",
            "one pre-deletion object (schema_version 2) with root, ",
            "direct_match_count, guards, guard_violations, selection, ",
            "keep_items, delete_items, and delete_roots to stdout. ",
            "Messages and prompts go to stderr. New fields may be added ",
            "without changing schema_version."
        )
    )]
    format: OutputFormat,

    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        default_value = "auto",
        help_heading = "Output",
        help = "Built-in viewer: auto for long terminal output; always conflicts with JSON/force; or never",
        long_help = concat!(
            "Built-in viewer: auto pages long human output on supported ",
            "terminals in normal and dry runs; JSON and --force bypass ",
            "it. always conflicts with JSON and --force; never uses ",
            "normal output."
        )
    )]
    pager: PagerMode,

    #[arg(
        long,
        value_enum,
        value_name = "SECTION",
        help_heading = "Output",
        help = "Show counts instead of paths for keep, delete, or both"
    )]
    summary: Option<SummarySection>,

    #[arg(
        long,
        value_enum,
        value_name = "LAYOUT",
        help_heading = "Output",
        help = "Display paths as a tree or a flat list [default: tree]"
    )]
    layout: Option<Layout>,

    #[arg(
        long,
        help_heading = "Output",
        help = "Sort flat output by item type, then relative path (requires --layout flat)",
        long_help = "Sort flat output by item type, then relative path (requires --layout flat)."
    )]
    sort_by_type: bool,

    #[arg(
        long,
        value_enum,
        value_name = "SHELL",
        exclusive = true,
        help_heading = "Shell completion",
        help = "Print a shell completion script to stdout without planning or deleting (use alone)",
        long_help = concat!(
            "Print a static shell completion script to stdout without ",
            "reading stdin, planning, or deleting. Do not combine with ",
            "execution arguments. An empty trailing -- is allowed. Help ",
            "and version options take precedence as usual. Exit codes: ",
            "0 on success, 1 on output failure, 2 on invalid arguments."
        )
    )]
    generate_completion: Option<CompletionShell>,

    #[arg(
        required_unless_present_any = [
            "patterns_from_stdin",
            "modified_since",
            "modified_before",
            "size_at_least",
            "size_below",
            "generate_completion"
        ],
        num_args = 0..,
        value_name = "KEEP_PATTERN",
        help = concat!(
            "Paths or glob patterns to keep (* matches one level, ",
            "? one Unicode scalar, ** recurses). Direct matches meet ",
            "all active time and size conditions and at least one ",
            "pattern if supplied. With time or size filters, only ",
            "regular files directly match; links and empty directories ",
            "may be deleted. Required ancestors are kept."
        ),
        long_help = concat!(
            "Paths or glob patterns to keep: * matches one level, ",
            "? one Unicode scalar, and ** recurses. When patterns are ",
            "supplied, direct matches must match at least one pattern ",
            "and all other active keep conditions."
        )
    )]
    patterns: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum OutputFormat {
    Human,
    Json,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum PagerMode {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum Layout {
    Tree,
    Flat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
enum SummarySection {
    Keep,
    Delete,
    Both,
}

#[derive(Default)]
struct PlanRenderOptions<'a> {
    dry_run: bool,
    force: bool,
    keep_summary: bool,
    delete_summary: bool,
    flat: bool,
    sort_by_type: bool,
    colors_enabled: bool,
    selection: Option<&'a Selection>,
}

/// Result of a run that did not fail.
#[derive(Debug, Eq, PartialEq)]
enum Outcome {
    /// The plan was shown, or deletion completed.
    Completed,
    /// Nothing was deleted: a safety guard rejected the plan, viewing was cancelled,
    /// or confirmation was declined or unavailable.
    NotExecuted,
}

/// Invalid command-line input detected by the CLI itself rather than by the library.
#[derive(Debug)]
struct InputError(String);

impl fmt::Display for InputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for InputError {}

fn parse_size_bound(value: &str) -> std::result::Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("expected an unsigned decimal byte count".to_owned());
    }
    value
        .parse()
        .map_err(|_| "byte count is outside the supported u64 range".to_owned())
}

struct Selection {
    modified: datetime::Selection,
    size_range: Option<SizeRange>,
    options: PlanOptions,
}

impl Selection {
    fn is_active(&self) -> bool {
        self.modified.is_active() || self.size_range.is_some()
    }
}

fn resolve_selection(args: &Args) -> Result<Selection> {
    let modified = datetime::resolve(
        args.modified_since.as_deref(),
        args.modified_before.as_deref(),
    )?;
    let size_range = if args.size_at_least.is_some() || args.size_below.is_some() {
        Some(SizeRange::new(args.size_at_least, args.size_below)?)
    } else {
        None
    };
    let options = if let Some(size_range) = &size_range {
        modified.options.clone().with_size_range(size_range.clone())
    } else {
        modified.options.clone()
    };
    Ok(Selection {
        modified,
        size_range,
        options,
    })
}

fn main() -> ExitCode {
    let binary_name = invoked_binary_name();
    let matches = help_command(detected_help_width(), &binary_name).get_matches();
    let args = Args::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
    if let Some(shell) = args.generate_completion {
        return match completion::write_script(shell, Args::command(), &mut io::stdout().lock()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Error: could not write completion script: {error}"
                );
                ExitCode::from(EXIT_RUNTIME_ERROR)
            }
        };
    }
    validate_option_combinations(&args);

    match run(args) {
        Ok(Outcome::Completed) => ExitCode::SUCCESS,
        Ok(Outcome::NotExecuted) => ExitCode::from(EXIT_NOT_EXECUTED),
        Err(error) => {
            eprintln!("Error: {error:?}");
            ExitCode::from(exit_code_for_error(&error))
        }
    }
}

fn validate_option_combinations(args: &Args) {
    if args.max_delete_items.len() > 1 {
        Args::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "--max-delete-items can be specified only once",
            )
            .exit();
    }
    if args.pager == PagerMode::Always && (args.format == OutputFormat::Json || args.force) {
        Args::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "--pager always cannot be used with --format json or --force",
            )
            .exit();
    }
    let conflict = if args.format == OutputFormat::Json {
        if args.summary.is_some() {
            Some("--format json cannot be used with --summary; JSON always contains the full plan")
        } else if args.layout.is_some() {
            Some("--format json cannot be used with --layout")
        } else if args.sort_by_type {
            Some("--format json cannot be used with --sort-by-type")
        } else {
            None
        }
    } else {
        None
    };
    if let Some(message) = conflict {
        Args::command()
            .error(clap::error::ErrorKind::ArgumentConflict, message)
            .exit();
    }
    if args.sort_by_type && args.layout != Some(Layout::Flat) {
        Args::command()
            .error(
                clap::error::ErrorKind::MissingRequiredArgument,
                "--sort-by-type requires --layout flat",
            )
            .exit();
    }
}

fn exit_code_for_error(error: &anyhow::Error) -> u8 {
    if error.downcast_ref::<ValidationError>().is_some()
        || error.downcast_ref::<InputError>().is_some()
    {
        EXIT_INVALID_INPUT
    } else {
        EXIT_RUNTIME_ERROR
    }
}

#[derive(Debug, Eq, PartialEq)]
enum SafetyGuardViolation {
    RequireMatch,
    MaxDeleteItems { actual: u64, maximum: u64 },
}

impl SafetyGuardViolation {
    fn json_name(&self) -> &'static str {
        match self {
            Self::RequireMatch => "require_match",
            Self::MaxDeleteItems { .. } => "max_delete_items",
        }
    }
}

fn evaluate_safety_guards(plan: &RemovalPlan, args: &Args) -> Vec<SafetyGuardViolation> {
    let mut violations = Vec::new();
    if args.require_match && plan.direct_match_count() == 0 {
        violations.push(SafetyGuardViolation::RequireMatch);
    }
    if let Some(&maximum) = args.max_delete_items.first() {
        let actual = u64::try_from(plan.delete_items().len()).unwrap_or(u64::MAX);
        if actual > maximum {
            violations.push(SafetyGuardViolation::MaxDeleteItems { actual, maximum });
        }
    }
    violations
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

fn parse_delete_item_limit(value: &str) -> std::result::Result<u64, String> {
    if value.is_empty() || !value.as_bytes().iter().all(|byte| byte.is_ascii_digit()) {
        return Err("Expected an ASCII decimal integer".to_owned());
    }
    value
        .parse::<u64>()
        .map_err(|_| "Delete-item limit must be in the u64 range".to_owned())
}

fn run(args: Args) -> Result<Outcome> {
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
        remove_item,
    )
}

fn run_with_plan_builder_and_remover(
    args: Args,
    build_plan: impl FnOnce(&Path, &[String], &PlanOptions) -> Result<RemovalPlan>,
    output: &mut impl Write,
    report_deletion: impl FnMut(&str) -> io::Result<()>,
    remove: impl FnMut(&PlannedItem) -> io::Result<()>,
) -> Result<Outcome> {
    let json = args.format == OutputFormat::Json;
    let selection = resolve_selection(&args)?;
    let mut patterns = args.patterns.clone();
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
    let current_dir = std::env::current_dir().context("Failed to get current directory")?;
    let root = resolve_root(&current_dir, args.root.clone())?;
    let plan = build_plan(&root, &patterns, &selection.options)?;
    let guard_violations = evaluate_safety_guards(&plan, &args);
    // Serialize before printing anything so an unrepresentable path never yields partial JSON.
    let json_plan = if json {
        Some(json_plan_text(
            &plan,
            &patterns,
            &selection,
            &args,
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
            escape_control_characters(&display_root_path(plan.root()))
        );
    }

    report_safety_guard_violations(&guard_violations);

    if !guard_violations.is_empty() && !args.dry_run {
        if let Some(json_plan) = json_plan.as_deref() {
            output.write_all(json_plan.as_bytes())?;
            output.flush()?;
        }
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
    if let Some(json_plan) = json_plan {
        output.write_all(json_plan.as_bytes())?;
        output.flush()?;
    } else if args.pager != PagerMode::Never && !args.force {
        let mut text = Vec::new();
        let sections = render_plan_with_selection(&mut text, &plan, &display_options)?;
        let document = pager::Document {
            text: String::from_utf8(text).context("Human plan is not valid UTF-8")?,
            sections,
            root: escape_control_characters(&display_root_path(plan.root())),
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
                    report_status(output, false, "Aborted.")?;
                    return Ok(Outcome::NotExecuted);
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
        print_plan(output, &plan, &display_options)?;
    }

    if args.dry_run || plan.delete_roots().is_empty() {
        return Ok(Outcome::Completed);
    }

    if !args.force {
        let has_summaries = keep_summary || delete_summary;
        if !json {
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
            report_status(output, json, "Aborted.")?;
            return Ok(Outcome::NotExecuted);
        }
    }

    execute_deletions(plan.delete_roots(), report_deletion, remove)?;

    report_status(output, json, "Removal complete.")?;
    Ok(Outcome::Completed)
}

fn execute_deletions(
    delete_roots: &[PlannedItem],
    mut report: impl FnMut(&str) -> io::Result<()>,
    mut remove: impl FnMut(&PlannedItem) -> io::Result<()>,
) -> Result<()> {
    let total = delete_roots.len();
    for (index, item) in delete_roots.iter().enumerate() {
        if let Err(deletion_error) = remove(item) {
            let completed = index;
            let failed = 1;
            let not_started = total - completed - failed;
            let path = escape_control_characters(&item.path().to_string_lossy());
            let partial_removal_note = if item.item_type() == ItemType::Directory {
                "; the failed recursive directory removal may already have removed descendants"
            } else {
                ""
            };
            let summary = format!(
                "Deletion stopped: {completed} completed, {failed} failed, and {not_started} not started of {total} top-level operations; failed target: {path}{partial_removal_note}."
            );
            let context = match report(&summary) {
                Ok(()) => format!("Failed to remove {path}"),
                Err(report_error) => format!(
                    "Failed to remove {path}; also failed to write the deletion failure report: {report_error}. {summary}"
                ),
            };
            return Err(anyhow::Error::new(deletion_error).context(context));
        }
    }

    Ok(())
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

fn remove_item(item: &PlannedItem) -> std::io::Result<()> {
    match item.item_type() {
        ItemType::Directory => fs::remove_dir_all(item.path()),
        ItemType::File | ItemType::Symlink => remove_file_or_directory_link(item.path()),
    }
}

#[cfg(windows)]
fn remove_file_or_directory_link(path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::FileTypeExt;

    let file_type = fs::symlink_metadata(path)?.file_type();
    if file_type.is_dir() || file_type.is_symlink_dir() {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn remove_file_or_directory_link(path: &Path) -> std::io::Result<()> {
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::{
        Args, execute_deletions, exit_code_for_error, run_with_plan_builder,
        run_with_plan_builder_and_remover,
    };
    use assert_fs::prelude::*;
    use clap::Parser;
    use remove_except::{PlanOptions, build_plan_with_options};
    use std::io::{self, Write};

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
                assert_eq!(exit_code_for_error(&error), super::EXIT_RUNTIME_ERROR);
                assert!(output.is_empty(), "{format} {mode:?}");
                temp.child("keep.txt").assert("keep");
                temp.child("remove.txt").assert("remove");
            }
        }
    }

    #[test]
    fn deletion_failure_reports_top_level_operation_counts_and_stops() {
        for failing_index in [0, 1, 2] {
            let temp = assert_fs::TempDir::new().unwrap();
            temp.child("keep.txt").write_str("keep").unwrap();
            for name in ["a-remove.txt", "b-remove.txt", "c-remove.txt"] {
                temp.child(name).write_str("remove").unwrap();
            }
            let plan = build_plan_with_options(
                temp.path(),
                &["keep.txt".to_owned()],
                &PlanOptions::default(),
            )
            .unwrap();
            assert_eq!(plan.delete_roots().len(), 3);

            let mut attempted = Vec::new();
            let mut report = Vec::new();
            let error = execute_deletions(
                plan.delete_roots(),
                |summary| writeln!(report, "{summary}"),
                |item| {
                    let name = item
                        .path()
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    attempted.push(name);
                    if attempted.len() - 1 == failing_index {
                        Err(io::Error::other("injected deletion failure"))
                    } else {
                        Ok(())
                    }
                },
            )
            .unwrap_err();

            let expected_completed = failing_index;
            let expected_not_started = 2 - failing_index;
            let report = String::from_utf8(report).unwrap();
            assert!(report.contains(&format!(
                "{expected_completed} completed, 1 failed, and {expected_not_started} not started of 3 top-level operations"
            )));
            assert_eq!(attempted.len(), failing_index + 1);
            assert!(error.to_string().contains(&attempted[failing_index]));
            assert!(
                error
                    .chain()
                    .any(|cause| cause.to_string() == "injected deletion failure")
            );
            for name in ["a-remove.txt", "b-remove.txt", "c-remove.txt"] {
                temp.child(name).assert("remove");
            }
        }
    }

    #[test]
    fn failed_recursive_removal_warns_that_descendants_may_be_partly_removed() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove/nested/item.txt")
            .write_str("remove")
            .unwrap();
        let plan = build_plan_with_options(
            temp.path(),
            &["keep.txt".to_owned()],
            &PlanOptions::default(),
        )
        .unwrap();
        assert_eq!(plan.delete_roots().len(), 1);

        let mut report = Vec::new();
        execute_deletions(
            plan.delete_roots(),
            |summary| writeln!(report, "{summary}"),
            |_| Err(io::Error::other("injected recursive deletion failure")),
        )
        .unwrap_err();

        let report = String::from_utf8(report).unwrap();
        assert!(
            report.contains(
                "failed recursive directory removal may already have removed descendants"
            )
        );
        assert!(!report.contains("descendants removed:"));
        temp.child("remove/nested/item.txt").assert("remove");
    }

    #[test]
    fn failure_report_write_error_does_not_hide_deletion_error() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let plan = build_plan_with_options(
            temp.path(),
            &["keep.txt".to_owned()],
            &PlanOptions::default(),
        )
        .unwrap();
        let error = execute_deletions(
            plan.delete_roots(),
            |_| Err(io::Error::other("injected report write failure")),
            |_| Err(io::Error::other("original deletion failure")),
        )
        .unwrap_err();

        let full_error = format!("{error:#}");
        assert!(full_error.contains("Failed to remove"));
        assert!(full_error.contains("injected report write failure"));
        assert!(
            error
                .chain()
                .any(|cause| cause.to_string() == "original deletion failure")
        );
        temp.child("remove.txt").assert("remove");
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

            assert_eq!(exit_code_for_error(&error), super::EXIT_RUNTIME_ERROR);
            assert!(
                error
                    .chain()
                    .any(|cause| cause.to_string() == "injected CLI deletion failure")
            );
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
}
