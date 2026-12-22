//! All roots share one search worker. A poll reuses terminal roots' rows,
//! while an index event requests a fresh snapshot even for completed roots.
use crate::Viewer;
use gpui::{Context, Entity, ScrollStrategy, Task, UniformListScrollHandle};
use gpui_kit::component::input::InputState;
use oxy_core::contracts::{DirectorySearchResult, DirectorySearchStatus};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Default)]
struct RootRows {
    root: PathBuf,
    paths: Arc<Vec<PathBuf>>,
    first_hit: Option<usize>,
    indexing: bool,
    error: Option<String>,
}

impl RootRows {
    fn new(root: &Path, result: Result<DirectorySearchResult, String>) -> Self {
        let mut rows = Self {
            root: root.into(),
            ..Self::default()
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                rows.error = Some(error);
                return rows;
            }
        };
        rows.indexing = result.status == DirectorySearchStatus::Indexing;
        if result.status == DirectorySearchStatus::Failed {
            rows.error = Some(
                result
                    .error
                    .unwrap_or_else(|| "Folder indexing failed".into()),
            );
        }
        // Core ranks hits by name. Path ordering compares components, keeping
        // each subtree contiguous even when hits from different parents alternate.
        let mut nodes = BTreeMap::new();
        for item in result.matches {
            for ancestor in item.ancestors {
                nodes.entry(ancestor.path).or_insert(false);
            }
            nodes.insert(item.directory.path, true);
        }
        rows.first_hit = nodes.values().position(|&matched| matched);
        rows.paths = Arc::new(nodes.into_keys().collect());
        rows
    }
}

#[derive(Clone, Default)]
pub(super) struct Matches {
    // End offsets support virtual row lookup without copying completed trees.
    roots: Vec<(usize, RootRows)>,
    pub(super) first_hit: Option<usize>,
    pub(super) len: usize,
    indexing: bool,
    error: Option<String>,
}

impl Matches {
    fn collect<'a>(
        roots: impl Iterator<Item = &'a PathBuf>,
        previous: Option<&Self>,
        mut search: impl FnMut(&Path) -> Result<DirectorySearchResult, String>,
    ) -> Self {
        let mut matches = Self::default();
        for (i, root) in roots.enumerate() {
            let rows = previous
                .and_then(|old| old.roots.get(i))
                .map(|(_, rows)| rows)
                .filter(|rows| !rows.indexing && &rows.root == root)
                .cloned()
                .unwrap_or_else(|| RootRows::new(root, search(root)));
            if let Some(first) = rows.first_hit {
                matches.first_hit.get_or_insert(matches.len + first);
            }
            matches.len += rows.paths.len();
            matches.indexing |= rows.indexing;
            if matches.error.is_none() {
                matches.error.clone_from(&rows.error);
            }
            matches.roots.push((matches.len, rows));
        }
        matches
    }

    pub(super) fn get(&self, index: usize) -> Option<(&Path, &Path)> {
        let i = self.roots.partition_point(|(end, _)| *end <= index);
        let (end, rows) = self.roots.get(i)?;
        Some((&rows.root, &rows.paths[index - (end - rows.paths.len())]))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    Refresh,
    Poll,
}

#[derive(Default)]
pub struct Search {
    pub input: Option<Entity<InputState>>,
    pub query: String,
    pub(super) revision: usize,
    pub(super) matches: Arc<Matches>,
    pub(super) scroll: UniformListScrollHandle,
    sessions: HashMap<PathBuf, String>,
    timer: Option<(Request, Task<()>)>,
    worker_cancel: Option<Arc<AtomicBool>>,
    queued: bool,
    pending: bool,
}

impl Search {
    pub fn close(&mut self) {
        self.input = None;
        self.query.clear();
        self.reset();
    }

    fn reset(&mut self) {
        self.revision += 1;
        self.timer = None;
        self.matches = Arc::default();
        self.pending = !self.query.is_empty();
        // The worker is owned by core and may still be finishing a prior query.
        if let Some(cancel) = &self.worker_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.queued = self.worker_cancel.is_some() && self.pending;
    }

    #[cfg(feature = "quality-check")]
    pub(crate) fn first_ready_path(&self) -> Option<&Path> {
        // The indexing label shifts the rows targeted by pointer tests.
        if self.label().is_some() {
            return None;
        }
        self.matches
            .get(self.matches.first_hit?)
            .map(|(_, path)| path)
    }

    pub fn error(&self) -> Option<&str> {
        self.matches.error.as_deref()
    }

    pub(super) fn label(&self) -> Option<&'static str> {
        if self.pending {
            Some("Searching…")
        } else if self.matches.indexing {
            Some("Indexing…")
        } else if self.matches.len == 0 && self.error().is_none() {
            Some("No matching folders")
        } else {
            None
        }
    }

    fn finish(
        &mut self,
        revision: usize,
        result: Result<(Matches, HashMap<PathBuf, String>), String>,
    ) -> Option<Request> {
        self.worker_cancel = None;
        if revision == self.revision {
            self.revision += 1;
            if self.pending {
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
                self.pending = false;
            }
            match result {
                Ok((matches, sessions)) => {
                    self.matches = Arc::new(matches);
                    self.sessions = sessions;
                }
                Err(e) => {
                    let matches = Arc::make_mut(&mut self.matches);
                    matches.indexing = false;
                    matches.error = Some(e);
                }
            }
        }
        if std::mem::take(&mut self.queued) {
            Some(Request::Refresh)
        } else if self.matches.indexing {
            Some(Request::Poll)
        } else {
            None
        }
    }
}

impl Viewer {
    pub(crate) fn set_library_roots(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.library.roots != roots {
            self.library.roots = roots;
            self.folder_search
                .sessions
                .retain(|root, _| self.library.roots.contains(root));
            self.folder_search.reset();
            self.refresh_folder_search(cx);
        }
    }

    pub(super) fn search_folders(&mut self, text: String, cx: &mut Context<Self>) {
        if self.folder_search.query != text.trim() {
            self.folder_search.query = text.trim().to_owned();
            self.folder_search.reset();
            self.refresh_folder_search(cx);
            cx.notify();
        }
    }

    pub(crate) fn refresh_folder_search(&mut self, cx: &mut Context<Self>) {
        let search = &mut self.folder_search;
        if search.query.is_empty() || matches!(search.timer, Some((Request::Refresh, _))) {
            return;
        }
        if search.worker_cancel.is_some() {
            search.queued = true;
        } else {
            self.schedule_folder_search(Request::Refresh, cx);
        }
    }

    fn schedule_folder_search(&mut self, request: Request, cx: &mut Context<Self>) {
        let delay = match request {
            Request::Refresh => Duration::from_millis(200),
            Request::Poll => Duration::from_secs(1),
        };
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |view, cx| view.run_folder_search(request, cx));
        });
        self.folder_search.timer = Some((request, timer));
    }

    fn run_folder_search(&mut self, request: Request, cx: &mut Context<Self>) {
        let search = &mut self.folder_search;
        search.timer = None;
        if self.closing.is_some() || self.services.core.runtime.is_stopping() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        search.worker_cancel = Some(Arc::clone(&cancel));
        let revision = search.revision;
        let previous = (request == Request::Poll).then(|| Arc::clone(&search.matches));
        let query = search.query.clone();
        let mut sessions = search.sessions.clone();
        let roots = self.library.roots.clone();
        self.run_worker(
            "gpui-folder-search",
            move |core| {
                let roots = roots
                    .iter()
                    .take_while(|_| !cancel.load(Ordering::Relaxed) && !core.runtime.is_stopping());
                let matches = Matches::collect(roots, previous.as_deref(), |root| {
                    let id = match sessions.get(root) {
                        Some(id) => id.clone(),
                        None => {
                            let id = core.browse.open_folder(root.to_owned())?.id;
                            sessions.insert(root.to_owned(), id.clone());
                            id
                        }
                    };
                    core.browse.search_directories(id, query.clone())
                });
                Ok((matches, sessions))
            },
            move |view, result, cx| {
                if let Some(next) = view.folder_search.finish(revision, result)
                    && view.closing.is_none()
                    && !view.services.core.runtime.is_stopping()
                {
                    view.schedule_folder_search(next, cx);
                }
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxy_core::contracts::{
        DirectorySearchMatch,
        DirectorySearchStatus::{Complete, Failed, Indexing},
        DirectorySummary,
    };

    fn result(root: &Path, status: DirectorySearchStatus, hits: &[&str]) -> DirectorySearchResult {
        let node = |path: PathBuf| DirectorySummary {
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path,
            has_children: false,
        };
        DirectorySearchResult {
            matches: hits
                .iter()
                .map(|hit| {
                    let directory = root.join("Trips").join(hit);
                    let mut ancestors: Vec<_> = directory
                        .ancestors()
                        .skip(1)
                        .take_while(|path| *path != root)
                        .map(|path| node(path.to_owned()))
                        .collect();
                    ancestors.reverse();
                    DirectorySearchMatch {
                        directory: node(directory),
                        ancestors,
                    }
                })
                .collect(),
            status,
            error: (status == Failed).then(|| "Unreadable branch".into()),
        }
    }

    #[test]
    fn interleaved_hits_stay_under_their_parents_and_enter_uses_the_first_displayed_hit() {
        let root = Path::new("photos");
        let hits = [
            "20250726/12 StarAxis",
            "20250222/12starling",
            "20250726/13StarNight",
            "20250726/13StarNight clip",
        ];
        let rows = RootRows::new(root, Ok(result(root, Complete, &hits)));
        let expected = [
            "Trips",
            "Trips/20250222",
            "Trips/20250222/12starling",
            "Trips/20250726",
            "Trips/20250726/12 StarAxis",
            "Trips/20250726/13StarNight",
            "Trips/20250726/13StarNight clip",
        ];
        assert_eq!(rows.paths.as_slice(), expected.map(|path| root.join(path)));
        assert_eq!(rows.first_hit, Some(2));
    }

    #[test]
    fn a_matching_ancestor_is_selectable_even_when_its_child_arrives_first() {
        let root = Path::new("photos");
        let hits = ["Star/Star clip", "Star-night", "Star"];
        let rows = RootRows::new(root, Ok(result(root, Complete, &hits)));
        let expected = [
            "Trips",
            "Trips/Star",
            "Trips/Star/Star clip",
            "Trips/Star-night",
        ];
        assert_eq!(rows.paths.as_slice(), expected.map(|path| root.join(path)));
        assert_eq!(rows.first_hit, Some(1));
    }

    #[test]
    fn polling_keeps_terminal_roots_and_replaces_partial_rows_in_order() {
        let roots = ["empty", "pending", "failed", "ready"].map(PathBuf::from);
        let first = Matches::collect(roots.iter(), None, |root| {
            Ok(match root.to_str().unwrap() {
                "empty" => result(root, Complete, &[]),
                "pending" => result(root, Indexing, &["Hill"]),
                "failed" => result(root, Failed, &["Heath"]),
                _ => result(root, Complete, &["Harbor"]),
            })
        });
        let mut s = Search {
            query: "H".into(),
            ..Search::default()
        };
        s.reset();
        assert_eq!(
            s.finish(s.revision, Ok((first, HashMap::new()))),
            Some(Request::Poll)
        );
        assert_eq!(s.label(), Some("Indexing…"));
        assert_eq!(s.error(), Some("Unreadable branch"));
        assert_eq!(s.matches.first_hit, Some(1));
        assert_eq!(s.matches.get(1).unwrap().1, Path::new("pending/Trips/Hill"));
        let next = Matches::collect(roots.iter(), Some(&s.matches), |root| {
            assert_eq!(root, Path::new("pending"));
            Ok(result(root, Complete, &["Hall", "Hill"]))
        });
        assert_eq!(s.finish(s.revision, Ok((next, HashMap::new()))), None);
        assert_eq!(s.label(), None);
        assert_eq!(s.error(), Some("Unreadable branch"));
        assert_eq!(s.matches.len, 7);
        for (i, path) in [
            (1, "pending/Trips/Hall"),
            (2, "pending/Trips/Hill"),
            (4, "failed/Trips/Heath"),
            (6, "ready/Trips/Harbor"),
        ] {
            assert_eq!(s.matches.get(i).unwrap().1, Path::new(path));
        }
        assert!(s.matches.get(7).is_none());
    }

    #[test]
    fn failed_empty_results_are_not_proof_of_absence() {
        let matches = Matches::collect([PathBuf::from("root")].iter(), None, |root| {
            Ok(result(root, Failed, &[]))
        });
        let mut s = Search::default();
        assert_eq!(s.finish(s.revision, Ok((matches, HashMap::new()))), None);
        assert_eq!(s.label(), None);
        assert_eq!(s.error(), Some("Unreadable branch"));
        assert_eq!(s.finish(s.revision, Ok(Default::default())), None);
        assert_eq!(s.label(), Some("No matching folders"));
        assert!(s.error().is_none());
    }

    #[test]
    fn replacing_query_or_roots_coalesces_work_and_close_rejects_late_results() {
        let mut s = Search {
            query: "old".into(),
            worker_cancel: Some(Arc::default()),
            ..Search::default()
        };
        let old = s.revision;
        s.query = "new".into();
        s.reset();
        s.reset();
        assert!(s.worker_cancel.as_ref().unwrap().load(Ordering::Relaxed));
        assert_eq!(
            s.finish(old, Err("old failure".into())),
            Some(Request::Refresh)
        );
        assert_eq!(s.label(), Some("Searching…"));
        assert!(s.error().is_none());
        assert!(s.worker_cancel.is_none() && !s.queued);
        s.worker_cancel = Some(Arc::default());
        let revision = s.revision;
        s.close();
        let late = Matches::collect([PathBuf::from("root")].iter(), None, |root| {
            Ok(result(root, Indexing, &["Hill"]))
        });
        assert_eq!(s.finish(revision, Ok((late, HashMap::new()))), None);
        assert!(s.query.is_empty());
        assert_eq!(s.matches.len, 0);
    }
}
