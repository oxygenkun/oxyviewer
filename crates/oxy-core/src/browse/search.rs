//! A filtered cursor pins membership and ordering, including the committed
//! part of an in-progress index. A fresh first page may see newer batches.
use super::{
    BrowseService,
    snapshots::BrowseError,
    types::{AssetQuery, AssetSearchScope, AssetSummary, DirectorySearchStatus as Status, Page},
};
use crate::{files::AssetOrder, library::repo::index};
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
};

// Directory revisions are local to a slot. Use a separate, JS-safe range for
// process-local search cursors and never interpret one as a directory revision.
const SEARCH_START: u64 = 1 << 52;
const MAX_VIEWS: usize = 8;
const MAX_ROWS: usize = 200_000;

#[derive(Default)]
pub(crate) struct Searches {
    inner: Mutex<Views>,
}

#[derive(Default)]
struct Views {
    next: u64,
    recent: VecDeque<Arc<SearchView>>,
}

pub(super) struct SearchView {
    session: String,
    directory: PathBuf,
    query: AssetQuery,
    pub revision: u64,
    pub directory_revision: u64,
    pub status: Status,
    items: Vec<AssetSummary>,
    order: AssetOrder,
}

impl SearchView {
    pub fn page(&self, offset: usize) -> Page<AssetSummary> {
        self.order.page(&self.items, &self.query, offset)
    }
}

impl Searches {
    pub(super) fn pinned(
        &self,
        session: &str,
        directory: &Path,
        query: &AssetQuery,
        revision: u64,
    ) -> Result<Arc<SearchView>, String> {
        let mut views = self.inner.lock();
        let Some(position) = views.recent.iter().position(|v| {
            v.revision == revision
                && v.session == session
                && v.directory == directory
                && &v.query == query
        }) else {
            return Err(BrowseError::StaleDirectorySnapshot.to_string());
        };
        let view = views.recent.remove(position).expect("position under lock");
        views.recent.push_front(Arc::clone(&view));
        Ok(view)
    }

    fn publish(&self, mut view: SearchView) -> Arc<SearchView> {
        let mut views = self.inner.lock();
        view.revision = SEARCH_START + views.next;
        views.next = (views.next + 1) % SEARCH_START;
        let view = Arc::new(view);
        views.recent.push_front(Arc::clone(&view));
        let mut rows = 0;
        let keep = views
            .recent
            .iter()
            .take(MAX_VIEWS)
            .take_while(|v| {
                rows += v.items.len();
                rows <= MAX_ROWS
            })
            .count()
            .max(1);
        let retired = views.recent.split_off(keep);
        drop(views);
        drop(retired);
        view
    }
}

impl BrowseService {
    pub(super) fn search_assets(
        &self,
        session: &str,
        root: &Path,
        directory: &Path,
        query: &AssetQuery,
        directory_revision: u64,
        local: &[AssetSummary],
    ) -> Result<Arc<SearchView>, String> {
        let needle = query
            .search
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        // A tuple refers to a folder workspace. Scope only applies when the
        // search field contains a name or tag, never to ordinary browsing.
        let scope = if query.person_tuple_filter.is_some()
            || (needle.is_empty() && query.tag_ids.is_empty())
        {
            AssetSearchScope::Folder
        } else {
            query.search_scope
        };
        let base = if scope == AssetSearchScope::Root {
            root
        } else {
            directory
        };
        let matches = |path: &Path| {
            let Ok(relative) = path.strip_prefix(base) else {
                return false;
            };
            needle.is_empty() || relative.to_string_lossy().to_lowercase().contains(&needle)
        };
        let mut items = local
            .iter()
            .filter(|a| query.kind.is_none_or(|kind| kind == a.kind) && matches(&a.path))
            .cloned()
            .collect::<Vec<_>>();
        let mut status = Status::Complete;
        if scope != AssetSearchScope::Folder {
            let (batch, running) = self.library_index_queue.asset_search_state(root);
            let (more, complete) = {
                let mut reader = self.library.read_connection();
                let tx = reader.transaction().map_err(|e| e.to_string())?;
                let complete = index::has_completed_index(&tx, &root.to_string_lossy())
                    .map_err(|e| e.to_string())?;
                let more = if complete
                    || (batch.is_some()
                        && index::has_completed_directory_index(&tx, &root.to_string_lossy())
                            .map_err(|e| e.to_string())?)
                {
                    index::matching_assets(
                        &tx,
                        root,
                        directory,
                        if complete { None } else { batch },
                        query.kind,
                        matches,
                    )
                    .map_err(|e| e.to_string())?
                } else {
                    Vec::new()
                };
                (more, complete)
            };
            // A refresh may have superseded this generation during the read.
            let current = self.library_index_queue.asset_search_state(root);
            if current == (batch, running) {
                items.extend(more);
                if !complete {
                    status = if running {
                        Status::Indexing
                    } else {
                        Status::Failed
                    };
                }
            } else {
                status = Status::Indexing;
            }
        }
        if !query.tag_ids.is_empty() {
            items = self
                .tags
                .filter_assets_by_tags(&items, query)
                .map_err(|e| e.to_string())?;
        }
        if let Some(filter) = &query.person_tuple_filter {
            items = self
                .people
                .filter_assets_by_tuple(directory, &items, filter)
                .map_err(|e| e.to_string())?;
        }
        if query.needs_metadata_enrichment() {
            let roots = [root.to_owned()];
            items.retain(|a| crate::files::metadata_paths_within_roots(&a.path, &roots));
            for batch in items.chunks_mut(64) {
                if self.runtime.is_stopping() {
                    return Err("application is shutting down".into());
                }
                self.metadata
                    .enrich_summaries(batch)
                    .map_err(|e| e.to_string())?;
            }
        }
        // Text has already been matched against the scoped relative path.
        let order = AssetOrder::new(
            &items,
            &AssetQuery {
                search: None,
                ..query.clone()
            },
        );
        Ok(self.searches.publish(SearchView {
            session: session.to_owned(),
            directory: directory.to_owned(),
            query: query.clone(),
            directory_revision,
            revision: 0,
            status,
            items,
            order,
        }))
    }
}
