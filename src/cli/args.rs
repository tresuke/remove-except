use std::path::PathBuf;

use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};

use super::completion::CompletionShell;
use super::help::{
    HELP_STYLES, detected_help_width, help_command, invoked_binary_name, long_help_details,
};

const MAX_PATTERN_FILES: usize = 256;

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
pub(super) struct Args {
    #[arg(
        long,
        value_name = "PATH",
        help_heading = "Selection",
        help = "Processing root (default: current directory at startup)"
    )]
    pub(super) root: Option<PathBuf>,

    #[arg(
        short = 'n',
        long,
        help_heading = "Execution and safety",
        help = "Show the plan without confirmation or deletion"
    )]
    pub(super) dry_run: bool,

    #[arg(
        short = 'f',
        long,
        help_heading = "Execution and safety",
        help = "Skip the confirmation prompt, not validation or safety guards",
        long_help = "Skip the confirmation prompt, not validation or safety guards."
    )]
    pub(super) force: bool,

    #[arg(
        long,
        help_heading = "Selection",
        help = "Also read keep patterns from standard input, one per line",
        long_help = concat!(
            "Also read keep patterns from standard input, one UTF-8 ",
            "pattern per line (LF or CRLF). A leading BOM is removed, ",
            "empty lines are ignored, other whitespace is kept, and # ",
            "has no special meaning. Patterns from arguments, files, and ",
            "standard input use OR semantics. Invalid UTF-8 or NUL ",
            "characters (for example, UTF-16 input) are rejected. When ",
            "confirmation is required, read it from the controlling ",
            "terminal; without one, nothing is deleted. --force skips ",
            "confirmation."
        )
    )]
    pub(super) patterns_from_stdin: bool,

    #[arg(
        long,
        value_name = "PATH",
        action = clap::ArgAction::Append,
        help_heading = "Selection",
        help = "Read keep patterns from a regular file (repeatable; 1 MiB cumulative limit)",
        long_help = concat!(
            "Read keep patterns from a regular file. May be specified up ",
            "to 256 times; all files share a 1 MiB raw-byte limit. Input ",
            "is UTF-8, one pattern per line (LF or CRLF). One leading BOM ",
            "is removed; empty lines are ignored, and other whitespace ",
            "and # are literal. A missing, inaccessible, or non-regular ",
            "file, invalid content, or exceeding a limit exits with exit code 2; ",
            "an I/O failure while reading after opening or inspecting the ",
            "opened handle exits with exit code 1. ",
            "Input paths are relative to the startup directory, while patterns ",
            "are relative to the processing root. Symlinks to regular ",
            "files are accepted. A warning is shown if the file name or ",
            "its resolved target is in the deletion plan, but deletion ",
            "is not prevented. On Windows, opening some replaced, network, ",
            "or special-device paths may wait; no timeout is provided."
        )
    )]
    pub(super) patterns_file: Vec<PathBuf>,

    #[arg(
        long,
        value_name = "FILE",
        action = clap::ArgAction::Append,
        help_heading = "Execution and safety",
        help = "Compare a saved schema 2 plan with the current plan (requires --dry-run; 16 MiB limit)",
        long_help = concat!(
            "Compare a saved schema 2 plan with a plan rebuilt from the ",
            "current arguments. Requires --dry-run and may be specified ",
            "once. The file is limited to 16 MiB and duplicate JSON ",
            "object keys are rejected at every depth. Its selection and ",
            "paths are used only for comparison; current keep conditions ",
            "are still required. Saved values never supply keep ",
            "conditions or deletion targets. A plan comparison is not a ",
            "filesystem snapshot or object-identity guarantee. A warning ",
            "is shown if this file is itself in the deletion plan. Do not ",
            "redirect stdout to this same file."
        )
    )]
    pub(super) verify_plan: Vec<PathBuf>,

    #[arg(
        long,
        help_heading = "Execution and safety",
        help = "Reject deletion unless at least one item directly matches all keep conditions",
        long_help = "Reject deletion when the direct keep-match count is zero, including when there are no deletion targets."
    )]
    pub(super) require_match: bool,

    #[arg(
        long,
        value_name = "N",
        value_parser = parse_delete_item_limit,
        action = clap::ArgAction::Append,
        help_heading = "Execution and safety",
        help = "Reject deletion when more than N items, including descendants, would be deleted",
        long_help = "Reject deletion when delete_items contains more than N items; directory descendants count."
    )]
    pub(super) max_delete_items: Vec<u64>,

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
    pub(super) modified_since: Option<String>,

    #[arg(
        long,
        value_name = "DATE_TIME",
        help_heading = "Selection",
        help = "Modification-time upper bound, exclusive"
    )]
    pub(super) modified_before: Option<String>,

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
    pub(super) size_at_least: Option<u64>,

    #[arg(
        long,
        value_name = "BYTES",
        value_parser = parse_size_bound,
        help_heading = "Selection",
        help = "Logical file-size upper bound in bytes, exclusive",
        long_help = "Logical file-size upper bound in bytes, exclusive; 0 is invalid."
    )]
    pub(super) size_below: Option<u64>,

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
            "without changing schema_version. --verify-plan compares ",
            "a schema 2 file with the plan rebuilt from current arguments; ",
            "it requires --dry-run, writes comparison results and status ",
            "notifications to stderr, and leaves this JSON object unchanged."
        )
    )]
    pub(super) format: OutputFormat,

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
    pub(super) pager: PagerMode,

    #[arg(
        long,
        value_enum,
        value_name = "SECTION",
        help_heading = "Output",
        help = "Show counts instead of paths for keep, delete, or both"
    )]
    pub(super) summary: Option<SummarySection>,

    #[arg(
        long,
        value_enum,
        value_name = "LAYOUT",
        help_heading = "Output",
        help = "Display paths as a tree or a flat list [default: tree]"
    )]
    pub(super) layout: Option<Layout>,

    #[arg(
        long,
        help_heading = "Output",
        help = "Sort flat output by item type, then relative path (requires --layout flat)",
        long_help = "Sort flat output by item type, then relative path (requires --layout flat)."
    )]
    pub(super) sort_by_type: bool,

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
    pub(super) generate_completion: Option<CompletionShell>,

    #[arg(
        required_unless_present_any = [
            "patterns_from_stdin",
            "patterns_file",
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
    pub(super) patterns: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(super) enum OutputFormat {
    Human,
    Json,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(super) enum PagerMode {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(super) enum Layout {
    Tree,
    Flat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(super) enum SummarySection {
    Keep,
    Delete,
    Both,
}

pub(super) fn parse() -> Result<Args, clap::Error> {
    let binary_name = invoked_binary_name();
    let matches = help_command(detected_help_width(), &binary_name).try_get_matches()?;
    Args::from_arg_matches(&matches)
}

pub(super) fn validate_option_combinations(args: &Args) -> Result<(), clap::Error> {
    if args.patterns_file.len() > MAX_PATTERN_FILES {
        return Err(Args::command().error(
            clap::error::ErrorKind::ArgumentConflict,
            "--patterns-file can be specified at most 256 times",
        ));
    }
    if args.verify_plan.len() > 1 {
        return Err(Args::command().error(
            clap::error::ErrorKind::ArgumentConflict,
            "--verify-plan can be specified only once",
        ));
    }
    if !args.verify_plan.is_empty() && !args.dry_run {
        return Err(Args::command().error(
            clap::error::ErrorKind::ArgumentConflict,
            "--verify-plan requires --dry-run",
        ));
    }
    if args.max_delete_items.len() > 1 {
        return Err(Args::command().error(
            clap::error::ErrorKind::ArgumentConflict,
            "--max-delete-items can be specified only once",
        ));
    }
    if args.pager == PagerMode::Always && (args.format == OutputFormat::Json || args.force) {
        return Err(Args::command().error(
            clap::error::ErrorKind::ArgumentConflict,
            "--pager always cannot be used with --format json or --force",
        ));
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
        return Err(Args::command().error(clap::error::ErrorKind::ArgumentConflict, message));
    }
    if args.sort_by_type && args.layout != Some(Layout::Flat) {
        return Err(Args::command().error(
            clap::error::ErrorKind::MissingRequiredArgument,
            "--sort-by-type requires --layout flat",
        ));
    }
    Ok(())
}

fn parse_size_bound(value: &str) -> std::result::Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("expected an unsigned decimal byte count".to_owned());
    }
    value
        .parse()
        .map_err(|_| "byte count is outside the supported u64 range".to_owned())
}

fn parse_delete_item_limit(value: &str) -> std::result::Result<u64, String> {
    if value.is_empty() || !value.as_bytes().iter().all(|byte| byte.is_ascii_digit()) {
        return Err("Expected an ASCII decimal integer".to_owned());
    }
    value
        .parse::<u64>()
        .map_err(|_| "Delete-item limit must be in the u64 range".to_owned())
}
