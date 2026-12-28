# remove-except

[English](README.md) | [日本語](README.ja.md)

Have you ever wanted to keep only a few items among many files in a directory and remove everything else, including items in nested directories? I have. Of course, a script can do that. But I thought it would be more convenient to have a command that only requires the paths or patterns to keep. That is why I made `remove-except`.

`remove-except` keeps items selected by paths or glob patterns, modification times, and file sizes, and deletes the other items under the selected directory.

**Read by task:** [Install and verify a release](docs/install.md) · [Write keep rules and review output](docs/usage.md) · [Use files, stdin, or JSON](docs/automation.md) · [Understand upgrades](docs/compatibility.md)

These guides describe the source revision or package containing them and may differ from other releases. The published `v0.9.0` crate and binary archives do not include `docs/`; packages built from releases that include these guides contain `docs/` beside the README, so these relative links work after extraction. On crates.io, relative links may lead to the repository's default branch rather than the selected version; for version-specific instructions, use the guides from the extracted package or the README from the selected release tag. `cargo install` installs the executable only and does not place the guides alongside it.

## Safety Notice

This tool permanently deletes files and directories.

- Back up important data. Before deleting, run `--dry-run` without `--summary` and review the displayed root, every kept item, and every deletion target. A summary omits paths.
- With `--root`, verify that the displayed processing root is the intended directory. A filesystem's top-level directory cannot be selected.
- If no item directly matches all keep conditions, everything under the root becomes a deletion target. Patterns use OR semantics; every supplied time and size bound must also match. `--force` skips confirmation only and cannot bypass validation or safety guards.
- With modification-time or file-size conditions, explicitly named links and empty directories may still become deletion targets.
- When passing patterns through `--patterns-from-stdin`, use a full dry-run to check the generated patterns and deletion targets.
- Traversal uses directory handles in proportion to nesting depth. Reaching the operating system's per-process resource limit fails planning before preview or deletion.
- A plan is not a filesystem snapshot and cannot prevent changes after planning. Recursive deletion may include items added beneath a deletion-target directory after the preview.

## Installation

Install a pinned published version with Rust 1.88 or later; replace `X.Y.Z` with a published version:

```sh
VERSION=X.Y.Z
cargo install remove-except --version "=$VERSION" --locked
```

For prebuilt binaries, source installation, SHA-256 verification, and build provenance, see [Install and verify a release](docs/install.md). Verify an archive before extracting or running it.

## Quick Start

Positional arguments are paths or glob patterns to keep. First, display the complete plan without deleting:

```sh
remove-except --root work --dry-run 'docs/**'
```

Do not add `--summary` when reviewing the plan: it hides paths. Confirm the displayed root, all kept items, and every deletion target before running without `--dry-run`.

## Options

The command syntax is `remove-except [OPTIONS] [KEEP_PATTERN]...`. At least one keep pattern, modification-time bound, or file-size bound is required. Patterns from positional arguments, files, and stdin use OR semantics; every active time/size bound also applies.

| Option | Description |
| --- | --- |
| `[KEEP_PATTERN]...` | Paths or glob patterns to keep. Optional when a pattern file, stdin, or time/size bound is supplied. |
| `--root <PATH>` | Selects the processing root; defaults to the startup current directory. |
| `-n`, `--dry-run` | Displays kept items and deletion targets without deleting. |
| `-f`, `--force` | Skips the confirmation prompt only; does not skip validation or safety guards. |
| `--patterns-file <PATH>` | Reads patterns from a regular file; repeatable up to 256 times with a 1 MiB cumulative raw-byte limit. |
| `--patterns-from-stdin` | Reads keep patterns from stdin, one per line. |
| `--require-match` | Rejects a normal/force plan with zero direct keep matches, even if it has no deletion targets. |
| `--max-delete-items <N>` | Limits all deletion targets, including descendants. |
| `--modified-since <DATE_TIME>` | Inclusive modification-time lower bound. |
| `--modified-before <DATE_TIME>` | Exclusive modification-time upper bound. |
| `--size-at-least <BYTES>` | Inclusive logical file-size lower bound. |
| `--size-below <BYTES>` | Exclusive logical file-size upper bound. |
| `--format <FORMAT>` | Output format: `human` (default) or `json`. |
| `--verify-plan <FILE>` | With `--dry-run`, compares the current plan with a saved schema 2 plan. |
| `--pager <MODE>` | Built-in viewer: `auto` (default), `always`, or `never`. `always` conflicts with JSON and `--force`. |
| `--layout <LAYOUT>` | Human output layout: `tree` (default) or `flat`. |
| `--sort-by-type` | Flat layout only; sorts Directory, File, then Symlink. |
| `--summary <SECTION>` | Shows counts for `keep`, `delete`, or `both` instead of selected paths. |
| `--generate-completion <SHELL>` | Writes a static `bash` or `powershell` completion script to stdout. |
| `-h`, `--help` | Displays help. |
| `-V`, `--version` | Displays the version. |

`--summary`, `--layout`, and `--sort-by-type` are human-output options and cannot be combined with `--format json`.

## Safety Essentials

### Keep matching and no matches

Patterns use OR semantics. Every active modification-time and file-size bound is combined with AND. With time or size conditions, only regular files directly match; links and empty directories may remain deletion targets. A literal directory pattern does not bypass those filters.

If there are no direct keep matches, every item beneath the root is a deletion target. `--require-match` rejects a zero-match plan even when there are no deletion targets. `--max-delete-items <N>` counts `delete_items`, including descendants, not just top-level `delete_roots`. Both guards apply together and cannot be bypassed with `--force`.

Normal and force runs reject guard violations before human preview, viewer, confirmation, or deletion and exit `3`. A dry-run still displays violations; a violation alone does not change its exit code. For JSON details and automation outcomes, see the [automation guide](docs/automation.md).

### Confirmation

When confirmation is required, the tool displays both kept items and deletion targets, then reads a whole line. Only a newline-terminated `y` or `yes` (case-insensitive, surrounding whitespace ignored) confirms. `n`, Enter, any other answer, EOF, and an unterminated answer at EOF cancel; the default is No. A single keypress never confirms.

With `--patterns-from-stdin`, confirmation comes only from the controlling terminal (`CONIN$` on Windows or `/dev/tty` on Ubuntu), never from consumed stdin. If no terminal is available, nothing is deleted and the command exits `3`.

## JSON Output

`--format json` writes exactly one pre-deletion plan object to stdout using `schema_version: 2`. The object includes `root`, `direct_match_count`, `guards`, `guard_violations`, `selection`, `keep_items`, `delete_items`, and `delete_roots`. Size bounds are JSON integers; JavaScript `Number` cannot precisely represent all integers above `Number.MAX_SAFE_INTEGER` (2^53−1).

The complete schema, guard behavior, examples, and compatibility rules are in the [JSON and saved-plan automation guide](docs/automation.md). JSON is a pre-deletion plan, not an execution result.

## Plan Verification

`--verify-plan <FILE>` requires `--dry-run`, compares a saved schema 2 plan with a plan rebuilt from current inputs, and exits `3` for differences. Saved paths and conditions never become current keep/delete rules. A matching plan is not a filesystem snapshot or authorization to delete. See the [automation guide](docs/automation.md).

## Exit Codes

| Code | Meaning |
| --- | --- |
| `0` | Plan shown, deletion completed (including no targets), completion generated, or help/version shown. |
| `1` | Runtime, scan/metadata, deletion, non-Unicode path, viewer/terminal, or output error. |
| `2` | Invalid arguments, stdin or plan input, root, patterns, modification times, or sizes. |
| `3` | Nothing deleted because verification differed, viewing/confirmation was cancelled or unavailable, or a normal/force safety guard rejected the plan. |

A dry-run guard violation alone does not change the exit code: successful display exits `0`, viewer cancellation exits `3`, and viewer startup/terminal errors exit `1`.

## Versioning and Compatibility

Changes in published releases may affect keep/delete results, confirmation, or automation. After every upgrade, inspect the complete plan with `--dry-run` and without `--summary`.

- `v0.7.0` changed character-class separator matching and added ASCII POSIX classes; older glob patterns may select different items.
- `v0.7.2` corrected ambiguous time-boundary handling. `v0.8.0` corrected some timezone conversions and clarified traversal/resource-limit behavior; time-filter results may change.
- `v0.6.0` added optional size filters and safety guards; `v0.5.1` added time filters and JSON schema 2.
- `v0.4.0` rejects non-Unicode paths before output/deletion and fixed acceptance of unterminated affirmative answers. `v0.3.0` changed glob classification, confirmation flow, cancellation exit code, and added the viewer/stdin/JSON features.

See the [full compatibility history](docs/compatibility.md). A patch release can change deletion results when it restores documented behavior or fixes a bug.

## License

This project is dual-licensed. You may choose either `LICENSE-MIT` or `LICENSE-APACHE`. Dependencies are covered by their respective licenses.

## Developer Documentation

For development instructions, see the [Development Guide (Japanese, primary)](https://github.com/tresuke/remove-except/blob/main/DEVELOPMENT.ja.md) or its [English translation](https://github.com/tresuke/remove-except/blob/main/DEVELOPMENT.md).

Some automated tests require symbolic-link creation and fail if it is unavailable. On Windows, this may require Developer Mode or administrator privileges.

The [API documentation for the latest published version](https://docs.rs/remove-except/latest/remove_except/) is available on docs.rs. The development API may differ from the published API.
