//! Pure planning layer. Reads tags, groups them, and says where things should
//! go. Never writes, never connects to anything, never guesses without
//! recording that it guessed.

pub mod model;
pub mod plan;
pub mod sanitize;
pub mod scan;

pub use model::{Album, Issue, Plan, Provenanced, Source, Status, Track};
pub use plan::{build, PlanOptions};
pub use sanitize::{SanitizeOptions, TargetFs};
pub use scan::{embedded_art, scan, ScanResult};

use std::path::Path;

/// Scan a directory and produce a plan in one call.
pub fn plan_directory(root: &Path, opts: &PlanOptions) -> Plan {
    let result = scan::scan(root);
    plan::build(result.tracks, &result.non_audio, root, opts)
}
