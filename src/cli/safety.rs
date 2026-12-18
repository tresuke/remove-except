use remove_except::RemovalPlan;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct GuardSettings {
    pub(super) require_match: bool,
    pub(super) max_delete_items: Option<u64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum SafetyGuardViolation {
    RequireMatch,
    MaxDeleteItems { actual: u64, maximum: u64 },
}

impl SafetyGuardViolation {
    pub(super) fn json_name(&self) -> &'static str {
        match self {
            Self::RequireMatch => "require_match",
            Self::MaxDeleteItems { .. } => "max_delete_items",
        }
    }
}

/// Evaluates both guards against the same plan, counting all deletion items, not just roots.
pub(super) fn evaluate(plan: &RemovalPlan, settings: &GuardSettings) -> Vec<SafetyGuardViolation> {
    let mut violations = Vec::new();
    if settings.require_match && plan.direct_match_count() == 0 {
        violations.push(SafetyGuardViolation::RequireMatch);
    }
    if let Some(maximum) = settings.max_delete_items {
        let actual = u64::try_from(plan.delete_items().len()).unwrap_or(u64::MAX);
        if actual > maximum {
            violations.push(SafetyGuardViolation::MaxDeleteItems { actual, maximum });
        }
    }
    violations
}
