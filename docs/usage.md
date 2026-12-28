# Usage, Matching, and Safety

[English](usage.md) | [日本語](usage.ja.md)

[README](../README.md) | [Installation](install.md) | [Usage](usage.md) | [Automation](automation.md) | [Compatibility](compatibility.md)

This guide is the detailed behavior reference for selecting, previewing, and deleting items. It describes the source revision or release package containing it. For input/JSON automation see [Automation](automation.md); for migration notes see [Compatibility](compatibility.md).

## Start with a complete dry-run

Positional arguments are paths or glob patterns to keep. At least one keep pattern, modification-time bound, or file-size bound is required. Patterns from all input sources use OR semantics; every active time and size range is combined with AND.

```sh
remove-except --root work --dry-run 'docs/**'
```

Do not add `--summary` when reviewing a plan: summaries omit paths. Confirm that the displayed root, all kept items, and every deletion target are intended. If no item directly matches all keep conditions, every item beneath the root is a deletion target. The plan is not a filesystem snapshot and cannot prevent changes between planning, review, and deletion.

`--root` selects the processing root and defaults to the startup current directory. Relative roots are resolved from that startup directory. The root itself is never listed or deleted. Filesystem roots and Windows drive-relative roots are rejected.

## How keep conditions combine

- Multiple patterns combine with OR: an item matches the pattern condition if it matches any pattern.
- If supplied, every modification-time bound and every file-size bound must also match (AND).
- With a time or size filter, only regular files directly match. Links, directories, and special files do not. Required ancestor directories of matched files are kept.
- A pattern nonmatch does not require metadata and is normally a deletion target, except when the item is a required ancestor. A literal directory pattern does not bypass a time or size filter.
- Without time or size filters, files, directories, and symlinks can directly match. A glob match keeps the matched item and its ancestors, not unmatched descendants. A literal directory path keeps the directory and all its contents. `.` and `./` keep everything under the root.
- The root is never included in the removal plan.

## Paths and processing scope

Relative patterns are resolved from the processing root. Absolute patterns are accepted only within it and are compared after resolving root symlinks and similar indirections. If the root or startup directory passes through a link, an absolute pattern written through the link path is treated as outside; use a relative pattern.

Relative patterns normalize `.` components and repeated separators. For absolute patterns, normalization applies after the matching root prefix; the prefix itself is not normalized. Windows converts `\` to `/` before matching; on Ubuntu, `\` is a glob escape, not a path separator. Empty patterns, paths containing a `..` component, paths escaping the root, and ambiguous Windows drive-relative paths such as `C:folder` are rejected. Leading/trailing whitespace is part of a name; quote patterns containing spaces.

The selected root symlink is resolved to its target. Child symlinks are not followed: each is one item, and deleting it removes only the link. Windows uses Unicode simple case folding (non-Turkic); Ubuntu is case-sensitive. Windows treats `ä`/`Ä` and `ß`/`ẞ` as equal, but not `ß`/`SS`. Per-directory NTFS case-sensitivity settings are ignored. Supported platforms are Windows and Ubuntu.

The normalized root and every scanned entry path must be representable as Unicode. Invalid UTF-8 names on Ubuntu or unpaired surrogates on Windows fail planning with exit code `1` before any stdout or deletion, even for kept entries and with JSON, summaries, dry-run, or force. Child symlink targets are not checked. A valid U+FFFD replacement character is supported.

## Glob patterns

Quote patterns so the shell does not expand them before `remove-except` runs.

| Pattern | Meaning |
| --- | --- |
| `*.md` | `.md` items directly under the processing root; `*` does not cross `/`. |
| `**/*.md` | `.md` items at the root or in nested directories; `**/` matches zero or more levels. |
| `reports/report?.csv` | `?` matches one Unicode scalar value except `/`. |
| `reports/report[12].csv` | `[]` matches one listed Unicode scalar value except `/`. |
| `reports/report[[:digit:]].csv` | POSIX `[:digit:]` matches one ASCII digit. |

`?` and character classes match Unicode scalar values, not bytes or user-perceived graphemes. A base character followed by combining marks takes multiple `?` wildcards. Character classes never match `/`, even when it is listed or included by a negation or range. POSIX classes use ASCII definitions independent of locale: `alnum`, `alpha`, `blank`, `cntrl`, `digit`, `graph`, `lower`, `print`, `punct`, `space`, `upper`, and `xdigit`. Windows also uses its Unicode simple case folding.

Brace alternation `{a,b}` can nest up to 100 levels; deeper patterns are invalid (exit code `2`). The glob syntax characters are `*`, `?`, `[`, `{`, and `}`; on Ubuntu `\` is also syntax because it escapes the next character. An unclosed `{` or `[`, or a lone `}`, is invalid. To match a glob character literally, use a character class such as `[*]`, `[?]`, `[[]`, `[{]`, or `[}]`.

Examples:

```sh
remove-except --root work --dry-run 'reports/**/*.csv'
remove-except --root work --dry-run 'reports/{2024,2025}/**'
remove-except --root work --dry-run 'backup[[]2025]/**'
```

Without time or size filters, a directory path without glob syntax keeps all contents beneath it. A glob keeps only matching items and their ancestors. `dir/*` matches direct children only, not the contents of child directories. `dir/**` matches descendants but not `dir` itself, so an empty `dir` is a deletion target. `reports/{2024,2025}` keeps the two matching directories but not their contents; append `/**` or use literal directory paths to keep descendants. With a time/size filter, only files satisfying all active bounds and any supplied pattern directly match; a pattern match does not protect a file that fails a bound or an empty directory.

On Ubuntu, `**` can match names containing newlines. Escape a literal backslash as `\\`; following text such as `x80` remains literal, not a hexadecimal escape. Pattern behavior has changed across releases and can affect deletion results; see [Compatibility](compatibility.md).

## Modification-time filters

```sh
remove-except --root work --dry-run --modified-since 2026-11-10 --modified-before 2026-11-11
remove-except --root work --dry-run --modified-since '2026-11-10T09:00+09:00' '**/*.log'
```

`--modified-since` is inclusive; `--modified-before` is exclusive. Either may be used alone; when both are given, the resolved start must be earlier than the end. Date-only values denote local midnight.

Accepted inputs are `YYYY-MM-DD`, `YYYY-MM-DDTHH:MM`, or `YYYY-MM-DD HH:MM`. Date-times may add `:SS` and, for date-times only, `Z` or `±HH:MM`; omitted seconds are zero. Offsets on dates, fractional seconds, leap seconds, `24:00`, lowercase `t`/`z`, and `-00:00` are rejected. This is a restricted RFC 3339-inspired format.

Offset-free values use `TZ` when set, otherwise the OS-detected local zone. Empty/invalid `TZ`, zone-detection failure, ambiguous local times, and nonexistent local times are errors. Supply an explicit offset for ambiguous/nonexistent local times. Windows maps its zone to an IANA name, so custom DST settings may not match exactly; Ubuntu requires time-zone data.

Resolved UTC CLI boundaries must be within `[1601-01-01T00:00:00Z, 9999-01-01T00:00:00Z)`, and `SystemTime` conversion is checked exactly. API boundaries and filesystem mtimes are not rounded or restricted to that CLI range. Previews and final confirmation recaps display resolved bounds.

When a time condition is active, only regular files directly match. Links and empty directories may be deletion targets. Metadata is obtained only for regular files that match a supplied pattern, only when needed, and only once when both time and size filters apply. Required metadata failures abort planning. On Windows, if metadata needed for a time or size check has a reparse-point attribute (including non-symlink reparse points), planning exits `1` before deletion, even in a dry-run. Excluding such an item from patterns does not keep it. Windows opens metadata handles without following reparse points; Ubuntu uses `symlink_metadata` and rechecks file type.

## File-size filters

```sh
remove-except --root work --dry-run --size-at-least 1048576
remove-except --root work --dry-run --size-at-least 1024 --size-below 1048576 '**/*.log'
```

`--size-at-least` is inclusive; `--size-below` is exclusive. Either may be used alone; when both are set, the lower bound must be less than the upper bound. Values are ASCII decimal `u64` byte counts; leading zeroes are allowed, but signs, whitespace, and unit suffixes are rejected. Size is logical file length, not allocated disk space. `--size-below 0` is an empty range and invalid; `--size-at-least 0` is valid and includes empty files. Previews and final confirmation recaps display size bounds.

Only regular files directly match a size condition. Links and empty directories may be deletion targets. Pattern matching, ancestors, and metadata rules are the same as for time filters above.

## Safety guards and confirmation

`--require-match` and `--max-delete-items <N>` are opt-in and both apply when specified.

- `--require-match` rejects a plan with zero direct keep matches, even if it has no deletion targets. Ancestor directories do not count as direct matches.
- `--max-delete-items <N>` limits `delete_items`, including descendants under deletion directories; it does not count only `delete_roots`. `N` is an ASCII decimal `u64`; leading zeroes are allowed, zero is valid, and signs, whitespace, suffixes, and duplicate options are rejected.
- Both guards evaluate the existing plan after all keep conditions. If both are enabled, both must pass. `--force` cannot bypass either.
- Normal and force runs reject violations before human preview/viewer, confirmation, or deletion and exit `3`. Human output is omitted on rejection; JSON still reports the pre-deletion plan and guard fields.
- A dry-run reports violations but they alone do not reject display or change the exit code: successful display/viewing exits `0`, viewer cancellation `3`, startup/terminal error `1`.
- Guards use plan-time counts and do not detect or prevent later filesystem changes.

Normal execution displays both kept items and deletion targets, then asks for confirmation if anything will be deleted. Only a newline-terminated whole-line `y` or `yes` (case-insensitive, surrounding whitespace ignored) confirms. `n`, Enter, any other answer, EOF, or an unterminated answer at EOF cancels; default is No. Never confirm with a single keypress. Cancellation exits `3`.

With `--patterns-from-stdin`, confirmation is read only from the controlling terminal (`CONIN$` on Windows, `/dev/tty` on Ubuntu), never consumed stdin. If no terminal is available, nothing is deleted and exit code `3` is returned. `--force` skips only confirmation and must not be used as a substitute for reviewing the full plan.

Immediately before human final confirmation, stderr repeats the escaped display root, kept count including ancestors, direct match count, deletion-item count, top-level deletion-operation count, and applicable no-match/summary warnings. On a colored TTY, `Review before deletion:` is bold yellow, `Root:` is bold, `KEEP:` is bold green, and `DELETE:` is bold red; warnings use yellow with bold headings. The recap is omitted for JSON, force, dry-run, or no-removal runs. It is not a replacement for reviewing every path.

Plans are not snapshots. Recursive removal may include entries added after planning beneath a deletion-root directory. Metadata and traversal errors abort planning; they do not produce a success-shaped partial plan.

## Output, summaries, and viewer

Every plan begins with a status label and root: `PREVIEW ONLY` for dry-run, `CONFIRM TO DELETE` when confirmation is required, `FORCE DELETE` with `--force`, or `NO REMOVALS` when no deletion targets exist. On a colored TTY, these labels are cyan, yellow, red, and green respectively; wording remains without color. Ordinary Windows drive and UNC paths omit `\\?\` in human output, but paths that would become ambiguous (for example, a component ending in a space or period) retain the extended form. Control characters and Unicode bidirectional controls U+061C, U+200E–U+200F, U+202A–U+202E, and U+2066–U+2069 are rendered visibly (for example, `a\u{202e}b`); literal backslashes are doubled. Human display notation is not intended to be copied as a path. JSON keeps the original path, and display conversion never changes the normalized plan root or deletion targets.

| Layout | With color | Without color |
| --- | --- | --- |
| Tree (default) | Directories blue, symlinks cyan, kept parents shown only in deletion list green | `/` directory, `@` symlink, `+` kept parent |
| Flat | `ItemType` and `RelativePath` columns; directories blue, symlinks cyan, files uncolored | `/` appended to directories, `@` to symlinks; no file marker |

Keep-condition matches and required ancestors appear separately from deletion targets. Tree sorts each directory's immediate children by name and keeps each subtree contiguous. Flat defaults to relative-path order. `--sort-by-type` requires Flat and sorts Directory, File, Symlink, preserving relative-path order within each type. Sorting changes display only, not plan or deletion order. Deletion-list entries are all targets; no deletion-root marker is shown.

Full listings show only the legend needed for the current layout and color state. With color, `Colors:` names the applicable colors in those colors; without color, `Markers:` explains `/`, `@`, and `+` for Tree or `/` and `@` for Flat. `--summary keep|delete|both` shows counts without paths for selected sections. Keep counts include ancestors and distinguish direct matches; deletion-item count differs from top-level deletion-operation count. On a colored TTY, `KEEP:` is bold green and `DELETE:` is bold red. A summary is not a full review: use `--dry-run` without `--summary` before deleting. Human plan/results go to stdout; warnings/errors/prompts go to stderr. Human output is not a stable machine-readable format.

On a TTY, `--help` subtly styles headings, Usage, option names, and values; it emits no ANSI styling when color is disabled. Help wraps to the detected width, with a minimum of 40 columns; when redirected or width is unavailable it uses 80.

`--pager auto` (default) uses the built-in viewer for human normal/dry-run output that exceeds available display rows after lossless wrapping. It preserves layout, summary, colors, and markers; wraps long paths without truncation; shows status, root, position, and controls; and reflows on resize.

| Key | Action |
| --- | --- |
| Up / Down | Move one display row |
| PageUp / PageDown | Move one page |
| Home / End | Go to start / end |
| Tab / Shift+Tab | Cycle through reachable keep/delete section positions, including section starts clamped to the final page |
| `c` | Finish viewing; a separate confirmation is still required if deletion will occur |
| `q` / Escape / Ctrl+C | Cancel viewing, delete nothing, exit `3` |

Enter and `y` never authorize deletion in the viewer. `c` exits `0` for dry-run and plans with no removals. Labels describe visible section content: `KEEP`, `DELETE`, `KEEP + DELETE`, or `PLAN`; empty/summary content counts, but inter-section blanks and shared trailing warnings do not. On a colored TTY, `KEEP` is bold green, `DELETE` bold red, and `PLAN` bold cyan; `KEEP + DELETE` styles each label separately.

`--pager always` conflicts with JSON and `--force` (argument error `2`); it opens even short plans. `--pager never` uses normal output. Auto bypasses JSON/force. Without supported output/control terminals or enough screen space, auto explains the fallback on stderr and uses normal output; always fails with exit `1` and does not delete. Redirected stdin also triggers fallback when a normal run would use it for confirmation, unless stdin supplies patterns. After startup, terminal or restoration errors exit `1` without deletion. The viewer does not edit the plan or make it a snapshot.

Wrapping preserves extended grapheme clusters, including across ANSI styling, and uses complete-line display widths. Terminal/font rendering may vary. A cluster wider than a row is insufficient screen space: auto falls back before startup; always fails; after startup an error exits `1` without deletion. On completion, pending viewer input is discarded and terminal state restored before a separate whole-line confirmation.

## Shell completion

Generate static Bash or PowerShell completion with `--generate-completion <SHELL>`. The command writes only the script to stdout; it does not read stdin, build a removal plan, or touch files. It exits `0` on success, `1` if writing fails, and `2` for invalid arguments/shell names. Do not pass keep patterns or execution options such as `--force`. A trailing `--` alone is accepted, but a keep pattern after it is not. A recognized `--help`/`--version` request displays only that information and exits `0` without generating a script.

On Windows, both `remove-except` and `remove-except.exe` command names are supported.

Ubuntu Bash and Windows Git Bash: add to `~/.bashrc`, or the login startup file if it does not source `.bashrc`:

```bash
if _remove_except_completion=$(remove-except --generate-completion bash); then
    eval "$_remove_except_completion"
fi
unset _remove_except_completion
```

Windows PowerShell 5.1 and PowerShell 7: add to `$PROFILE` for each shell:

```powershell
$removeExceptCompletion = remove-except --generate-completion powershell
if ($LASTEXITCODE -eq 0) {
    . ([scriptblock]::Create(($removeExceptCompletion -join "`n")))
}
Remove-Variable removeExceptCompletion
```

Use a trusted executable on `PATH`. Open a new shell and press Tab after `remove-except --pa` or `remove-except --pager a` (not Enter). Bash uses the standard `clap_complete` Bash generator. PowerShell completes long options and finite values in space/`=` forms and stops after `--`; short-option completion is not guaranteed. Neither script supplies application-specific path/pattern suggestions; shell file/directory completion may still apply.
