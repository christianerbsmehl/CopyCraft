use copycraft_rip::RipReport;
use serde::Serialize;

use crate::{time::utc, Gaps, Rip, TrackFile};

/// Version of the JSON log. The report within has a version of its own.
pub const LOG_SCHEMA: u32 = 1;

#[derive(Serialize)]
struct Log<'a> {
    schema: u32,
    program: &'static str,
    version: &'static str,
    created: String,
    encoding: &'a str,
    gaps: Gaps,
    files: &'a [TrackFile],
    report: &'a RipReport,
}

/// Holds every decision of the engine: `replay_grades` gets the same grades from its events.
pub fn json_log(rip: &Rip<'_>) -> serde_json::Result<String> {
    let mut text = serde_json::to_string(&Log {
        schema: LOG_SCHEMA,
        program: "CopyCraft",
        version: env!("CARGO_PKG_VERSION"),
        created: utc(rip.created),
        encoding: rip.encoding,
        gaps: rip.gaps,
        files: rip.files,
        report: rip.report,
    })?;
    text.push('\n');
    Ok(text)
}
