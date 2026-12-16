use super::paths::{display_root_path, escape_control_characters};
use super::selection::Selection;
use console::style;
use remove_except::{ItemType, PlannedItem};
use std::io::{self, BufWriter, Write};
use std::ops::Range;

#[derive(Default)]
pub(super) struct PlanRenderOptions<'a> {
    pub(super) dry_run: bool,
    pub(super) force: bool,
    pub(super) keep_summary: bool,
    pub(super) delete_summary: bool,
    pub(super) flat: bool,
    pub(super) sort_by_type: bool,
    pub(super) colors_enabled: bool,
    pub(super) selection: Option<&'a Selection>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SectionKind {
    Keep,
    Delete,
}

impl SectionKind {
    fn title(self) -> &'static str {
        match self {
            Self::Keep => "Items to keep",
            Self::Delete => "Items to delete",
        }
    }

    fn summary_title(self) -> &'static str {
        match self {
            Self::Keep => "KEEP:",
            Self::Delete => "DELETE:",
        }
    }
}

struct PlanDisplayOptions {
    flat: bool,
    sort_by_type: bool,
    direct_match_count: usize,
    delete_root_count: usize,
    colors_enabled: bool,
    filtered: bool,
}

pub(super) fn print_plan(
    output: &mut impl Write,
    plan: &remove_except::RemovalPlan,
    options: &PlanRenderOptions<'_>,
) -> io::Result<()> {
    let mut output = BufWriter::new(output);
    render_plan_with_selection(&mut output, plan, options)?;
    output.flush()
}

#[cfg(test)]
fn render_plan(
    output: &mut impl Write,
    plan: &remove_except::RemovalPlan,
    options: &PlanRenderOptions<'_>,
) -> io::Result<[Range<usize>; 2]> {
    render_plan_with_selection(output, plan, options)
}

pub(super) fn write_selection_bounds(
    output: &mut impl Write,
    selection: Option<&Selection>,
) -> io::Result<()> {
    if let Some(selection) = selection {
        if selection.modified.is_active() {
            writeln!(
                output,
                "Modified since (inclusive): {}",
                selection
                    .modified
                    .since
                    .as_ref()
                    .map_or("unbounded", |value| value.human.as_str())
            )?;
            writeln!(
                output,
                "Modified before (exclusive): {}",
                selection
                    .modified
                    .before
                    .as_ref()
                    .map_or("unbounded", |value| value.human.as_str())
            )?;
        }
        if let Some(size_range) = &selection.size_range {
            writeln!(
                output,
                "Size at least (inclusive): {}",
                size_range
                    .at_least()
                    .map_or_else(|| "unbounded".to_owned(), |value| format!("{value} bytes"))
            )?;
            writeln!(
                output,
                "Size below (exclusive): {}",
                size_range
                    .below()
                    .map_or_else(|| "unbounded".to_owned(), |value| format!("{value} bytes"))
            )?;
        }
    }
    Ok(())
}

pub(super) fn render_plan_with_selection(
    output: &mut impl Write,
    plan: &remove_except::RemovalPlan,
    options: &PlanRenderOptions<'_>,
) -> io::Result<[Range<usize>; 2]> {
    let mut counted = LineWriter {
        inner: output,
        lines: 0,
    };
    let mut output = &mut counted;
    let (status_label, status_detail) = if plan.delete_roots().is_empty() {
        ("NO REMOVALS", "No deletion operations are needed")
    } else if options.dry_run {
        ("PREVIEW ONLY", "Nothing will be removed")
    } else if options.force {
        (
            "FORCE DELETE",
            "Confirmation is disabled; validation still applies",
        )
    } else {
        ("CONFIRM TO DELETE", "Review both lists before confirming")
    };
    let mode = if options.colors_enabled {
        if plan.delete_roots().is_empty() {
            style(status_label).green().bold().to_string()
        } else if options.dry_run {
            style(status_label).cyan().bold().to_string()
        } else if options.force {
            style(status_label).red().bold().to_string()
        } else {
            style(status_label).yellow().bold().to_string()
        }
    } else {
        status_label.to_owned()
    };

    writeln!(output, "{mode}  {status_detail}")?;
    writeln!(
        output,
        "Root: {}",
        escape_control_characters(&display_root_path(plan.root()))
    )?;
    write_selection_bounds(output, options.selection)?;
    let show_legend = (!options.keep_summary && !plan.keep_items().is_empty())
        || (!options.delete_summary && !plan.delete_items().is_empty());
    if show_legend {
        print_legend(output, options.flat, options.colors_enabled)?;
    }
    writeln!(output)?;
    let item_options = PlanDisplayOptions {
        flat: options.flat,
        sort_by_type: options.sort_by_type,
        direct_match_count: plan.direct_match_count(),
        delete_root_count: plan.delete_roots().len(),
        colors_enabled: options.colors_enabled,
        filtered: options.selection.is_some_and(Selection::is_active),
    };
    let keep_line = output.lines;
    print_item_section(
        &mut output,
        SectionKind::Keep,
        plan.keep_items(),
        options.keep_summary,
        &item_options,
    )?;
    let keep_end = output.lines;
    writeln!(output)?;
    let delete_line = output.lines;
    print_item_section(
        &mut output,
        SectionKind::Delete,
        plan.delete_items(),
        options.delete_summary,
        &item_options,
    )?;
    let delete_end = output.lines;

    if options.keep_summary || options.delete_summary {
        writeln!(output)?;
        writeln!(
            output,
            "Summary sections omit paths. Run --dry-run without --summary to review every item before deleting."
        )?;
    }

    Ok([keep_line..keep_end, delete_line..delete_end])
}

struct LineWriter<'a, W> {
    inner: &'a mut W,
    lines: usize,
}

impl<W: Write> Write for LineWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.lines += bytes[..written]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn print_legend(output: &mut impl Write, flat: bool, colors_enabled: bool) -> io::Result<()> {
    if colors_enabled {
        write!(
            output,
            "Colors: directories ({}); symlinks ({})",
            style("blue").blue(),
            style("cyan").cyan()
        )?;
        if !flat {
            write!(output, "; kept parents ({})", style("green").green())?;
        }
        writeln!(output, ".")
    } else if flat {
        writeln!(output, "Markers: / directory; @ symlink.")
    } else {
        writeln!(output, "Markers: / directory; @ symlink; + kept parent.")
    }
}

fn print_item_section(
    output: &mut impl Write,
    section: SectionKind,
    items: &[PlannedItem],
    summary_only: bool,
    options: &PlanDisplayOptions,
) -> io::Result<()> {
    let title = section.title();
    let title = match (section, options.colors_enabled) {
        (SectionKind::Keep, true) => style(title).green().bold().to_string(),
        (SectionKind::Delete, true) => style(title).red().bold().to_string(),
        (_, false) => title.to_owned(),
    };

    if summary_only {
        let summary_title = section.summary_title();
        let summary_title = match (section, options.colors_enabled) {
            (SectionKind::Keep, true) => style(summary_title).green().bold().to_string(),
            (SectionKind::Delete, true) => style(summary_title).red().bold().to_string(),
            (_, false) => summary_title.to_owned(),
        };
        writeln!(output, "{summary_title}")?;
        match section {
            SectionKind::Keep => {
                let item_label = if items.len() == 1 { "item" } else { "items" };
                let match_label = if options.direct_match_count == 1 {
                    "match"
                } else {
                    "matches"
                };
                let pattern_label = if options.filtered { "" } else { " pattern" };
                writeln!(
                    output,
                    "  {} kept {item_label} (including required ancestors); {} direct{pattern_label} {match_label}",
                    items.len(),
                    options.direct_match_count
                )?;
            }
            SectionKind::Delete => {
                let item_label = if items.len() == 1 { "item" } else { "items" };
                let operation_label = if options.delete_root_count == 1 {
                    "operation"
                } else {
                    "operations"
                };
                writeln!(
                    output,
                    "  {} deletion {item_label}; {} top-level deletion {operation_label}",
                    items.len(),
                    options.delete_root_count
                )?;
            }
        }
        return Ok(());
    }

    writeln!(output, "{title} ({}):", items.len())?;
    if items.is_empty() {
        writeln!(output, "(None)")?;
        return Ok(());
    }

    if options.flat {
        writeln!(output, "{:<12}  RelativePath", "ItemType")?;
        writeln!(output, "{:-<12}  {:-<12}", "", "")?;
        let mut ordered_items: Vec<_> = items.iter().collect();
        if options.sort_by_type {
            ordered_items.sort_unstable_by(|left, right| {
                flat_item_type_rank(left.item_type())
                    .cmp(&flat_item_type_rank(right.item_type()))
                    .then_with(|| left.relative_path().cmp(right.relative_path()))
            });
        }
        for item in ordered_items {
            let item_type = format!("{:<12}", item_type_name(item.item_type()));
            let suffix = if options.colors_enabled {
                ""
            } else {
                tree_item_suffix(item.item_type())
            };
            let relative_path =
                escape_control_characters(&format!("{}{suffix}", item.relative_path()));
            writeln!(
                output,
                "{}  {}",
                style_flat_item(&item_type, item.item_type(), options.colors_enabled),
                style_flat_item(&relative_path, item.item_type(), options.colors_enabled)
            )?;
        }
    } else {
        let mut ordered_items: Vec<_> = items.iter().collect();
        ordered_items.sort_unstable_by(|left, right| {
            left.relative_path()
                .split('/')
                .cmp(right.relative_path().split('/'))
        });
        print_tree_items(output, &ordered_items, "", "", options.colors_enabled)?;
    }
    Ok(())
}

fn print_tree_items(
    output: &mut impl Write,
    items: &[&PlannedItem],
    parent_path: &str,
    branch_prefix: &str,
    colors_enabled: bool,
) -> io::Result<()> {
    let mut start = 0;
    while start < items.len() {
        let remainder = if parent_path.is_empty() {
            items[start].relative_path()
        } else {
            items[start]
                .relative_path()
                .strip_prefix(parent_path)
                .and_then(|path| path.strip_prefix('/'))
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "Invalid tree path prefix")
                })?
        };
        let name = remainder.split('/').next().unwrap_or(remainder);
        let child_path = if parent_path.is_empty() {
            name.to_owned()
        } else {
            format!("{parent_path}/{name}")
        };
        let child_prefix = format!("{child_path}/");
        let mut end = start + 1;
        while end < items.len()
            && (items[end].relative_path() == child_path
                || items[end].relative_path().starts_with(&child_prefix))
        {
            end += 1;
        }

        let item = (items[start].relative_path() == child_path).then_some(items[start]);
        let descendants_start = start + usize::from(item.is_some());
        let is_directory = item.is_none_or(|item| item.item_type() == ItemType::Directory)
            || descendants_start < end;
        let is_last = end == items.len();
        let connector = if is_last { "└──" } else { "├──" };
        let next_prefix = format!("{branch_prefix}{}", if is_last { "    " } else { "│   " });
        let suffix = item
            .map(|item| tree_item_suffix(item.item_type()))
            .unwrap_or(if is_directory { "/" } else { "" });
        let is_kept_parent = item.is_none();
        let display_name = escape_control_characters(&format!("{name}{suffix}"));
        let display_name = if colors_enabled {
            match item.map(|item| item.item_type()) {
                Some(ItemType::Directory) => style(display_name).blue().bold().to_string(),
                Some(ItemType::Symlink) => style(display_name).cyan().bold().to_string(),
                _ if is_kept_parent => style(display_name).green().bold().to_string(),
                _ => display_name,
            }
        } else {
            display_name
        };
        let kept_parent_marker = if is_kept_parent && !colors_enabled {
            "+"
        } else {
            ""
        };
        writeln!(
            output,
            "{branch_prefix}{connector} {display_name}{kept_parent_marker}"
        )?;

        print_tree_items(
            output,
            &items[descendants_start..end],
            &child_path,
            &next_prefix,
            colors_enabled,
        )?;
        start = end;
    }
    Ok(())
}

fn item_type_name(item_type: ItemType) -> &'static str {
    match item_type {
        ItemType::File => "File",
        ItemType::Directory => "Directory",
        ItemType::Symlink => "Symlink",
    }
}

fn flat_item_type_rank(item_type: ItemType) -> u8 {
    match item_type {
        ItemType::Directory => 0,
        ItemType::File => 1,
        ItemType::Symlink => 2,
    }
}

fn style_flat_item(text: &str, item_type: ItemType, colors_enabled: bool) -> String {
    if !colors_enabled {
        return text.to_owned();
    }

    match item_type {
        ItemType::Directory => style(text).blue().bold().to_string(),
        ItemType::File => text.to_owned(),
        ItemType::Symlink => style(text).cyan().bold().to_string(),
    }
}

fn tree_item_suffix(item_type: ItemType) -> &'static str {
    match item_type {
        ItemType::Directory => "/",
        ItemType::File => "",
        ItemType::Symlink => "@",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::prelude::*;
    use remove_except::build_plan;

    static COLOR_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct ColorTestGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        previous_colors_enabled: bool,
    }

    impl ColorTestGuard {
        fn enable() -> Self {
            let lock = COLOR_TEST_LOCK.lock().unwrap();
            let previous_colors_enabled = console::colors_enabled();
            console::set_colors_enabled(true);
            Self {
                _lock: lock,
                previous_colors_enabled,
            }
        }
    }

    impl Drop for ColorTestGuard {
        fn drop(&mut self) {
            console::set_colors_enabled(self.previous_colors_enabled);
        }
    }

    #[test]
    // Verify tree markers distinguish directories from symbolic links.
    fn tree_item_suffix_identifies_directories_and_symlinks() {
        assert_eq!(tree_item_suffix(ItemType::Directory), "/");
        assert_eq!(tree_item_suffix(ItemType::File), "");
        assert_eq!(tree_item_suffix(ItemType::Symlink), "@");
    }

    #[test]
    // Verify flat layout sorts directories, files, and symbolic links by type.
    fn flat_item_type_rank_orders_directories_files_and_symlinks() {
        assert!(flat_item_type_rank(ItemType::Directory) < flat_item_type_rank(ItemType::File));
        assert!(flat_item_type_rank(ItemType::File) < flat_item_type_rank(ItemType::Symlink));
    }

    #[test]
    // Verify flat layout colors directories and links but leaves files uncolored.
    fn flat_item_styles_directories_and_symlinks_but_not_files() {
        let _color_test_guard = ColorTestGuard::enable();

        let directory = style_flat_item("Directory", ItemType::Directory, true);
        let file = style_flat_item("File", ItemType::File, true);
        let symlink = style_flat_item("Symlink", ItemType::Symlink, true);

        assert!(directory.contains("34m"));
        assert_eq!(file, "File");
        assert!(symlink.contains("36m"));
    }

    #[test]
    // Verify tree layout colors real directories, symbolic links, and kept parents distinctly.
    fn tree_item_styles_directories_symlinks_and_kept_parents() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("real-dir/file.txt").write_str("file").unwrap();
        temp.child("kept-parent/keep.txt")
            .write_str("keep")
            .unwrap();
        temp.child("kept-parent/remove.txt")
            .write_str("remove")
            .unwrap();
        let link = temp.path().join("real-dir/link");
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink("file.txt", &link);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file("file.txt", &link);
        if let Err(error) = link_result {
            assert!(
                std::env::var_os("REMOVE_EXCEPT_REQUIRE_SYMLINK_TESTS").is_none(),
                "tree symlink style test: symbolic-link fixture is required: {error}"
            );
            eprintln!(
                "Skipping tree symlink style test: symbolic-link fixture unavailable: {error}"
            );
            return;
        }
        let plan = build_plan(temp.path(), &["kept-parent/keep.txt".to_owned()]).unwrap();
        let _color_test_guard = ColorTestGuard::enable();

        let options = super::PlanDisplayOptions {
            flat: false,
            sort_by_type: false,
            direct_match_count: 1,
            delete_root_count: 1,
            colors_enabled: true,
            filtered: false,
        };
        let mut output = Vec::new();
        super::print_item_section(
            &mut output,
            super::SectionKind::Delete,
            plan.delete_items(),
            false,
            &options,
        )
        .unwrap();

        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("\u{1b}[34m\u{1b}[1mreal-dir/"));
        assert!(output.contains("\u{1b}[36m\u{1b}[1mlink@"));
        assert!(output.contains("\u{1b}[32m\u{1b}[1mkept-parent/"));
        assert!(output.contains("remove.txt"));
    }

    #[test]
    fn render_plan_supports_colored_and_uncolored_output() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("group/keep.txt").write_str("keep").unwrap();
        temp.child("group/remove.txt").write_str("remove").unwrap();
        let plan = build_plan(temp.path(), &["group/keep.txt".to_owned()]).unwrap();
        let plan_without_deletions = build_plan(temp.path(), &[".".to_owned()]).unwrap();

        let mut plain_output = Vec::new();
        render_plan(
            &mut plain_output,
            &plan,
            &PlanRenderOptions {
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
        let plain_output = String::from_utf8(plain_output).unwrap();
        assert!(plain_output.starts_with("PREVIEW ONLY  Nothing will be removed"));
        let plain_lines: Vec<_> = plain_output.lines().collect();
        assert!(plain_lines[1].starts_with("Root: "));
        assert_eq!(
            plain_lines[2],
            "Markers: / directory; @ symlink; + kept parent."
        );
        assert!(plain_lines[3].is_empty());
        assert!(plain_output.contains("Markers: / directory; @ symlink; + kept parent."));
        assert!(plain_output.contains("group/+"));
        assert!(!plain_output.contains('\u{1b}'));

        let _color_test_guard = ColorTestGuard::enable();
        let mut colored_output = Vec::new();
        render_plan(
            &mut colored_output,
            &plan,
            &PlanRenderOptions {
                dry_run: true,
                colors_enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        let colored_output = String::from_utf8(colored_output).unwrap();
        assert!(colored_output.contains("\u{1b}[36m\u{1b}[1mPREVIEW ONLY"));
        assert!(colored_output.contains("Colors: directories ("));
        assert!(colored_output.contains("blue"));
        assert!(colored_output.contains("symlinks ("));
        assert!(colored_output.contains("cyan"));
        assert!(colored_output.contains("kept parents ("));
        assert!(colored_output.contains("green"));
        assert!(colored_output.contains("directories (\u{1b}[34mblue"));
        assert!(colored_output.contains("symlinks (\u{1b}[36mcyan"));
        assert!(colored_output.contains("kept parents (\u{1b}[32mgreen"));
        let colored_lines: Vec<_> = colored_output.lines().collect();
        assert!(colored_lines[1].starts_with("Root: "));
        assert!(colored_lines[2].starts_with("Colors: "));
        assert!(colored_lines[3].is_empty());
        assert!(colored_output.contains("\u{1b}[32m\u{1b}[1mgroup/"));
        assert!(colored_output.contains("remove.txt"));

        let mut flat_output = Vec::new();
        render_plan(
            &mut flat_output,
            &plan,
            &PlanRenderOptions {
                dry_run: true,
                flat: true,
                colors_enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        let flat_output = String::from_utf8(flat_output).unwrap();
        assert!(flat_output.contains("Colors: directories ("));
        assert!(flat_output.contains("blue"));
        assert!(flat_output.contains("symlinks ("));
        assert!(flat_output.contains("cyan"));
        assert!(flat_output.contains("directories (\u{1b}[34mblue"));
        assert!(flat_output.contains("symlinks (\u{1b}[36mcyan"));
        assert!(!flat_output.contains("kept parents green"));

        let mut no_kept_parent_output = Vec::new();
        render_plan(
            &mut no_kept_parent_output,
            &plan_without_deletions,
            &PlanRenderOptions {
                dry_run: true,
                colors_enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        let no_kept_parent_output = String::from_utf8(no_kept_parent_output).unwrap();
        assert!(no_kept_parent_output.contains("Colors: directories ("));
        assert!(no_kept_parent_output.contains("kept parents ("));
    }

    #[test]
    fn summary_section_titles_use_keep_and_delete_colors() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let plan = build_plan(temp.path(), &["keep.txt".to_owned()]).unwrap();

        let render = |colors_enabled| {
            let mut output = Vec::new();
            render_plan(
                &mut output,
                &plan,
                &PlanRenderOptions {
                    dry_run: true,
                    keep_summary: true,
                    delete_summary: true,
                    colors_enabled,
                    ..Default::default()
                },
            )
            .unwrap();
            String::from_utf8(output).unwrap()
        };

        let plain = render(false);
        assert!(plain.contains("KEEP:\n"));
        assert!(plain.contains("DELETE:\n"));
        assert!(!plain.contains('\u{1b}'));

        let _color_test_guard = ColorTestGuard::enable();
        let colored = render(true);

        assert!(colored.contains("\u{1b}[32m\u{1b}[1mKEEP:\u{1b}[0m"));
        assert!(colored.contains("\u{1b}[31m\u{1b}[1mDELETE:\u{1b}[0m"));
        assert_eq!(console::strip_ansi_codes(&colored), plain);
    }

    #[test]
    fn rendered_section_ranges_exclude_spacing_and_shared_warnings() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        for pattern in ["keep.txt", ".", "missing"] {
            let plan = build_plan(temp.path(), &[pattern.to_owned()]).unwrap();
            for summary in [true, false] {
                for flat in [true, false] {
                    let mut output = Vec::new();
                    let sections = render_plan(
                        &mut output,
                        &plan,
                        &PlanRenderOptions {
                            dry_run: true,
                            keep_summary: summary,
                            delete_summary: summary,
                            flat,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    let text = String::from_utf8(output).unwrap();
                    let lines: Vec<_> = text.lines().collect();
                    assert!(lines[sections[0].start].starts_with(if summary {
                        "KEEP:"
                    } else {
                        "Items to keep"
                    }));
                    assert!(lines[sections[1].start].starts_with(if summary {
                        "DELETE:"
                    } else {
                        "Items to delete"
                    }));
                    assert_eq!(sections[0].end + 1, sections[1].start);
                    assert_eq!(lines[sections[0].end], "");
                    for section in sections {
                        assert!(!lines[section.clone()].is_empty());
                        assert!(
                            lines[section]
                                .iter()
                                .all(|line| !line.contains("Summary sections"))
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn render_plan_uses_distinct_status_labels_for_each_execution_mode() {
        let temp = assert_fs::TempDir::new().unwrap();
        temp.child("keep.txt").write_str("keep").unwrap();
        temp.child("remove.txt").write_str("remove").unwrap();
        let plan_with_deletions = build_plan(temp.path(), &["keep.txt".to_owned()]).unwrap();
        let plan_without_deletions = build_plan(temp.path(), &[".".to_owned()]).unwrap();

        let render_status = |plan: &remove_except::RemovalPlan, dry_run, force, colors_enabled| {
            let mut output = Vec::new();
            render_plan(
                &mut output,
                plan,
                &PlanRenderOptions {
                    dry_run,
                    force,
                    colors_enabled,
                    ..Default::default()
                },
            )
            .unwrap();
            String::from_utf8(output).unwrap()
        };

        assert!(
            render_status(&plan_with_deletions, true, false, false)
                .starts_with("PREVIEW ONLY  Nothing will be removed")
        );
        assert!(
            render_status(&plan_with_deletions, false, false, false)
                .starts_with("CONFIRM TO DELETE  Review both lists before confirming")
        );
        assert!(
            render_status(&plan_with_deletions, false, true, false)
                .starts_with("FORCE DELETE  Confirmation is disabled; validation still applies")
        );
        assert!(
            render_status(&plan_without_deletions, true, false, false)
                .starts_with("NO REMOVALS  No deletion operations are needed")
        );
        assert!(
            render_status(&plan_without_deletions, false, false, false)
                .starts_with("NO REMOVALS  No deletion operations are needed")
        );

        let _color_test_guard = ColorTestGuard::enable();
        let confirm_output = render_status(&plan_with_deletions, false, false, true);
        let force_output = render_status(&plan_with_deletions, false, true, true);
        let no_removals_output = render_status(&plan_without_deletions, true, false, true);

        assert!(confirm_output.contains("\u{1b}[33m"));
        assert!(force_output.contains("\u{1b}[31m"));
        assert!(no_removals_output.contains("\u{1b}[32m"));
    }
}
