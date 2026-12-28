# Automation and Machine-readable Plans

[English](automation.md) | [日本語](automation.ja.md)

[README](../README.md) | [Installation](install.md) | [Usage](usage.md) | [Automation](automation.md) | [Compatibility](compatibility.md)

This guide describes pattern-file/stdin input, JSON output, and saved-plan comparison for scripts. The detailed integration contract lives here; the README provides a short overview and safety reminders. It describes the source revision or release package containing it.

## Read patterns from a file

Use `--patterns-file <PATH>` one or more times. It accepts up to 256 file specifications and 1 MiB of cumulative raw file data. BOMs, line endings, and empty lines count toward the byte limit. An empty file is allowed, including when no byte budget remains; repeating a path reads and counts it again.

```sh
remove-except --root work --dry-run --patterns-file keep-list.txt
```

The file path is resolved from the startup current directory; patterns inside it are relative to the processing root. Ambiguous Windows drive-relative paths such as `C:keep.txt` are rejected. Each input uses UTF-8, LF or CRLF, and at most one leading BOM. Completely empty lines are ignored; all other whitespace and `#` characters are literal. Invalid UTF-8 or NUL is rejected with a line number. BOM-less UTF-16 is not detected if its bytes happen to form valid UTF-8.

The input must resolve to a regular file. Symlinks and Windows junctions resolving to regular files are accepted; directories, FIFOs, Windows devices such as `NUL` and `CON`, named pipes, and other special files are rejected. Unix opens non-blockingly and validates the opened handle. Windows validates the opened handle type and metadata, but replacement between checks, network filesystems, or special devices may still block during open; no timeout is provided.

An inaccessible or non-regular input, invalid UTF-8, NUL, or a limit violation exits `2`. An I/O error after opening, or an opened-handle inspection failure, exits `1`.

Patterns from positional arguments, files, and stdin combine with OR semantics. JSON lists them in that order, with files in command-line order. After planning, the program warns on stderr if a pattern file's name or resolved target is itself in `delete_items`. Names and targets are checked independently, including targets reached through an outside symlink. The warning does not keep the file or stop deletion; `--force` can still delete it. Alias detection is best-effort and does not guarantee detection of hard links, bind mounts, Windows short names, or filesystem-specific case rules. Review the warning and full dry-run before confirming. With the viewer, input summaries and warnings appear after viewing or cancellation; in JSON mode, after the JSON object. At most the first 10 paths/warnings are shown, with omitted counts; each input-derived diagnostic is limited to 200 graphemes and 512 source bytes before escaping.

## Read patterns from standard input

With `--patterns-from-stdin`, standard input supplies one pattern per line.

- Input must be UTF-8. Invalid UTF-8 or a NUL reports its line number and exits `2`. One leading BOM is removed. BOM-less UTF-16 is not generally detected; bytes without NUL may be interpreted as different valid UTF-8 text.
- LF and CRLF line endings are accepted. Only a CR that is part of CRLF is removed. Other whitespace is preserved, including a CR at the end of an unterminated final line.
- Completely empty lines are ignored; whitespace-only lines are patterns. There is no comment syntax, including for `#`.
- Each line is a path or glob, not a literal filename. Names containing glob characters (`*`, `?`, `[`, `{`, `}`, and `\` on Ubuntu) may match other items or fail as invalid globs. A directory name containing glob characters does not keep its contents.
- Positional, file, and stdin patterns combine with OR. At least one pattern, modification-time bound, or file-size bound must remain.
- NUL-delimited input is not supported. Filenames containing newlines cannot be passed as patterns.

If stdin is interactive, patterns can be entered one per line. The command writes a note to stderr explaining that it is waiting and how to finish: Ctrl+D on Ubuntu, or Ctrl+Z followed by Enter on Windows.

Since stdin is consumed by patterns, a required confirmation is read from the controlling terminal (`CONIN$` on Windows or `/dev/tty` on Ubuntu), never from stdin. If no terminal is available, nothing is deleted and the command exits `3`. `--force` skips confirmation only; review a full dry-run first. Without `--patterns-from-stdin` and without the built-in viewer, confirmation is read from stdin as usual.

Bash example (tracked Git files plus `.git`):

```bash
git -c core.quotePath=false ls-files | remove-except --dry-run --patterns-from-stdin .git
```

`git ls-files` omits `.git` itself, so the positional `.git` pattern is required. Untracked and ignored files become deletion targets. Use this example unchanged only if tracked names contain no newlines, tabs, `"`, `\`, or glob characters: even with `core.quotePath=false`, Git quotes some such names, and glob characters may match other items. Always review the full dry-run.

PowerShell example:

```powershell
Get-Content -Encoding UTF8 .\keep-list.txt | remove-except --root work --dry-run --patterns-from-stdin '*.md'
```

Use UTF-8 for PowerShell text exchange. In Windows PowerShell 5.1, `$OutputEncoding` defaults to ASCII; in PowerShell 7 and later it defaults to UTF-8 unless changed. To configure sending patterns and reading JSON output:

```powershell
$utf8 = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = $utf8
[Console]::OutputEncoding = $utf8
```

`$OutputEncoding` controls text sent to external commands; `[Console]::OutputEncoding` controls how external output is read as strings.

## JSON output (schema 2)

`--format json` writes exactly one pre-deletion plan object to stdout. Status labels, legends, colors, warnings, prompts, and execution messages are not part of that object; they go to stderr. Serialize the complete plan before acting on it. JSON does not use the viewer.

```json
{
  "schema_version": 2,
  "root": "/home/user/work",
  "direct_match_count": 1,
  "guards": { "require_match": false, "max_delete_items": null },
  "guard_violations": [],
  "selection": {
    "patterns": ["keep.txt"],
    "modified_since": null,
    "modified_before": null,
    "size_at_least": null,
    "size_below": null
  },
  "keep_items": [{ "relative_path": "keep.txt", "type": "file" }],
  "delete_items": [
    { "relative_path": "old", "type": "directory" },
    { "relative_path": "old/a.log", "type": "file" }
  ],
  "delete_roots": [{ "relative_path": "old", "type": "directory" }]
}
```

| Field | Contract |
| --- | --- |
| `schema_version` | JSON format version, currently `2`. |
| `root` | Normalized absolute processing root in native OS notation; Windows may use `\\?\`. |
| `direct_match_count` | Number of items directly matching all keep conditions. Zero means all items under the root are deletion targets. |
| `guards` | Settings: `require_match` defaults to `false`; `max_delete_items` defaults to `null`. |
| `guard_violations` | Violated guard names, or `[]`. |
| `selection` | Input-order `patterns`; UTC second-precision `modified_since` and `modified_before`; integer-byte `size_at_least` and `size_below`. Unspecified bounds are `null`. |
| `keep_items` | Direct matches and their required ancestor directories. |
| `delete_items` | Every deletion target. |
| `delete_roots` | Top-level items passed to deletion; descendants are not repeated here. |

Each item has a `/`-separated `relative_path` and a `type` of `directory`, `file`, or `symlink`. Arrays are sorted by relative path. If any path is not representable as Unicode, no JSON is written, nothing is deleted, and the CLI exits `1`. JSON size bounds are integers; JavaScript `Number` cannot precisely represent all values above `Number.MAX_SAFE_INTEGER` (2^53−1), so use arbitrary-precision integers when needed.

Schema 2 generalizes `direct_match_count` to all keep conditions. Consumers that require schema 1 must update. Fields may be added without changing `schema_version`; ignore unknown fields. `guards` and `guard_violations` are always present. Published v0.5.1 also uses schema 2 but omits guard and file-size fields; see the [v0.5.1 JSON specification](https://github.com/tresuke/remove-except/blob/v0.5.1/README.md#json-output).

Guard behavior, absent other argument/runtime errors:

| Run | Guard violation |
| --- | --- |
| `--dry-run`, including with `--force` | Prints the plan and violations; does not delete. A violation alone does not change successful exit code `0`. |
| Normal run | Prints the plan and violations, skips confirmation and deletion, exits `3`. If guards pass and targets exist, it asks for confirmation. |
| `--force` without `--dry-run` | Prints the plan and violations, skips deletion, exits `3`. If guards pass, deletes without prompting. |

`--summary`, `--layout`, and `--sort-by-type` are human-output options and conflict with JSON (exit `2`). `--pager always` also conflicts with JSON (exit `2`). `--verify-plan` writes comparison results to stderr after viewing; stdout remains the ordinary current plan.

Examples:

```bash
remove-except --root work --dry-run --format json '**/*.md' | jq -r '.delete_items[].relative_path'
```

```powershell
$plan = remove-except --root work --dry-run --format json '**/*.md' | ConvertFrom-Json
$plan.delete_items | Where-Object type -eq 'file' | ForEach-Object relative_path
```

## Verify a saved plan

`--verify-plan <FILE>` requires `--dry-run` and may be specified once. It reads a schema 2 JSON plan up to 16 MiB, checks required keys, types, and item-list consistency, and rejects duplicate object keys at every depth, including ignored fields. Unknown keys in `selection` are rejected; duplicate-free unknown top-level and item fields are ignored. Invalid/missing input exits `2`; opened-handle inspection or read I/O failure exits `1`.

The saved `root` must be non-empty and contain no NUL. Item arrays must be sorted by UTF-8 byte order. Item paths must be non-empty relative paths with no absolute path, `.`, `..`, empty component, or NUL. Windows item paths use `/`, not backslashes. UTC time boundaries use canonical second-precision `Z` notation and the supported range; empty or reversed time/size ranges and `size_below: 0` are rejected.

For compatibility, saved plans from published v0.5.1 may omit size-bound keys and guard fields. If present, `guards.require_match` must be boolean, `guards.max_delete_items` a non-negative integer or explicit `null`, and `guard_violations` an array of strings.

The saved plan is only a comparison baseline. The current plan is rebuilt from current positional patterns, pattern files, stdin, and time/size bounds. Saved selection values and paths never become keep conditions or deletion targets. Comparison covers root, selection, direct-match count, and item membership/type/delete-root membership. Patterns are compared as a set, ignoring order and duplicates; guards are not compared. A match exits `0`; differences exit `3`. Viewer cancellation also exits `3`; output and terminal errors take precedence and exit `1`.

Difference reports include added/removed deletion-root counts and up to 10 newly targeted examples in UTF-8 byte order, with an omitted count. Examples indicate KEEP-to-DELETE transitions, type changes, or entries present only in the current plan.

Results are written to stderr after the viewer closes. Stdout remains the ordinary current plan, including the JSON object when requested. Status notifications are also emitted without `--verify-plan`; in human mode they go to stdout, and in JSON mode to stderr. A required write failure before deletion exits `1` and prevents confirmation/deletion. A completion-message failure after deletion exits `1` but cannot undo completed deletions.

The saved file's name and resolved target are checked against current `delete_items` after pattern-file warnings. A warning does not keep the file or stop deletion. Save plans outside the processing root where possible. Do not redirect stdout to the same file passed to `--verify-plan`; the shell may truncate it before reading.

Verification is not a filesystem snapshot or object-identity guarantee. It does not compare contents, file IDs, individual sizes/mtimes, or changes made after comparison. Items added beneath a deletion-root directory may still be removed recursively; `type: file` does not distinguish regular and special files. A matching saved plan does not authorize deletion: review the current full plan with `--dry-run` and without `--summary`.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Plan shown, deletion completed (including no targets), completion script generated, or help/version shown. |
| `1` | Runtime error: scan/metadata, input read after opening or handle inspection, time-zone detection, deletion, non-Unicode path, viewer/terminal/output/notification, or completion-script output. |
| `2` | Invalid arguments, stdin, pattern-file or verification-plan input, root, patterns, modification times, or sizes. Includes inaccessible/non-regular files, malformed plans, duplicate JSON keys, and the 16 MiB limit. |
| `3` | Nothing deleted because verification differed, viewing/confirmation was cancelled, no confirmation terminal was available, or a normal/force safety guard rejected the plan. |

A dry-run guard violation alone does not change the exit code: successful JSON/human display exits `0`, viewer cancellation exits `3`, and viewer startup/terminal errors exit `1`.

If deletion fails, the report gives completed, failed, and not-started top-level deletion-operation counts when it can be written. These count `delete_roots` operations, not descendants. A recursive directory removal may already have removed some descendants; previous work is not rolled back.
