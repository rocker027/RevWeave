//! Overlap first reads of independent, untracked files. Warm scans keep
//! their single attribute stack and memo, without spawning or waiting.
use super::{
    AddedLines, CancellationToken, FileStatus, FileStatusKind, Found, LineStatsMemo, MemoScan,
    ReadIdentity, WorktreeReader,
};
use std::sync::Mutex;

const MIN_FILES: usize = 512;
// Limit temporary identities and counts even on repositories with millions of paths.
pub(super) const BATCH_SIZE: usize = 8192;
const MAX_READERS: usize = 4;
const SMALL_FILE: u64 = 256 * 1024;

// A second repository proceeds on its own thread rather than waiting or
// multiplying the number of concurrent disk reads.
static READERS: Mutex<()> = Mutex::new(());
type Prepared = Option<(Option<ReadIdentity>, AddedLines)>;

pub(super) fn prepare(
    reader: &mut WorktreeReader<'_>,
    index: &gix::index::File,
    entries: &[FileStatus],
    memo: &MemoScan,
    cancellation: &CancellationToken,
) -> Option<Vec<Prepared>> {
    if entries.len() < MIN_FILES
        // Stay serial for mostly warm batches. A cancelled cold scan may
        // have completed only a small fraction of its reads.
        || memo.previous.untracked.len() >= entries.len().div_ceil(2)
        || reader
            .filters
            .as_ref()?
            .cleaning_drivers
            .iter()
            .any(|d| *d != super::super::large_files::LFS_FILTER_DRIVER)
    {
        return None;
    }
    let _permit = READERS.try_lock().ok()?;
    let workers = std::thread::available_parallelism()
        .ok()?
        .get()
        .min(MAX_READERS);
    if workers < 2 {
        return None;
    }
    for entry in entries {
        if cancellation.is_cancelled()
            || entry.kind != FileStatusKind::Untracked
            || entry.conflict.is_some()
        {
            return None;
        }
        let rel = gix::path::into_bstr(entry.path.as_path()).ok()?;
        if index.entry_by_path(rel.as_ref()).is_some() {
            return None;
        }
    }

    Some(read_batch(
        reader,
        entries,
        &memo.previous,
        cancellation,
        workers,
    ))
}

fn read_batch(
    reader: &mut WorktreeReader<'_>,
    entries: &[FileStatus],
    previous: &LineStatsMemo,
    cancellation: &CancellationToken,
    workers: usize,
) -> Vec<Prepared> {
    // Each slot belongs to exactly one reader. Keep the merge on the caller
    // in status order, including a serial fallback for failed thread starts.
    let mut slots: Vec<Prepared> = std::iter::repeat_with(|| None)
        .take(entries.len())
        .collect();
    let size = entries.len().div_ceil(workers);
    let (local, other) = slots.split_at_mut(size);
    let workdir = reader.workdir;
    // The test clock and payload-read counter are thread local.
    #[cfg(test)]
    let worker_reads = &std::sync::atomic::AtomicUsize::new(0);

    std::thread::scope(|scope| {
        for (part, output) in entries[size..].chunks(size).zip(other.chunks_mut(size)) {
            if cancellation.is_cancelled() {
                break;
            }
            let repo = reader.repo.clone();
            #[cfg(test)]
            let clock = super::super::RACY_CLOCK.with_borrow(Clone::clone);
            let _ = std::thread::Builder::new()
                .name("untracked-counts".into())
                .spawn_scoped(scope, move || {
                    #[cfg(test)]
                    super::super::RACY_CLOCK.set(clock);
                    let mut reader = WorktreeReader::new(&repo, workdir);
                    if reader.filters.is_some() {
                        fill(&mut reader, part, output, previous, cancellation);
                    }
                    #[cfg(test)]
                    worker_reads.fetch_add(
                        super::take_worktree_reads_for_tests(),
                        std::sync::atomic::Ordering::Relaxed,
                    );
                });
        }
        fill(reader, &entries[..size], local, previous, cancellation);
    });
    #[cfg(test)]
    super::LINE_STATS_WORKTREE_READS
        .with(|n| n.set(n.get() + worker_reads.load(std::sync::atomic::Ordering::Relaxed)));
    slots
}

fn fill(
    reader: &mut WorktreeReader<'_>,
    entries: &[FileStatus],
    output: &mut [Prepared],
    previous: &LineStatsMemo,
    cancellation: &CancellationToken,
) {
    let mut buffer = Vec::new();
    for (entry, slot) in entries.iter().zip(output) {
        if cancellation.is_cancelled() {
            break;
        }
        // The caller validates the full stamp and conversion identity before
        // reusing these paths. Avoid even opening them speculatively.
        if previous.untracked.contains_key(&entry.path) {
            continue;
        }
        let Some(found) = reader.find(&entry.path) else {
            *slot = Some((None, AddedLines::Unreadable));
            continue;
        };
        // Large buffers and external or encoding conversions stay serial.
        if matches!(&found, Found::File(file) if file.size > SMALL_FILE || file.cleans || file.encoded)
        {
            continue;
        }
        *slot = Some((found.identity(), found.added_line_stats(&mut buffer)));
    }
}

#[cfg(test)]
mod tests;
