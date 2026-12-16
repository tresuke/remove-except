use super::paths::escape_control_characters;
use super::safety::{GuardSettings, SafetyGuardViolation};
use super::selection::Selection;
use anyhow::{Context, Result};
use remove_except::{ItemType, PlannedItem, RemovalPlan, SizeRange};
use serde::Serialize;
use std::path::Path;

const JSON_SCHEMA_VERSION: u32 = 2;

#[derive(Serialize)]
struct JsonPlan<'a> {
    schema_version: u32,
    root: &'a str,
    direct_match_count: usize,
    guards: JsonSafetyGuards,
    guard_violations: Vec<&'static str>,
    selection: JsonSelection<'a>,
    keep_items: Vec<JsonItem<'a>>,
    delete_items: Vec<JsonItem<'a>>,
    delete_roots: Vec<JsonItem<'a>>,
}

#[derive(Serialize)]
pub(super) struct JsonSafetyGuards {
    require_match: bool,
    max_delete_items: Option<u64>,
}

impl From<GuardSettings> for JsonSafetyGuards {
    fn from(settings: GuardSettings) -> Self {
        Self {
            require_match: settings.require_match,
            max_delete_items: settings.max_delete_items,
        }
    }
}

#[derive(Serialize)]
struct JsonSelection<'a> {
    patterns: &'a [String],
    modified_since: Option<&'a str>,
    modified_before: Option<&'a str>,
    size_at_least: Option<u64>,
    size_below: Option<u64>,
}

#[derive(Serialize)]
struct JsonItem<'a> {
    relative_path: &'a str,
    #[serde(rename = "type")]
    item_type: &'static str,
}

/// Serializes the complete plan, failing if any path cannot be represented as Unicode.
pub(super) fn json_plan_text(
    plan: &RemovalPlan,
    patterns: &[String],
    selection: &Selection,
    guards: JsonSafetyGuards,
    guard_violations: &[SafetyGuardViolation],
) -> Result<String> {
    let root = unicode_path(plan.root())?;
    let json_plan = JsonPlan {
        schema_version: JSON_SCHEMA_VERSION,
        root,
        direct_match_count: plan.direct_match_count(),
        guards,
        guard_violations: guard_violations
            .iter()
            .map(SafetyGuardViolation::json_name)
            .collect(),
        selection: JsonSelection {
            patterns,
            modified_since: selection
                .modified
                .since
                .as_ref()
                .map(|value| value.utc.as_str()),
            modified_before: selection
                .modified
                .before
                .as_ref()
                .map(|value| value.utc.as_str()),
            size_at_least: selection.size_range.as_ref().and_then(SizeRange::at_least),
            size_below: selection.size_range.as_ref().and_then(SizeRange::below),
        },
        keep_items: json_items(plan.keep_items())?,
        delete_items: json_items(plan.delete_items())?,
        delete_roots: json_items(plan.delete_roots())?,
    };
    let mut text = serde_json::to_string_pretty(&json_plan).context("Failed to serialize plan")?;
    text.push('\n');
    Ok(text)
}

fn json_items(items: &[PlannedItem]) -> Result<Vec<JsonItem<'_>>> {
    items
        .iter()
        .map(|item| {
            unicode_path(item.path())?;
            Ok(JsonItem {
                relative_path: item.relative_path(),
                item_type: json_item_type(item.item_type()),
            })
        })
        .collect()
}

fn unicode_path(path: &Path) -> Result<&str> {
    path.to_str().with_context(|| {
        format!(
            "Path cannot be represented as Unicode in JSON output; nothing was printed or removed: {}",
            escape_control_characters(&path.to_string_lossy())
        )
    })
}

fn json_item_type(item_type: ItemType) -> &'static str {
    match item_type {
        ItemType::Directory => "directory",
        ItemType::File => "file",
        ItemType::Symlink => "symlink",
    }
}
