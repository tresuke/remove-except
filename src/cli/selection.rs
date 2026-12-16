use anyhow::Result;
use remove_except::{PlanOptions, SizeRange};

use super::args::Args;
use super::datetime;

pub(super) struct Selection {
    pub(super) modified: datetime::Selection,
    pub(super) size_range: Option<SizeRange>,
    pub(super) options: PlanOptions,
}

impl Selection {
    pub(super) fn is_active(&self) -> bool {
        self.modified.is_active() || self.size_range.is_some()
    }
}

pub(super) fn resolve(args: &Args) -> Result<Selection> {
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
