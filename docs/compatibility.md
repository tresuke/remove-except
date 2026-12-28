# Versioning and Compatibility

[English](compatibility.md) | [日本語](compatibility.ja.md)

[README](../README.md) | [Installation](install.md) | [Usage](usage.md) | [Automation](automation.md) | [Compatibility](compatibility.md)

This guide describes changes that may affect keep/delete decisions, confirmation, automation, or published compatibility. For the exact behavior of a particular release, use its tag-specific README. The current `main` branch may include changes not present in that release.

After upgrading, review the complete plan with `--dry-run` and without `--summary` before deleting. A patch release can change deletion results when it restores documented behavior or fixes a bug.

## v0.8.0 to v0.9.0

- `--patterns-file <FILE>` adds UTF-8 newline-delimited pattern-file input, including validation for file type, glob syntax, BOM, NUL, CRLF, and cumulative size limits.
- `--verify-plan <FILE>` compares a saved schema 2 plan with a plan rebuilt from current arguments during `--dry-run`. It reports differences with exit code `3`; saved paths and conditions never become the current selection.
- Human-readable paths and diagnostics visibly escape unsafe bidirectional controls and other control characters; JSON retains original path text.
- Recursive deletion failures report completed, failed, and not-started top-level operations. Some descendants may already have been removed; there is no rollback or guaranteed descendant count.
- These are backward-compatible CLI additions, but always review the full plan before deleting.

## v0.7.2 to v0.8.0

- A time-zone dependency update corrects some POSIX rule-year boundary conversions. With `TZ=STD9DST8,0/-2,1/1`, `1994-12-31T23:00` resolves to `1995-01-01T07:00:00Z`, rather than `08:00:00Z`. Modification-time filters can therefore select different items.
- Traversal uses walkdir 3.1 and parent-directory-handle-relative operations, improving robustness against renames and replacements during traversal. This is not a filesystem snapshot and does not guarantee object identity at deletion time. Directory handles are used in proportion to nesting depth; reaching the process resource limit fails planning before preview or deletion (exit code `1`). The C compiler used by walkdir 3.1.0 is for DragonFly and adds no C-compiler requirement to supported Windows/Ubuntu builds or release targets.
- Human-readable output visibly renders bidirectional controls; the original path and deletion targets are unchanged, and JSON retains the original path.
- Deletion failures report completed, failed, and not-started top-level operations and the failed target. A failed recursive removal may already have removed descendants; reports do not count descendants or imply rollback.
- The locked `serde`, `serde_core`, and `serde_derive` dependencies were updated to `1.0.230`. The plan documentation also clarifies that recursive deletion may include items added beneath a deletion-root directory after planning.
- These output changes do not alter JSON contents/schema, exit codes, confirmation input, the public library API, or the Rust 1.88 MSRV.

## v0.7.0 to v0.7.2

- A time-zone dependency update restores rejection of ambiguous boundaries. For example, with `TZ=EST1EDT,M10.1.0,0/0`, `2021-12-31T23:30:00` is an input error (exit code `2`) rather than an accepted ambiguous time. Specify an explicit UTC offset when needed.
- Dependency updates may also change resolved time boundaries and keep/delete results. The MSRV remains Rust 1.88.
- Locked `serde_json` and `rustix` dependencies include fixes for reported security advisories.

## v0.6.0 to v0.7.0

- With globset 0.4.22, character classes `[]` no longer match `/`, even when `/` is explicitly listed or included by a negation or range. Existing patterns can select different items.
- ASCII POSIX character classes were added. Brace alternations may nest to 100 levels; deeper patterns are invalid (exit code `2`).
- JSON schema 2, the public library API, Rust 1.88 MSRV, and Windows/Ubuntu support are unchanged.

## v0.5.1 to v0.6.0

- `--size-at-least` and `--size-below` add optional file-size conditions. When used, they can change which regular files match and therefore which items are kept or deleted.
- `--require-match` and `--max-delete-items <N>` add optional safety guards; `--force` cannot bypass them.
- `--generate-completion <SHELL>` adds static Bash and PowerShell completions. Help output adapts to terminal width.
- Rust 1.88 and Windows/Ubuntu support are unchanged.

## v0.4.0 to v0.5.1

- `--modified-since` (inclusive) and `--modified-before` (exclusive) add modification-time conditions. Patterns and time bounds combine with AND; only regular files directly match a time condition. Links and empty directories may become deletion targets.
- JSON moved to schema 2. Consumers expecting schema 1 must update. The library added `build_plan_with_options` and `ModifiedRange`.
- Rust 1.88 and Windows/Ubuntu support are unchanged.

## v0.3.0 to v0.4.0

- Non-Unicode path rejection now applies to human output and the public API, not only JSON. Planning fails with a runtime error rather than producing ambiguous display or matching; the CLI exits `1` before stdout, confirmation, or deletion, including with `--force`. Valid U+FFFD names remain supported.
- On Ubuntu, `?` and character classes now match Unicode scalar values instead of UTF-8 bytes. Keep/delete results can differ from earlier versions. Ubuntu remains case-sensitive.
- An implementation bug that accepted unterminated `y`/`yes` answers at EOF was fixed. Only a newline-terminated affirmative whole line confirms; otherwise deletion is cancelled with exit code `3`.
- Tree output keeps each directory subtree contiguous. Flat, JSON, plan relative-path order, and deletion order are unchanged.
- Traversal is not an atomic snapshot and does not prevent concurrent changes; no locking or revalidation guarantee was added. Public API types, JSON schema 1, Rust 1.88, and Windows/Ubuntu support are unchanged.

## v0.2.4 to v0.3.0

- Glob classification began treating `{`, `}`, and (on Ubuntu) `\` as glob syntax. Patterns such as `reports/{2024,2025}` keep matching directories, not their contents; append `/**` to keep descendants. Previously retained descendants can become deletion targets.
- Confirmation moved to whole-line input and cancellation changed from exit code `0` to `3`; invalid arguments, stdin, roots, and patterns use `2`. The v0.3.0 distributed implementation also accepted unterminated affirmative answers; this was fixed in v0.4.0.
- `--pager auto` added a viewing step for long terminal output. `c` finishes viewing but does not confirm deletion; final confirmation is separate. With stdin patterns or after viewing, confirmation uses the controlling terminal.
- `--patterns-from-stdin` and JSON schema 1 were added. Human output is not a stable machine-readable interface. The library added `ValidationError`.
- Rust 1.88, root validation, the no-match warning, and no-follow-symlinks behavior remain. The plan is not a protected filesystem snapshot, and `--force` skips confirmation only.
