//! What the ways to make a new archive out of an old one have in common.

use std::io;
use std::path::{Path, PathBuf};

use crate::download_mark;
use crate::formats::report;
use crate::progress::ProgressTracker;
use crate::volume::ArchiveSink;

/// Put the mark of the old archive on the new one.
pub(super) fn pass_on_mark(
    volumes: &[PathBuf],
    sink: &mut ArchiveSink,
    name: &Path,
    tracker: &ProgressTracker,
    skipped: &mut Vec<crate::model::SkippedEntry>,
) -> io::Result<()> {
    if !download_mark::pass_on(volumes, sink.temp()?) {
        tracker.set_unmarked_files(1);
        if cfg!(not(windows)) {
            report(skipped, &name.to_string_lossy(), download_mark::LOST);
        }
    }
    Ok(())
}
