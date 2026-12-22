//! Sample the queue on both sides of the SQLite read. Never hold the queue
//! lock across database work or serve rows belonging to an invalidated scan.
use super::{Failure, IndexStage, LibraryError, LibraryIndexQueue, Ordering, Path};
use crate::browse::types::{DirectorySearchResult, DirectorySearchStatus as Status};

#[derive(PartialEq, Eq)]
enum Source {
    Waiting,
    Scanning(i64),
    Failed(Failure),
    Stored,
}

impl LibraryIndexQueue {
    fn source(&self, root: &Path) -> Source {
        let work = self.work.lock();
        if work.pending.iter().any(|path| path == root) {
            return Source::Waiting;
        }
        if let Some(active) = &work.active
            && active.root == root
        {
            if active.cancelled.load(Ordering::Acquire) {
                return Source::Waiting;
            }
            return match &active.progress {
                None => Source::Waiting,
                Some(p) if p.stage == IndexStage::Directories => Source::Scanning(p.scan_id),
                Some(_) => Source::Stored,
            };
        }
        work.failures
            .get(root)
            .cloned()
            .map_or(Source::Stored, Source::Failed)
    }

    pub(crate) fn search(
        &self,
        root: &Path,
        search: &str,
    ) -> Result<DirectorySearchResult, LibraryError> {
        if search.trim().is_empty() {
            return Ok(DirectorySearchResult {
                matches: Vec::new(),
                status: Status::Complete,
                error: None,
            });
        }
        // Retry a transition to Complete immediately. Repeated concurrent
        // refreshes can safely wait for the next visible search update.
        for _ in 0..2 {
            let source = self.source(root);
            let scan_id = match &source {
                Source::Scanning(id) => Some(*id),
                Source::Failed(failure) => failure.scan_id,
                _ => None,
            };
            let matches = self.library.search_directory_batch(root, search, scan_id)?;
            if source != self.source(root) {
                continue;
            }
            let (status, error) = match source {
                Source::Failed(failure) => (Status::Failed, Some(failure.message)),
                Source::Scanning(_) => (Status::Indexing, None),
                _ if matches.is_some() => (Status::Complete, None),
                Source::Waiting => (Status::Indexing, None),
                Source::Stored => (Status::Failed, Some("Folder index unavailable".into())),
            };
            return Ok(DirectorySearchResult {
                matches: matches.unwrap_or_default(),
                status,
                error,
            });
        }
        Ok(DirectorySearchResult {
            matches: Vec::new(),
            status: Status::Indexing,
            error: None,
        })
    }
}
