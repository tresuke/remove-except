use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;

use anyhow::{Context, Result};
use jiff::Timestamp;
use remove_except::{ItemType, PlannedItem, RemovalPlan};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::error::InputError;
use super::paths::{escape_input_diagnostic, truncate_input_diagnostic};
use super::selection::Selection;

const SCHEMA_VERSION: u64 = 2;
const MAX_EXAMPLES: usize = 10;

#[derive(Debug, Deserialize)]
pub(super) struct SavedPlan {
    schema_version: u64,
    root: String,
    direct_match_count: u64,
    #[serde(default)]
    guards: OptionalPlanField,
    #[serde(default)]
    guard_violations: OptionalPlanField,
    selection: SavedSelection,
    keep_items: Vec<SavedItem>,
    delete_items: Vec<SavedItem>,
    delete_roots: Vec<SavedItem>,
}

#[derive(Debug, Default)]
enum OptionalPlanField {
    #[default]
    Missing,
    Present(serde_json::Value),
}

impl<'de> Deserialize<'de> for OptionalPlanField {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        serde_json::Value::deserialize(deserializer).map(Self::Present)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSelection {
    patterns: Vec<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    modified_since: RequiredNullable<String>,
    #[serde(deserialize_with = "deserialize_required_nullable")]
    modified_before: RequiredNullable<String>,
    #[serde(default, deserialize_with = "deserialize_required_nullable")]
    size_at_least: RequiredNullable<u64>,
    #[serde(default, deserialize_with = "deserialize_required_nullable")]
    size_below: RequiredNullable<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(transparent)]
struct RequiredNullable<T>(Option<T>);

impl<T> Default for RequiredNullable<T> {
    fn default() -> Self {
        Self(None)
    }
}

fn deserialize_required_nullable<'de, T, D>(
    deserializer: D,
) -> std::result::Result<RequiredNullable<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(RequiredNullable)
}

#[derive(Clone, Debug, Deserialize)]
struct SavedItem {
    relative_path: String,
    #[serde(rename = "type")]
    item_type: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ItemSection {
    Keep,
    Delete,
}

impl ItemSection {
    fn label(self) -> &'static str {
        match self {
            Self::Keep => "KEEP",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Clone, Debug)]
struct ItemState {
    item_type: String,
    section: ItemSection,
    is_delete_root: bool,
}

#[derive(Clone, Copy)]
enum ChangeCategory {
    KeepDelete,
    Type,
    DeleteRoot,
    CurrentOnly,
    SavedOnly,
}

impl ChangeCategory {
    fn label(self) -> &'static str {
        match self {
            Self::KeepDelete => "keep/delete section changed",
            Self::Type => "item type changed",
            Self::DeleteRoot => "delete-root membership changed",
            Self::CurrentOnly => "current-side only",
            Self::SavedOnly => "saved-side only",
        }
    }
}

#[derive(Clone)]
struct ItemChange {
    path: String,
    saved: Option<ItemState>,
    current: Option<ItemState>,
}

pub(super) struct PlanComparison {
    pub(super) matches: bool,
    pub(super) report: String,
}

pub(super) fn parse_saved_plan(bytes: &[u8]) -> Result<SavedPlan> {
    check_duplicate_keys(bytes).map_err(|error| invalid_plan_error(&error))?;
    let plan: SavedPlan =
        serde_json::from_slice(bytes).map_err(|error| invalid_plan_error(&error))?;
    if plan.schema_version != SCHEMA_VERSION {
        return Err(
            InputError(format!("Plan file schema_version must be {SCHEMA_VERSION}")).into(),
        );
    }
    validate_integrity(&plan)?;
    Ok(plan)
}

fn invalid_plan_error(error: &serde_json::Error) -> anyhow::Error {
    let message = super::paths::truncate_input_diagnostic(&error.to_string());
    InputError(format!("Plan file is invalid: {message}")).into()
}

fn validate_integrity(plan: &SavedPlan) -> Result<()> {
    if plan.root.is_empty() || plan.root.contains('\0') {
        return Err(
            InputError("Plan file root must be non-empty and contain no NUL".to_owned()).into(),
        );
    }
    validate_guard_fields(plan)?;
    validate_selection_bounds(plan)?;
    validate_item_list(&plan.keep_items, "keep_items")?;
    validate_item_list(&plan.delete_items, "delete_items")?;
    validate_item_list(&plan.delete_roots, "delete_roots")?;

    let keep = unique_item_map(&plan.keep_items, "keep_items")?;
    let delete = unique_item_map(&plan.delete_items, "delete_items")?;
    let roots = unique_item_map(&plan.delete_roots, "delete_roots")?;

    for keep_path in keep.keys() {
        let mut ancestor = *keep_path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            match keep.get(parent) {
                None => {
                    return Err(InputError(
                        "Plan file keep_items is missing a required ancestor".to_owned(),
                    )
                    .into());
                }
                Some(item_type) if *item_type != "directory" => {
                    return Err(InputError(
                        "Plan file keep_items has a non-directory required ancestor".to_owned(),
                    )
                    .into());
                }
                Some(_) => {}
            }
            ancestor = parent;
        }
    }

    if keep.keys().any(|path| delete.contains_key(path)) {
        return Err(InputError(
            "Plan file contains an item in both keep_items and delete_items".to_owned(),
        )
        .into());
    }
    if keep.keys().any(|path| has_root_ancestor(path, &roots)) {
        return Err(
            InputError("Plan file contains a kept descendant of a delete root".to_owned()).into(),
        );
    }
    if plan.direct_match_count > plan.keep_items.len() as u64 {
        return Err(
            InputError("Plan file direct_match_count exceeds keep_items".to_owned()).into(),
        );
    }
    if plan.direct_match_count == 0 && !plan.keep_items.is_empty() {
        return Err(InputError(
            "Plan file direct_match_count is zero but keep_items is not empty".to_owned(),
        )
        .into());
    }
    for (&path, &item_type) in &roots {
        let Some(delete_type) = delete.get(path) else {
            return Err(InputError(
                "Plan file delete_roots contains an item missing from delete_items".to_owned(),
            )
            .into());
        };
        if delete_type != &item_type {
            return Err(InputError(
                "Plan file delete_roots has an item type inconsistent with delete_items".to_owned(),
            )
            .into());
        }
    }
    for path in roots.keys() {
        let mut ancestor = *path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            if roots.contains_key(parent) {
                return Err(InputError(
                    "Plan file delete_roots contains nested deletion roots".to_owned(),
                )
                .into());
            }
            ancestor = parent;
        }
    }
    for path in delete.keys() {
        let mut ancestor = *path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            if let Some(keep_type) = keep.get(parent)
                && *keep_type != "directory"
            {
                return Err(InputError(
                    "Plan file delete_items contains a descendant of a kept non-directory item"
                        .to_owned(),
                )
                .into());
            }
            ancestor = parent;
        }
        let mut ancestor = *path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            if let Some(delete_type) = delete.get(parent) {
                if *delete_type != "directory" {
                    return Err(InputError(
                        "Plan file delete_items contains a descendant of a non-directory item"
                            .to_owned(),
                    )
                    .into());
                }
            } else if let Some(keep_type) = keep.get(parent) {
                if *keep_type != "directory" {
                    return Err(InputError(
                        "Plan file delete_items contains a descendant of a kept non-directory item"
                            .to_owned(),
                    )
                    .into());
                }
            } else {
                return Err(InputError(
                    "Plan file delete_items is missing a required ancestor".to_owned(),
                )
                .into());
            }
            ancestor = parent;
        }
        if has_non_directory_delete_ancestor(path, &delete) {
            return Err(InputError(
                "Plan file delete_items contains a descendant of a non-directory item".to_owned(),
            )
            .into());
        }
        if !roots.contains_key(path) && !has_directory_root_ancestor(path, &roots) {
            return Err(InputError(
                "Plan file delete_items contains an item not covered by delete_roots".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}

fn validate_guard_fields(plan: &SavedPlan) -> Result<()> {
    if let OptionalPlanField::Present(guards) = &plan.guards {
        if guards.is_null() {
            return Err(InputError("Plan file guards must not be null".to_owned()).into());
        }
        let object = guards
            .as_object()
            .ok_or_else(|| InputError("Plan file guards must be a JSON object".to_owned()))?;
        if let Some(require_match) = object.get("require_match")
            && !require_match.is_boolean()
        {
            return Err(
                InputError("Plan file guards.require_match must be a boolean".to_owned()).into(),
            );
        }
        if let Some(max_delete_items) = object.get("max_delete_items")
            && !(max_delete_items.is_null() || max_delete_items.as_u64().is_some())
        {
            return Err(InputError(
                "Plan file guards.max_delete_items must be a non-negative integer or null"
                    .to_owned(),
            )
            .into());
        }
    }
    if let OptionalPlanField::Present(violations) = &plan.guard_violations {
        if violations.is_null() {
            return Err(
                InputError("Plan file guard_violations must not be null".to_owned()).into(),
            );
        }
        let array = violations.as_array().ok_or_else(|| {
            InputError("Plan file guard_violations must be a JSON array".to_owned())
        })?;
        if array.iter().any(|violation| !violation.is_string()) {
            return Err(InputError(
                "Plan file guard_violations entries must be strings".to_owned(),
            )
            .into());
        }
    }
    Ok(())
}

fn validate_selection_bounds(plan: &SavedPlan) -> Result<()> {
    let since = plan
        .selection
        .modified_since
        .0
        .as_deref()
        .map(parse_saved_timestamp)
        .transpose()?;
    let before = plan
        .selection
        .modified_before
        .0
        .as_deref()
        .map(parse_saved_timestamp)
        .transpose()?;
    if let (Some(since), Some(before)) = (since, before)
        && since >= before
    {
        return Err(InputError(
            "Plan file has an empty or reversed modified time range".to_owned(),
        )
        .into());
    }

    if let (Some(at_least), Some(below)) =
        (plan.selection.size_at_least.0, plan.selection.size_below.0)
        && at_least >= below
    {
        return Err(InputError("Plan file has an empty or reversed size range".to_owned()).into());
    }
    if plan.selection.size_below.0 == Some(0) {
        return Err(
            InputError("Plan file has an invalid size_below boundary of zero".to_owned()).into(),
        );
    }
    Ok(())
}

fn parse_saved_timestamp(value: &str) -> Result<Timestamp> {
    if !value.is_ascii() || !value.ends_with('Z') || value.as_bytes().contains(&b'.') {
        return Err(InputError(format!(
            "Plan file has an invalid UTC selection boundary {}",
            super::paths::truncate_input_diagnostic(value)
        ))
        .into());
    }
    let timestamp = value.parse::<Timestamp>().map_err(|error| {
        anyhow::Error::from(InputError(format!(
            "Plan file has an invalid UTC selection boundary {}: {}",
            super::paths::truncate_input_diagnostic(value),
            super::paths::truncate_input_diagnostic(&error.to_string())
        )))
    })?;
    if timestamp.to_string() != value {
        return Err(InputError(format!(
            "Plan file has an invalid UTC selection boundary {}",
            super::paths::truncate_input_diagnostic(value)
        ))
        .into());
    }
    let min: Timestamp = "1601-01-01T00:00:00Z".parse().expect("valid constant");
    let max: Timestamp = "9999-01-01T00:00:00Z".parse().expect("valid constant");
    if timestamp < min || timestamp >= max {
        return Err(InputError(format!(
            "Plan file UTC selection boundary is outside the supported range: {}",
            truncate_input_diagnostic(value)
        ))
        .into());
    }
    Ok(timestamp)
}

fn validate_item_list(items: &[SavedItem], list_name: &str) -> Result<()> {
    let mut previous: Option<&str> = None;
    for item in items {
        validate_relative_path(&item.relative_path, list_name)?;
        if let Some(previous) = previous
            && previous.as_bytes() >= item.relative_path.as_bytes()
        {
            return Err(InputError(format!(
                "Plan file {list_name} must be in relative-path order"
            ))
            .into());
        }
        previous = Some(item.relative_path.as_str());
    }
    Ok(())
}

fn validate_relative_path(path: &str, list_name: &str) -> Result<()> {
    let bytes = path.as_bytes();
    let looks_windows_absolute = cfg!(windows)
        && ((bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
            || (bytes.len() >= 2 && bytes[0] == b'\\')
            || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'));
    let has_windows_separator = cfg!(windows) && path.contains('\\');
    if path.is_empty()
        || path.starts_with('/')
        || looks_windows_absolute
        || has_windows_separator
        || path.contains('\0')
    {
        return Err(InputError(format!(
            "Plan file {list_name} contains an invalid relative_path"
        ))
        .into());
    }
    let has_invalid_component = path
        .split('/')
        .any(|component| component.is_empty() || component == "." || component == "..");
    if has_invalid_component {
        return Err(InputError(format!(
            "Plan file {list_name} contains an invalid relative_path"
        ))
        .into());
    }
    Ok(())
}

fn has_root_ancestor(path: &str, roots: &BTreeMap<&str, &str>) -> bool {
    for (index, byte) in path.bytes().enumerate() {
        if byte == b'/' && roots.contains_key(&path[..index]) {
            return true;
        }
    }
    false
}

fn has_directory_root_ancestor(path: &str, roots: &BTreeMap<&str, &str>) -> bool {
    for (index, byte) in path.bytes().enumerate() {
        if byte == b'/'
            && let Some(item_type) = roots.get(&path[..index])
        {
            return *item_type == "directory";
        }
    }
    false
}

fn has_non_directory_delete_ancestor(path: &str, delete: &BTreeMap<&str, &str>) -> bool {
    for (index, byte) in path.bytes().enumerate() {
        if byte == b'/'
            && delete
                .get(&path[..index])
                .is_some_and(|item_type| *item_type != "directory")
        {
            return true;
        }
    }
    false
}

fn unique_item_map<'a>(
    items: &'a [SavedItem],
    list_name: &str,
) -> Result<BTreeMap<&'a str, &'a str>> {
    let mut result = BTreeMap::new();
    for item in items {
        if !matches!(item.item_type.as_str(), "directory" | "file" | "symlink") {
            return Err(InputError(format!(
                "Plan file {list_name} contains an unsupported item type"
            ))
            .into());
        }
        if result
            .insert(item.relative_path.as_str(), item.item_type.as_str())
            .is_some()
        {
            return Err(InputError(format!(
                "Plan file {list_name} contains a duplicate relative_path"
            ))
            .into());
        }
    }
    Ok(result)
}

fn check_duplicate_keys(bytes: &[u8]) -> std::result::Result<(), serde_json::Error> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    deserializer.deserialize_any(DuplicateKeyChecker)?;
    deserializer.end()
}

#[derive(Clone, Copy)]
struct DuplicateKeyChecker;

impl<'de> DeserializeSeed<'de> for DuplicateKeyChecker {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for DuplicateKeyChecker {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, _: bool) -> std::result::Result<Self::Value, E> {
        Ok(())
    }

    fn visit_i64<E>(self, _: i64) -> std::result::Result<Self::Value, E> {
        Ok(())
    }

    fn visit_u64<E>(self, _: u64) -> std::result::Result<Self::Value, E> {
        Ok(())
    }

    fn visit_f64<E>(self, _: f64) -> std::result::Result<Self::Value, E> {
        Ok(())
    }

    fn visit_str<E>(self, _: &str) -> std::result::Result<Self::Value, E> {
        Ok(())
    }

    fn visit_string<E>(self, _: String) -> std::result::Result<Self::Value, E> {
        Ok(())
    }

    fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
        Ok(())
    }

    fn visit_seq<A>(self, mut sequence: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        while sequence.next_element_seed(DuplicateKeyChecker)?.is_some() {}
        Ok(())
    }

    fn visit_map<A>(self, mut object: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut keys = HashSet::new();
        while let Some(key) = object.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate object key"));
            }
            object.next_value_seed(DuplicateKeyChecker)?;
        }
        Ok(())
    }
}

pub(super) fn compare(
    saved: &SavedPlan,
    current: &RemovalPlan,
    patterns: &[String],
    selection: &Selection,
) -> Result<PlanComparison> {
    let current_root = current
        .root()
        .to_str()
        .context("Current plan root cannot be represented as Unicode")?;
    let current_since = selection
        .modified
        .since
        .as_ref()
        .map(|bound| bound.utc.as_str());
    let current_before = selection
        .modified
        .before
        .as_ref()
        .map(|bound| bound.utc.as_str());
    let current_size_at_least = selection
        .size_range
        .as_ref()
        .and_then(remove_except::SizeRange::at_least);
    let current_size_below = selection
        .size_range
        .as_ref()
        .and_then(remove_except::SizeRange::below);

    let saved_patterns: BTreeSet<&str> = saved
        .selection
        .patterns
        .iter()
        .map(String::as_str)
        .collect();
    let current_patterns: BTreeSet<&str> = patterns.iter().map(String::as_str).collect();
    let added_patterns = sorted_difference(&current_patterns, &saved_patterns);
    let removed_patterns = sorted_difference(&saved_patterns, &current_patterns);

    let mut field_differences = Vec::new();
    if saved.root != current_root {
        field_differences.push(format!(
            "root: saved {}, current {}",
            escaped(&saved.root),
            escaped(current_root)
        ));
    }
    if !added_patterns.is_empty() || !removed_patterns.is_empty() {
        field_differences.push(format!(
            "patterns: {} added, {} removed",
            added_patterns.len(),
            removed_patterns.len()
        ));
    }
    add_option_string_difference(
        &mut field_differences,
        "modified_since",
        saved.selection.modified_since.0.as_deref(),
        current_since,
    );
    add_option_string_difference(
        &mut field_differences,
        "modified_before",
        saved.selection.modified_before.0.as_deref(),
        current_before,
    );
    add_option_u64_difference(
        &mut field_differences,
        "size_at_least",
        saved.selection.size_at_least.0,
        current_size_at_least,
    );
    add_option_u64_difference(
        &mut field_differences,
        "size_below",
        saved.selection.size_below.0,
        current_size_below,
    );
    let current_match_count = current.direct_match_count() as u64;
    if saved.direct_match_count != current_match_count {
        field_differences.push(format!(
            "direct_match_count: saved {}, current {current_match_count}",
            saved.direct_match_count
        ));
    }

    let saved_items = saved_item_states(saved);
    let current_items = current_item_states(current);
    let mut paths: BTreeSet<String> = saved_items.keys().cloned().collect();
    paths.extend(current_items.keys().cloned());
    let mut paths: Vec<_> = paths.into_iter().collect();
    paths.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));

    let mut changes = Vec::new();
    for path in paths {
        let saved_item = saved_items.get(&path).cloned();
        let current_item = current_items.get(&path).cloned();
        if let (Some(saved), Some(current)) = (&saved_item, &current_item)
            && saved.item_type == current.item_type
            && saved.section == current.section
            && saved.is_delete_root == current.is_delete_root
        {
            continue;
        }
        changes.push(ItemChange {
            path,
            saved: saved_item,
            current: current_item,
        });
    }

    let mut category_counts = BTreeMap::new();
    let mut category_examples: BTreeMap<ChangeCategoryKey, Vec<ItemChange>> = BTreeMap::new();
    for change in &changes {
        let category = classify_change(change);
        let key = ChangeCategoryKey::from(category);
        *category_counts.entry(key).or_insert(0_usize) += 1;
        category_examples
            .entry(key)
            .or_default()
            .push(change.clone());
    }

    let new_deletions: Vec<_> = current
        .delete_items()
        .iter()
        .filter(|item| {
            !saved_items
                .get(item.relative_path())
                .is_some_and(|state| state.section == ItemSection::Delete)
        })
        .collect();
    let no_longer_deleted: Vec<_> = saved
        .delete_items
        .iter()
        .filter(|item| {
            !current_items
                .get(&item.relative_path)
                .is_some_and(|state| state.section == ItemSection::Delete)
        })
        .collect();
    let saved_roots: BTreeSet<&str> = saved
        .delete_roots
        .iter()
        .map(|item| item.relative_path.as_str())
        .collect();
    let current_roots: BTreeSet<&str> = current
        .delete_roots()
        .iter()
        .map(|item| item.relative_path())
        .collect();
    let new_roots = sorted_difference(&current_roots, &saved_roots);
    let removed_roots = sorted_difference(&saved_roots, &current_roots);

    let mut report = String::new();
    let matches = field_differences.is_empty() && changes.is_empty();
    if matches {
        report.push_str("Plan verification: compared fields match.\n");
    } else {
        report.push_str("Plan verification: differences found.\n");
        if !field_differences.is_empty() {
            report.push_str("Compared fields:\n");
            for difference in field_differences {
                writeln!(report, "  {difference}").expect("writing to a String cannot fail");
                if difference.starts_with("patterns:") {
                    write_string_examples(&mut report, "added patterns", &added_patterns);
                    write_string_examples(&mut report, "removed patterns", &removed_patterns);
                }
            }
        }
        if !new_deletions.is_empty()
            || !no_longer_deleted.is_empty()
            || !new_roots.is_empty()
            || !removed_roots.is_empty()
        {
            report.push_str("Deletion changes:\n");
            write_new_deletion_examples(&mut report, &new_deletions, &saved_items);
            writeln!(
                report,
                "  deletion targets no longer present: {}",
                no_longer_deleted.len()
            )
            .expect("writing to a String cannot fail");
            writeln!(report, "  new delete roots: {}", new_roots.len())
                .expect("writing to a String cannot fail");
            write_string_examples(&mut report, "new delete root examples", &new_roots);
            writeln!(report, "  delete roots removed: {}", removed_roots.len())
                .expect("writing to a String cannot fail");
            write_string_examples(&mut report, "removed delete root examples", &removed_roots);
            writeln!(
                report,
                "  delete roots: saved {}, current {}",
                saved.delete_roots.len(),
                current.delete_roots().len()
            )
            .expect("writing to a String cannot fail");
        }
        if !changes.is_empty() {
            report.push_str("Item differences:\n");
            for category in [
                ChangeCategoryKey::KeepDelete,
                ChangeCategoryKey::Type,
                ChangeCategoryKey::DeleteRoot,
                ChangeCategoryKey::CurrentOnly,
                ChangeCategoryKey::SavedOnly,
            ] {
                let count = category_counts.get(&category).copied().unwrap_or_default();
                if count == 0 {
                    continue;
                }
                writeln!(report, "  {}: {count}", category.as_category().label())
                    .expect("writing to a String cannot fail");
                if let Some(examples) = category_examples.get(&category) {
                    write_change_examples(&mut report, category.as_category(), examples);
                }
            }
        }
    }

    Ok(PlanComparison { matches, report })
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum ChangeCategoryKey {
    KeepDelete,
    Type,
    DeleteRoot,
    CurrentOnly,
    SavedOnly,
}

impl From<ChangeCategory> for ChangeCategoryKey {
    fn from(category: ChangeCategory) -> Self {
        match category {
            ChangeCategory::KeepDelete => Self::KeepDelete,
            ChangeCategory::Type => Self::Type,
            ChangeCategory::DeleteRoot => Self::DeleteRoot,
            ChangeCategory::CurrentOnly => Self::CurrentOnly,
            ChangeCategory::SavedOnly => Self::SavedOnly,
        }
    }
}

impl ChangeCategoryKey {
    fn as_category(self) -> ChangeCategory {
        match self {
            Self::KeepDelete => ChangeCategory::KeepDelete,
            Self::Type => ChangeCategory::Type,
            Self::DeleteRoot => ChangeCategory::DeleteRoot,
            Self::CurrentOnly => ChangeCategory::CurrentOnly,
            Self::SavedOnly => ChangeCategory::SavedOnly,
        }
    }
}

fn classify_change(change: &ItemChange) -> ChangeCategory {
    match (&change.saved, &change.current) {
        (None, Some(_)) => ChangeCategory::CurrentOnly,
        (Some(_), None) => ChangeCategory::SavedOnly,
        (Some(saved), Some(current)) if saved.item_type != current.item_type => {
            ChangeCategory::Type
        }
        (Some(saved), Some(current)) if saved.section != current.section => {
            ChangeCategory::KeepDelete
        }
        (Some(_), Some(_)) => ChangeCategory::DeleteRoot,
        (None, None) => unreachable!("a changed path must exist in one plan"),
    }
}

fn saved_item_states(plan: &SavedPlan) -> BTreeMap<String, ItemState> {
    let mut result = BTreeMap::new();
    for item in &plan.keep_items {
        result.insert(
            item.relative_path.clone(),
            ItemState {
                item_type: item.item_type.clone(),
                section: ItemSection::Keep,
                is_delete_root: false,
            },
        );
    }
    let root_paths: HashSet<&str> = plan
        .delete_roots
        .iter()
        .map(|item| item.relative_path.as_str())
        .collect();
    for item in &plan.delete_items {
        result.insert(
            item.relative_path.clone(),
            ItemState {
                item_type: item.item_type.clone(),
                section: ItemSection::Delete,
                is_delete_root: root_paths.contains(item.relative_path.as_str()),
            },
        );
    }
    result
}

fn current_item_states(plan: &RemovalPlan) -> BTreeMap<String, ItemState> {
    let mut result = BTreeMap::new();
    for item in plan.keep_items() {
        result.insert(
            item.relative_path().to_owned(),
            ItemState {
                item_type: item_type_name(item.item_type()).to_owned(),
                section: ItemSection::Keep,
                is_delete_root: false,
            },
        );
    }
    let root_paths: HashSet<&str> = plan
        .delete_roots()
        .iter()
        .map(PlannedItem::relative_path)
        .collect();
    for item in plan.delete_items() {
        result.insert(
            item.relative_path().to_owned(),
            ItemState {
                item_type: item_type_name(item.item_type()).to_owned(),
                section: ItemSection::Delete,
                is_delete_root: root_paths.contains(item.relative_path()),
            },
        );
    }
    result
}

fn item_type_name(item_type: ItemType) -> &'static str {
    match item_type {
        ItemType::Directory => "directory",
        ItemType::File => "file",
        ItemType::Symlink => "symlink",
    }
}

fn add_option_string_difference(
    differences: &mut Vec<String>,
    name: &str,
    saved: Option<&str>,
    current: Option<&str>,
) {
    if saved != current {
        differences.push(format!(
            "{name}: saved {}, current {}",
            format_option_str(saved),
            format_option_str(current)
        ));
    }
}

fn add_option_u64_difference(
    differences: &mut Vec<String>,
    name: &str,
    saved: Option<u64>,
    current: Option<u64>,
) {
    if saved != current {
        differences.push(format!(
            "{name}: saved {}, current {}",
            format_option_u64(saved),
            format_option_u64(current)
        ));
    }
}

fn format_option_str(value: Option<&str>) -> String {
    value.map_or_else(|| "null".to_owned(), escaped)
}

fn format_option_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "null".to_owned(), |value| value.to_string())
}

fn escaped(value: &str) -> String {
    escape_input_diagnostic(value)
}

fn sorted_difference(left: &BTreeSet<&str>, right: &BTreeSet<&str>) -> Vec<String> {
    let mut difference: Vec<_> = left
        .difference(right)
        .map(|value| (*value).to_owned())
        .collect();
    difference.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    difference
}

fn write_string_examples(report: &mut String, label: &str, values: &[String]) {
    if values.is_empty() {
        return;
    }
    let count = values.len();
    let examples = values
        .iter()
        .take(MAX_EXAMPLES)
        .map(|value| escaped(value))
        .collect::<Vec<_>>()
        .join(", ");
    let omitted = count.saturating_sub(MAX_EXAMPLES);
    writeln!(
        report,
        "  {label}: {examples}{}",
        if omitted > 0 {
            format!("; {omitted} more")
        } else {
            String::new()
        }
    )
    .expect("writing to a String cannot fail");
}

fn write_new_deletion_examples(
    report: &mut String,
    items: &[&PlannedItem],
    saved: &BTreeMap<String, ItemState>,
) {
    if items.is_empty() {
        return;
    }
    writeln!(report, "  newly targeted for deletion: {}", items.len())
        .expect("writing to a String cannot fail");
    for item in items.iter().take(MAX_EXAMPLES) {
        let path = escaped(item.relative_path());
        let previous = saved.get(item.relative_path());
        let current_type = item_type_name(item.item_type());
        let reason = match previous {
            Some(previous) if previous.section == ItemSection::Keep => {
                if previous.item_type == current_type {
                    " (KEEP -> DELETE; type unchanged)".to_owned()
                } else {
                    format!(
                        " (KEEP -> DELETE; type: {} -> {current_type})",
                        previous.item_type
                    )
                }
            }
            Some(_) => String::new(),
            None => " (current-side only)".to_owned(),
        };
        writeln!(report, "    {path} [{current_type}]{reason}")
            .expect("writing to a String cannot fail");
    }
    write_omitted_count(report, items.len());
}

fn write_change_examples(report: &mut String, category: ChangeCategory, examples: &[ItemChange]) {
    for change in examples.iter().take(MAX_EXAMPLES) {
        let detail = match (&change.saved, &change.current, category) {
            (Some(saved), Some(current), ChangeCategory::KeepDelete) => {
                format!("{} -> {}", saved.section.label(), current.section.label())
            }
            (Some(saved), Some(current), ChangeCategory::Type) => {
                format!("{} -> {}", saved.item_type, current.item_type)
            }
            (Some(saved), Some(current), ChangeCategory::DeleteRoot) => format!(
                "{} -> {}",
                if saved.is_delete_root {
                    "delete root"
                } else {
                    "nested deletion target"
                },
                if current.is_delete_root {
                    "delete root"
                } else {
                    "nested deletion target"
                }
            ),
            (None, Some(current), ChangeCategory::CurrentOnly) => {
                format!("{} [{}]", current.section.label(), current.item_type)
            }
            (Some(saved), None, ChangeCategory::SavedOnly) => {
                format!("{} [{}]", saved.section.label(), saved.item_type)
            }
            _ => continue,
        };
        writeln!(report, "    {} ({detail})", escaped(&change.path))
            .expect("writing to a String cannot fail");
    }
    write_omitted_count(report, examples.len());
}

fn write_omitted_count(report: &mut String, total: usize) {
    let omitted = total.saturating_sub(MAX_EXAMPLES);
    if omitted > 0 {
        writeln!(report, "    ... {omitted} more omitted.")
            .expect("writing to a String cannot fail");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChangeCategory, ItemChange, ItemSection, ItemState, SavedPlan, classify_change,
        parse_saved_plan, parse_saved_timestamp,
    };

    fn valid_plan() -> &'static str {
        #[cfg(windows)]
        {
            r#"{
          "schema_version": 2,
          "root": "C:/work",
          "direct_match_count": 1,
          "selection": {
            "patterns": ["keep.txt"],
            "modified_since": null,
            "modified_before": null,
            "size_at_least": null,
            "size_below": null
          },
          "keep_items": [{"relative_path":"keep.txt","type":"file"}],
          "delete_items": [{"relative_path":"remove.txt","type":"file"}],
          "delete_roots": [{"relative_path":"remove.txt","type":"file"}]
        }"#
        }
        #[cfg(unix)]
        {
            r#"{
          "schema_version": 2,
          "root": "/work",
          "direct_match_count": 1,
          "selection": {
            "patterns": ["keep.txt"],
            "modified_since": null,
            "modified_before": null,
            "size_at_least": null,
            "size_below": null
          },
          "keep_items": [{"relative_path":"keep.txt","type":"file"}],
          "delete_items": [{"relative_path":"remove.txt","type":"file"}],
          "delete_roots": [{"relative_path":"remove.txt","type":"file"}]
        }"#
        }
    }

    #[test]
    fn rejects_duplicate_keys_inside_unknown_fields_at_any_depth() {
        let input = valid_plan().replace(
            "\"keep_items\":",
            "\"extensions\":{\"nested\":[{\"x\":1,\"x\":2}]},\"keep_items\":",
        );
        let error = parse_saved_plan(input.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("duplicate object key"));

        let input = valid_plan().replace(
            "\"root\":",
            "\"guards\":{\"settings\":{\"name\":\"x\",\"name\":\"y\"}},\"root\":",
        );
        let error = parse_saved_plan(input.as_bytes()).unwrap_err();
        assert!(error.to_string().contains("duplicate object key"));
    }

    #[test]
    fn accepts_nonduplicated_unknown_fields_but_rejects_unknown_selection_fields() {
        let input = valid_plan().replace(
            "\"root\":",
            "\"extensions\":{\"nested\":[{\"x\":1}]},\"root\":",
        );
        parse_saved_plan(input.as_bytes()).unwrap();

        let input =
            valid_plan().replace("\"patterns\":", "\"future_selection\":true,\"patterns\":");
        assert!(parse_saved_plan(input.as_bytes()).is_err());
    }

    #[test]
    fn requires_nullable_selection_keys_and_checks_collection_integrity() {
        let missing = valid_plan().replace("\"modified_before\": null,", "");
        assert!(parse_saved_plan(missing.as_bytes()).is_err());

        let too_many_direct_matches =
            valid_plan().replace("\"direct_match_count\": 1", "\"direct_match_count\": 2");
        assert!(parse_saved_plan(too_many_direct_matches.as_bytes()).is_err());

        let overlap = valid_plan().replace(
            "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
            "\"keep_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
        );
        assert!(parse_saved_plan(overlap.as_bytes()).is_err());

        let root_missing = valid_plan().replace(
            "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
            "\"delete_roots\": [{\"relative_path\":\"missing.txt\",\"type\":\"file\"}]",
        );
        assert!(parse_saved_plan(root_missing.as_bytes()).is_err());
    }

    #[test]
    fn requires_delete_roots_to_cover_deletion_items_without_nesting() {
        let no_roots = valid_plan().replace(
            "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
            "\"delete_roots\": []",
        );
        assert!(parse_saved_plan(no_roots.as_bytes()).is_err());

        let uncovered_item = valid_plan().replace(
            "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
            "\"delete_items\": [{\"relative_path\":\"other.txt\",\"type\":\"file\"},{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
        );
        let error = parse_saved_plan(uncovered_item.as_bytes()).unwrap_err();
        assert!(
            error.to_string().contains("not covered by delete_roots"),
            "{error}"
        );

        let nested_roots = valid_plan()
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"dir\",\"type\":\"directory\"},{\"relative_path\":\"dir/child.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"dir\",\"type\":\"directory\"},{\"relative_path\":\"dir/child.txt\",\"type\":\"file\"}]",
            );
        assert!(parse_saved_plan(nested_roots.as_bytes()).is_err());

        let valid_directory_root = valid_plan()
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"dir\",\"type\":\"directory\"},{\"relative_path\":\"dir/child.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"dir\",\"type\":\"directory\"}]",
            );
        assert!(parse_saved_plan(valid_directory_root.as_bytes()).is_ok());

        let descendant_of_file = valid_plan()
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"},{\"relative_path\":\"remove.txt/child.txt\",\"type\":\"file\"}]",
            );
        assert!(parse_saved_plan(descendant_of_file.as_bytes()).is_err());
    }

    #[test]
    fn rejects_delete_items_missing_required_ancestors() {
        let missing = valid_plan()
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"a/b/c\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"a/b/c\",\"type\":\"file\"}]",
            );
        let error = parse_saved_plan(missing.as_bytes()).unwrap_err();
        assert!(
            error.to_string().contains("missing a required ancestor"),
            "{error}"
        );
    }

    #[test]
    fn rejects_keep_items_missing_required_ancestors() {
        let missing = valid_plan().replace(
            "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
            "\"keep_items\": [{\"relative_path\":\"dir/child.txt\",\"type\":\"file\"}]",
        );
        let error = parse_saved_plan(missing.as_bytes()).unwrap_err();
        assert!(
            error.to_string().contains("missing a required ancestor"),
            "{error}"
        );
    }

    #[test]
    fn permits_keep_directory_with_delete_child() {
        let valid = valid_plan()
            .replace(
                "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
                "\"keep_items\": [{\"relative_path\":\"dir\",\"type\":\"directory\"},{\"relative_path\":\"dir/keep.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"dir/remove.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"dir/remove.txt\",\"type\":\"file\"}]",
            );
        assert!(parse_saved_plan(valid.as_bytes()).is_ok());
    }

    #[test]
    fn rejects_delete_descendants_of_kept_non_directory_items() {
        for keep_type in ["file", "symlink"] {
            let invalid = valid_plan()
                .replace(
                    "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
                    &format!(
                        "\"keep_items\": [{{\"relative_path\":\"a\",\"type\":\"{keep_type}\"}}]"
                    ),
                )
                .replace(
                    "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                    "\"delete_items\": [{\"relative_path\":\"a/b\",\"type\":\"file\"}]",
                )
                .replace(
                    "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                    "\"delete_roots\": [{\"relative_path\":\"a/b\",\"type\":\"file\"}]",
                );
            let error = parse_saved_plan(invalid.as_bytes()).unwrap_err();
            assert!(error.to_string().contains("kept non-directory"), "{error}");
        }
    }

    #[test]
    fn rejects_keep_items_beneath_delete_roots() {
        let kept_descendant = valid_plan()
            .replace(
                "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
                "\"keep_items\": [{\"relative_path\":\"dir/child.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"dir\",\"type\":\"directory\"},{\"relative_path\":\"dir/file.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"dir\",\"type\":\"directory\"}]",
            );
        assert!(parse_saved_plan(kept_descendant.as_bytes()).is_err());

        let kept_beneath_file_root = valid_plan()
            .replace(
                "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
                "\"keep_items\": [{\"relative_path\":\"file/child.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"file\",\"type\":\"file\"},{\"relative_path\":\"other.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"file\",\"type\":\"file\"},{\"relative_path\":\"other.txt\",\"type\":\"file\"}]",
            );
        assert!(parse_saved_plan(kept_beneath_file_root.as_bytes()).is_err());
    }

    #[test]
    fn rejects_delete_items_nested_beneath_non_directory_items() {
        let descendant_of_symlink = valid_plan()
            .replace(
                "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_items\": [{\"relative_path\":\"dir\",\"type\":\"directory\"},{\"relative_path\":\"dir/link\",\"type\":\"symlink\"},{\"relative_path\":\"dir/link/child.txt\",\"type\":\"file\"}]",
            )
            .replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"dir\",\"type\":\"directory\"}]",
            );
        assert!(parse_saved_plan(descendant_of_symlink.as_bytes()).is_err());
    }

    #[test]
    fn classify_change_covers_each_required_category() {
        let keep = ItemState {
            item_type: "file".to_owned(),
            section: ItemSection::Keep,
            is_delete_root: false,
        };
        let delete = ItemState {
            item_type: "file".to_owned(),
            section: ItemSection::Delete,
            is_delete_root: true,
        };
        let directory = ItemState {
            item_type: "directory".to_owned(),
            section: ItemSection::Keep,
            is_delete_root: false,
        };
        assert!(matches!(
            classify_change(&ItemChange {
                path: "a".to_owned(),
                saved: Some(keep.clone()),
                current: Some(delete.clone()),
            }),
            ChangeCategory::KeepDelete
        ));
        assert!(matches!(
            classify_change(&ItemChange {
                path: "a".to_owned(),
                saved: Some(directory.clone()),
                current: Some(keep.clone()),
            }),
            ChangeCategory::Type
        ));
        assert!(matches!(
            classify_change(&ItemChange {
                path: "a".to_owned(),
                saved: Some(delete.clone()),
                current: Some(ItemState {
                    item_type: "file".to_owned(),
                    section: ItemSection::Delete,
                    is_delete_root: false,
                }),
            }),
            ChangeCategory::DeleteRoot
        ));
        assert!(matches!(
            classify_change(&ItemChange {
                path: "a".to_owned(),
                saved: None,
                current: Some(delete.clone()),
            }),
            ChangeCategory::CurrentOnly
        ));
        assert!(matches!(
            classify_change(&ItemChange {
                path: "a".to_owned(),
                saved: Some(delete),
                current: None,
            }),
            ChangeCategory::SavedOnly
        ));
    }

    #[test]
    fn permits_optional_guards_and_unknown_nested_fields() {
        let input = valid_plan().replace(
            "\"schema_version\": 2,",
            "\"schema_version\": 2, \"guards\": {\"future\": [1, 2]},",
        );
        let plan: SavedPlan = parse_saved_plan(input.as_bytes()).unwrap();
        assert_eq!(plan.direct_match_count, 1);

        let older = valid_plan().replace(
            "            \"modified_before\": null,\n            \"size_at_least\": null,\n            \"size_below\": null\n",
            "            \"modified_before\": null\n",
        );
        match parse_saved_plan(older.as_bytes()) {
            Ok(_) => {}
            Err(error) => panic!("older plan should be accepted: {error:#}"),
        }
    }

    #[test]
    fn rejects_zero_direct_match_with_keep_items() {
        let invalid =
            valid_plan().replace("\"direct_match_count\": 1", "\"direct_match_count\": 0");
        assert!(parse_saved_plan(invalid.as_bytes()).is_err());
    }

    #[test]
    fn rejects_invalid_present_guard_fields() {
        for invalid in [
            valid_plan().replace(
                "\"schema_version\": 2,",
                "\"schema_version\": 2, \"guards\": [],",
            ),
            valid_plan().replace(
                "\"schema_version\": 2,",
                "\"schema_version\": 2, \"guards\": {\"require_match\": 1},",
            ),
            valid_plan().replace(
                "\"schema_version\": 2,",
                "\"schema_version\": 2, \"guards\": {\"max_delete_items\": -1},",
            ),
            valid_plan().replace(
                "\"schema_version\": 2,",
                "\"schema_version\": 2, \"guard_violations\": {},",
            ),
            valid_plan().replace(
                "\"schema_version\": 2,",
                "\"schema_version\": 2, \"guard_violations\": [1],",
            ),
            valid_plan().replace(
                "\"schema_version\": 2,",
                "\"schema_version\": 2, \"guards\": null,",
            ),
            valid_plan().replace(
                "\"schema_version\": 2,",
                "\"schema_version\": 2, \"guard_violations\": null,",
            ),
        ] {
            assert!(parse_saved_plan(invalid.as_bytes()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn rejects_unsupported_schema_and_duplicate_item_paths() {
        let unsupported = valid_plan().replace("\"schema_version\": 2", "\"schema_version\": 3");
        assert!(parse_saved_plan(unsupported.as_bytes()).is_err());

        let duplicate = valid_plan().replace(
            "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
            "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"},{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
        );
        assert!(parse_saved_plan(duplicate.as_bytes()).is_err());
    }

    #[test]
    fn rejects_invalid_required_field_types_and_item_consistency() {
        #[cfg(windows)]
        let invalid_root = valid_plan().replace("\"root\": \"C:/work\"", "\"root\": null");
        #[cfg(unix)]
        let invalid_root = valid_plan().replace("\"root\": \"/work\"", "\"root\": null");
        assert!(parse_saved_plan(invalid_root.as_bytes()).is_err());
        let nul_root = valid_plan().replace(
            if cfg!(windows) {
                "\"root\": \"C:/work\""
            } else {
                "\"root\": \"/work\""
            },
            "\"root\": \"work\\u0000root\"",
        );
        assert!(parse_saved_plan(nul_root.as_bytes()).is_err());

        for invalid in [
            valid_plan().replace("\"direct_match_count\": 1", "\"direct_match_count\": -1"),
            valid_plan().replace("\"direct_match_count\": 1", "\"direct_match_count\": 1.0"),
            valid_plan().replace("\"patterns\": [\"keep.txt\"]", "\"patterns\": \"keep.txt\""),
            valid_plan().replace("\"size_at_least\": null", "\"size_at_least\": \"1\""),
            valid_plan().replace(
                "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
                "\"keep_items\": {}",
            ),
            valid_plan().replace("\"type\":\"file\"", "\"type\":\"device\""),
            valid_plan().replace(
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
                "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"directory\"}]",
            ),
        ] {
            assert!(parse_saved_plan(invalid.as_bytes()).is_err(), "{invalid}");
        }

        assert!(parse_saved_plan(b"{").is_err());
    }

    #[test]
    fn rejects_invalid_relative_paths_and_unsorted_item_lists() {
        for invalid in [
            valid_plan().replace(
                "\"relative_path\":\"keep.txt\"",
                "\"relative_path\":\"../keep.txt\"",
            ),
            valid_plan().replace(
                "\"relative_path\":\"keep.txt\"",
                "\"relative_path\":\"/keep.txt\"",
            ),
            valid_plan().replace("\"relative_path\":\"keep.txt\"", "\"relative_path\":\"\""),
        ] {
            assert!(parse_saved_plan(invalid.as_bytes()).is_err(), "{invalid}");
        }

        #[cfg(windows)]
        for invalid in [
            valid_plan().replace(
                "\"relative_path\":\"keep.txt\"",
                "\"relative_path\":\"C:\\\\keep.txt\"",
            ),
            valid_plan().replace(
                "\"relative_path\":\"keep.txt\"",
                "\"relative_path\":\"C:file.txt\"",
            ),
            valid_plan().replace(
                "\"relative_path\":\"keep.txt\"",
                "\"relative_path\":\"\\\\\\\\server\\\\share\\\\keep.txt\"",
            ),
            valid_plan().replace(
                "\"relative_path\":\"keep.txt\"",
                "\"relative_path\":\"dir\\\\..\\\\file.txt\"",
            ),
            valid_plan().replace(
                "\"relative_path\":\"keep.txt\"",
                "\"relative_path\":\"dir\\\\child.txt\"",
            ),
        ] {
            assert!(parse_saved_plan(invalid.as_bytes()).is_err(), "{invalid}");
        }

        #[cfg(unix)]
        {
            let valid_unix_name = valid_plan().replace(
                "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
                "\"keep_items\": [{\"relative_path\":\"C:\",\"type\":\"directory\"},{\"relative_path\":\"C:/keep.txt\",\"type\":\"file\"}]",
            );
            assert!(parse_saved_plan(valid_unix_name.as_bytes()).is_ok());
            let valid_unix_backslash = valid_plan().replace(
                "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
                "\"keep_items\": [{\"relative_path\":\"dir\",\"type\":\"directory\"},{\"relative_path\":\"dir\\\\child.txt\",\"type\":\"file\"}]",
            );
            assert!(parse_saved_plan(valid_unix_backslash.as_bytes()).is_ok());
        }

        let unsorted = valid_plan().replace(
            "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
            "\"keep_items\": [{\"relative_path\":\"z.txt\",\"type\":\"file\"},{\"relative_path\":\"a.txt\",\"type\":\"file\"}]",
        );
        assert!(parse_saved_plan(unsorted.as_bytes()).is_err());
    }

    #[test]
    fn rejects_invalid_or_reversed_saved_selection_bounds() {
        for invalid in [
            valid_plan().replace(
                "\"modified_since\": null",
                "\"modified_since\": \"not-a-time\"",
            ),
            valid_plan().replace(
                "\"modified_since\": null",
                "\"modified_since\": \"2026-01-01T00:00:00.123Z\"",
            ),
            valid_plan().replace(
                "\"modified_since\": null",
                "\"modified_since\": \"2026-01-01T00:00:00+09:00\"",
            ),
            valid_plan()
                .replace(
                    "\"modified_since\": null",
                    "\"modified_since\": \"2026-01-01T00:00:00Z\"",
                )
                .replace(
                    "\"modified_before\": null",
                    "\"modified_before\": \"2026-01-01T00:00:00Z\"",
                ),
            valid_plan()
                .replace("\"size_at_least\": null", "\"size_at_least\": 10")
                .replace("\"size_below\": null", "\"size_below\": 10"),
            valid_plan()
                .replace("\"size_at_least\": null", "\"size_at_least\": 0")
                .replace("\"size_below\": null", "\"size_below\": 0"),
            valid_plan().replace("\"size_below\": null", "\"size_below\": 0"),
        ] {
            assert!(parse_saved_plan(invalid.as_bytes()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn rejects_empty_roots_and_bounds_long_timestamp_diagnostics() {
        let empty_root = valid_plan().replace(
            if cfg!(windows) {
                "\"root\": \"C:/work\""
            } else {
                "\"root\": \"/work\""
            },
            "\"root\": \"\"",
        );
        assert!(parse_saved_plan(empty_root.as_bytes()).is_err());

        let huge = format!("{}Z", "x".repeat(4096));
        let error = parse_saved_timestamp(&huge).unwrap_err();
        let message = error.to_string();
        assert!(message.len() < 700, "{message}");
        assert!(
            message.contains("invalid UTC selection boundary"),
            "{message}"
        );

        let control_error = parse_saved_timestamp("2026\n2027Z").unwrap_err();
        let diagnostic = super::super::error::format_anyhow_diagnostic(&control_error);
        assert!(diagnostic.contains(r"\n"), "{diagnostic}");
        assert!(!diagnostic.contains("2026\n2027Z"), "{diagnostic}");
    }

    #[test]
    fn rejects_unsorted_keep_delete_and_root_lists() {
        let keep = valid_plan().replace(
            "\"keep_items\": [{\"relative_path\":\"keep.txt\",\"type\":\"file\"}]",
            "\"keep_items\": [{\"relative_path\":\"z.txt\",\"type\":\"file\"},{\"relative_path\":\"a.txt\",\"type\":\"file\"}]",
        );
        assert!(parse_saved_plan(keep.as_bytes()).is_err());

        let delete = valid_plan().replace(
            "\"delete_items\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
            "\"delete_items\": [{\"relative_path\":\"z.txt\",\"type\":\"file\"},{\"relative_path\":\"a.txt\",\"type\":\"file\"}]",
        );
        assert!(parse_saved_plan(delete.as_bytes()).is_err());

        let roots = valid_plan().replace(
            "\"delete_roots\": [{\"relative_path\":\"remove.txt\",\"type\":\"file\"}]",
            "\"delete_roots\": [{\"relative_path\":\"z.txt\",\"type\":\"file\"},{\"relative_path\":\"a.txt\",\"type\":\"file\"}]",
        );
        assert!(parse_saved_plan(roots.as_bytes()).is_err());
    }

    #[test]
    #[ignore = "manual typed-plan parser resource measurement"]
    fn typed_plan_parser_resource_measurement() {
        let path = std::env::var_os("REMOVE_EXCEPT_VERIFY_PLAN_MEASURE_FILE")
            .expect("set the plan fixture path for this measurement");
        let bytes = std::fs::read(path).expect("read the plan fixture");
        let start = std::time::Instant::now();
        let result = parse_saved_plan(&bytes);
        let elapsed = start.elapsed();
        if std::env::var_os("REMOVE_EXCEPT_VERIFY_PLAN_EXPECT_DUPLICATE").is_some() {
            let error = result.expect_err("the fixture must contain a duplicate key");
            assert!(error.to_string().contains("duplicate object key"));
            eprintln!(
                "typed parser: {} bytes, duplicate rejected, {:.3} s",
                bytes.len(),
                elapsed.as_secs_f64()
            );
        } else {
            let plan = result.expect("parse the plan fixture");
            eprintln!(
                "typed parser: {} bytes, {} keep items, {:.3} s",
                bytes.len(),
                plan.keep_items.len(),
                elapsed.as_secs_f64()
            );
            std::hint::black_box(plan);
        }
    }
}
