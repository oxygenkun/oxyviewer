//! Committed, read-only tag browse projection. A revision keeps pagination on
//! the same SQLite view. Explicit marking filters enrich only tag candidates.
use super::{repo, types::*};
use crate::{
    library,
    metadata::MetadataFacade,
    storage::Store,
    tags::{self, observations},
};
use parking_lot::Mutex;
use rusqlite::Connection;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) struct TagBrowser {
    store: Arc<Store>,
    metadata: MetadataFacade,
    views: Mutex<VecDeque<Arc<View>>>,
    build: Mutex<()>,
}

impl TagBrowser {
    pub(crate) fn new(store: Arc<Store>, metadata: MetadataFacade) -> Self {
        Self {
            store,
            metadata,
            views: Mutex::default(),
            build: Mutex::default(),
        }
    }

    pub(crate) fn revision(&self) -> Result<String, String> {
        repo::tag_revisions(&self.store.read())
            .map(|(revision, _)| revision.to_string())
            .map_err(|error| error.to_string())
    }

    pub(crate) fn tree(&self) -> Result<TagBrowseTree, String> {
        Ok(self.view()?.tree.clone())
    }

    pub(crate) fn page(
        &self,
        mut query: TagBrowseQuery,
        offset: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<TagBrowsePage, String> {
        let view = self
            .cached_view(&query.revision)
            .ok_or("tag browse revision changed")?;
        let markings = AssetQuery {
            minimum_rating: query.minimum_rating,
            color_labels: std::mem::take(&mut query.color_labels),
            pick_labels: std::mem::take(&mut query.pick_labels),
            ..Default::default()
        };
        let roots = if markings.needs_metadata_enrichment() {
            library::repo::list_roots(&self.store.read())
                .map_err(|error| error.to_string())?
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let page = view.page(
            &query,
            offset,
            &markings,
            |asset| !cancelled() && crate::files::metadata_paths_within_roots(&asset.path, &roots),
            |assets| {
                if cancelled() {
                    return Err("application is shutting down".to_owned());
                }
                self.metadata
                    .enrich_summaries(assets)
                    .map_err(|error| error.to_string())
            },
        )?;
        if cancelled() {
            return Err("application is shutting down".to_owned());
        }
        Ok(page)
    }

    fn cached_view(&self, revision: &str) -> Option<Arc<View>> {
        self.views
            .lock()
            .iter()
            .find(|view| view.tree.revision == revision)
            .cloned()
    }

    fn view(&self) -> Result<Arc<View>, String> {
        let _build = self.build.lock();
        let mut connection = self.store.read_browse();
        let transaction = connection
            .transaction()
            .map_err(|error| error.to_string())?;
        let revision = repo::tag_revisions(&transaction)
            .map_err(|error| error.to_string())?
            .0
            .to_string();
        if let Some(view) = self.cached_view(&revision) {
            return Ok(view);
        }
        let view = Arc::new(View::load(&transaction, revision)?);
        let mut views = self.views.lock();
        views.push_front(Arc::clone(&view));
        views.truncate(2);
        Ok(view)
    }
}

struct View {
    tree: TagBrowseTree,
    assets: Vec<AssetSummary>,
    directories: Vec<usize>,
    directory_ranges: BTreeMap<PathBuf, Range<usize>>,
    directory_paths: Vec<(PathBuf, PathBuf)>,
    compact_children: HashMap<PathBuf, HashMap<PathBuf, PathBuf>>,
    matching: HashMap<String, Vec<usize>>,
}

struct FolderMatches<'a> {
    root: &'a Path,
    count: usize,
    modified_at_ms: u64,
    size_bytes: u64,
}

impl<'a> FolderMatches<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            count: 0,
            modified_at_ms: 0,
            size_bytes: 0,
        }
    }

    fn add(&mut self, asset: &AssetSummary) {
        self.count += 1;
        self.modified_at_ms = self.modified_at_ms.max(asset.modified_at_ms);
        self.size_bytes = self.size_bytes.saturating_add(asset.size_bytes);
    }
}

impl View {
    fn load(connection: &Connection, revision: String) -> Result<Self, String> {
        let err = |error: crate::storage::StoreError| error.to_string();
        let mut roots = library::repo::list_roots(connection)
            .map_err(err)?
            .into_iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        let registered_order = roots.clone();
        roots.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        let registered = roots.iter().collect::<HashSet<_>>();
        let vocabulary = tags::repo::browse_vocabulary(connection).map_err(err)?;
        let by_id = vocabulary
            .iter()
            .map(|tag| (tag.id, tag))
            .collect::<HashMap<_, _>>();
        let mut assignments = tags::repo::browse_assignments(connection).map_err(err)?;
        let mut embedded =
            observations::browse_observations(connection).map_err(|error| error.to_string())?;
        let snapshots = repo::snapshot_keys(connection).map_err(|error| error.to_string())?;
        let mut snapshot_roots = HashMap::<PathBuf, Vec<(PathBuf, bool)>>::new();
        for (root, directory, invalidated) in snapshots {
            if registered.contains(&root) && directory.starts_with(&root) {
                snapshot_roots
                    .entry(directory)
                    .or_default()
                    .push((root, invalidated));
            }
        }

        let mut candidates = BTreeMap::<_, HashSet<_>>::new();
        for path in assignments.keys().chain(embedded.keys()) {
            let path = Path::new(path);
            if let Some(directory) = path.parent()
                && roots.iter().any(|root| directory.starts_with(root))
            {
                candidates
                    .entry(directory.to_owned())
                    .or_default()
                    .insert(path.to_owned());
            }
        }

        let mut view = Self {
            tree: TagBrowseTree {
                revision,
                count: 0,
                nodes: Vec::new(),
                roots: registered_order,
            },
            assets: Vec::new(),
            directories: Vec::new(),
            directory_ranges: BTreeMap::new(),
            directory_paths: Vec::new(),
            compact_children: repo::tag_compact_children(connection)
                .map_err(|error| error.to_string())?,
            matching: HashMap::new(),
        };
        let mut nodes = BTreeMap::<_, TagBrowseNode>::new();
        for (directory, candidate_paths) in candidates {
            let root = roots
                .iter()
                .find(|root| directory.starts_with(root))
                .expect("registered candidate");
            let applicable = roots.iter().filter(|root| directory.starts_with(root));
            let snapshot = snapshot_roots
                .get(&directory)
                .into_iter()
                .flatten()
                .filter(|(_, invalidated)| !invalidated)
                .max_by_key(|(root, _)| root.components().count());
            let summaries = if let Some((snapshot_root, false)) = snapshot {
                let json = repo::load_snapshot(connection, snapshot_root, &directory)
                    .map_err(|error| error.to_string())?
                    .unwrap_or_default();
                serde_json::from_str(&json)
                    .map_err(|error| format!("invalid directory snapshot: {error}"))?
            } else if directory.ancestors().any(|ancestor| {
                snapshot_roots
                    .get(ancestor)
                    .is_some_and(|roots| roots.iter().any(|(_, invalidated)| *invalidated))
            }) {
                continue;
            } else {
                library::repo::index::tag_browse_directory_assets(
                    connection,
                    applicable,
                    &directory,
                    &candidate_paths,
                )
                .map_err(|error| error.to_string())?
            };
            let directory_start = view.assets.len();
            let mut seen = HashSet::new();
            for asset in summaries {
                if !candidate_paths.contains(&asset.path) || !seen.insert(asset.path.clone()) {
                    continue;
                }
                let key = asset.path.to_string_lossy();
                let managed = assignments
                    .remove(key.as_ref())
                    .into_iter()
                    .flatten()
                    .filter_map(|id| by_id.get(&id).copied())
                    .collect::<Vec<_>>();
                let observation = embedded.remove(key.as_ref());
                let observation = observation.as_ref().filter(|observation| {
                    observation.source_size == asset.size_bytes
                        && observation.source_modified == asset.modified_at_ms
                });
                let paths = observations::effective_paths(&managed, observation);
                if paths.is_empty() {
                    continue;
                }
                let mut covered = HashSet::new();
                for path in paths {
                    let mut path = Some(path);
                    while let Some(value) = path {
                        let (parent, name) = value
                            .rsplit_once('|')
                            .map_or((None, value), |(prefix, name)| (Some(prefix), name));
                        let key = value.to_lowercase();
                        if !covered.insert(key.clone()) {
                            break;
                        }
                        let node = nodes.entry(key.clone()).or_insert_with(|| TagBrowseNode {
                            key: key.clone(),
                            parent_key: parent.map(str::to_lowercase),
                            name: name.to_owned(),
                            path: value.to_owned(),
                            count: 0,
                        });
                        node.count += 1;
                        view.matching
                            .entry(key)
                            .or_default()
                            .push(view.assets.len());
                        path = parent;
                    }
                }
                view.assets.push(asset);
            }
            let range = directory_start..view.assets.len();
            if !range.is_empty() {
                let directory_index = view.directory_paths.len();
                view.directories
                    .extend(std::iter::repeat_n(directory_index, range.len()));
                view.directory_ranges.insert(directory.clone(), range);
                view.directory_paths.push((directory, root.clone()));
            }
        }
        // Prefer vocabulary spelling where it exists, even if the first
        // occurrence of a path came from an embedded observation.
        for tag in vocabulary {
            if let Some(node) = nodes.get_mut(&tag.path.to_lowercase()) {
                node.path = tag.path;
                node.name = tag.name;
            }
        }
        view.tree.nodes = nodes.into_values().collect();
        view.tree.count = view.assets.len();
        Ok(view)
    }

    fn page(
        &self,
        query: &TagBrowseQuery,
        offset: usize,
        markings: &AssetQuery,
        eligible: impl Fn(&AssetSummary) -> bool,
        enrich: impl Fn(&mut [AssetSummary]) -> Result<(), String>,
    ) -> Result<TagBrowsePage, String> {
        let tree_layout = query.layout == TagFolderLayout::Tree;
        let tree_home = tree_layout && query.directory.is_none();
        let sort = AssetQuery {
            sort: query.sort,
            direction: query.direction,
            ..Default::default()
        };
        let filter_markings = markings.needs_metadata_enrichment();
        let search = query
            .search
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_lowercase);
        let search_tags = query
            .tag_keys
            .iter()
            .map(|key| self.matching.get(key).map_or(&[][..], Vec::as_slice))
            .collect::<Vec<_>>();
        let mut folders = BTreeMap::<&Path, FolderMatches<'_>>::new();
        let mut photos = Vec::new();
        let mut count = |asset: &AssetSummary, directory_index: usize| {
            let (member, home_root) = &self.directory_paths[directory_index];
            let (member, home_root) = (member.as_path(), home_root.as_path());
            let (directory, root) = match (query.directory.as_deref(), query.root.as_deref()) {
                (None, _) if tree_home => (home_root, home_root),
                (None, _) => (member, home_root),
                (Some(directory), Some(root)) => {
                    let Ok(relative) = member.strip_prefix(directory) else {
                        return;
                    };
                    let Some(child) = relative.components().next() else {
                        photos.push(asset.clone());
                        return;
                    };
                    // The child path is borrowed from the matching member path.
                    let levels = relative.components().count() - 1;
                    let child_path = member.ancestors().nth(levels).expect("direct child");
                    debug_assert_eq!(child_path.file_name(), Some(child.as_os_str()));
                    (child_path, root)
                }
                _ => return,
            };
            folders
                .entry(directory)
                .or_insert_with(|| FolderMatches::new(root))
                .add(asset);
        };
        let range = match (query.directory.as_ref(), query.root.as_ref()) {
            (Some(directory), Some(root))
                if self.tree.roots.contains(root) && directory.starts_with(root) =>
            {
                let mut subtree = self
                    .directory_ranges
                    .range(directory.clone()..)
                    .take_while(|(path, _)| path.starts_with(directory));
                subtree.next().map_or(0..0, |(_, first)| {
                    first.start..subtree.last().map_or(first.end, |(_, last)| last.end)
                })
            }
            (Some(_), _) => 0..0,
            (None, _) => 0..self.assets.len(),
        };
        let indices = query.tag_key.as_ref().map(|key| {
            let indices = self.matching.get(key).map_or(&[][..], Vec::as_slice);
            let start = indices.partition_point(|index| *index < range.start);
            let end = indices.partition_point(|index| *index < range.end);
            &indices[start..end]
        });
        let candidates = indices
            .into_iter()
            .flatten()
            .copied()
            .chain(if indices.is_none() { range } else { 0..0 })
            .filter_map(|index| {
                let asset = &self.assets[index];
                if search
                    .as_ref()
                    .is_some_and(|text| !asset.name.to_lowercase().contains(text))
                {
                    return None;
                }
                let matches_tag = |indices: &&[usize]| indices.binary_search(&index).is_ok();
                if !search_tags.is_empty()
                    && !match query.tag_match {
                        TagMatchMode::All => search_tags.iter().all(matches_tag),
                        TagMatchMode::Any => search_tags.iter().any(matches_tag),
                    }
                {
                    return None;
                }
                let directory_index = self.directories[index];
                let (_, home_root) = &self.directory_paths[directory_index];
                if tree_layout
                    && query.directory.is_some()
                    && query.root.as_ref() != Some(home_root)
                {
                    return None;
                }
                Some((asset, directory_index))
            });
        if filter_markings {
            let mut candidates = candidates.filter(|(asset, _)| eligible(asset));
            let mut batch = Vec::with_capacity(64);
            let mut assets = Vec::with_capacity(64);
            loop {
                batch.extend(candidates.by_ref().take(64));
                if batch.is_empty() {
                    break;
                }
                assets.extend(batch.iter().map(|(asset, _)| (*asset).clone()));
                enrich(&mut assets)?;
                for (asset, (_, directory_index)) in assets.iter().zip(batch.drain(..)) {
                    if markings.matches_markings(asset) {
                        count(asset, directory_index);
                    }
                }
                assets.clear();
            }
        } else {
            for (asset, directory_index) in candidates {
                count(asset, directory_index);
            }
        }

        if tree_home && !filter_markings && search.is_none() && search_tags.is_empty() {
            for root in &self.tree.roots {
                folders
                    .entry(root.as_path())
                    .or_insert_with(|| FolderMatches::new(root));
            }
        }
        let photo_count = photos.len();
        let folder_count = folders.len();
        let total = folder_count + photo_count;
        let page_size = library::DEFAULT_PAGE_SIZE;
        let mut folders = folders
            .into_iter()
            .map(|(path, matches)| {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .to_lowercase();
                (path, name, matches)
            })
            .collect::<Vec<_>>();
        folders.sort_unstable_by(
            |(left_path, left_name, left), (right_path, right_name, right)| {
                let ordering = match query.sort {
                    AssetSort::Modified => left.modified_at_ms.cmp(&right.modified_at_ms),
                    AssetSort::Size => left.size_bytes.cmp(&right.size_bytes),
                    AssetSort::Name | AssetSort::Kind => std::cmp::Ordering::Equal,
                };
                ordering
                    .then_with(|| left_name.cmp(right_name))
                    .then_with(|| left_path.cmp(right_path))
            },
        );
        if matches!(query.direction, SortDirection::Descending) {
            folders.reverse();
        }
        let mut items = folders
            .into_iter()
            .skip(offset)
            .take(page_size)
            .map(|(path, _, matches)| TagBrowseItem::Folder {
                folder: if tree_layout && !tree_home {
                    self.compact_folder(path, matches.root, matches.count)
                } else {
                    folder(path, matches.root, matches.count)
                },
            })
            .collect::<Vec<_>>();
        if items.len() < page_size && photo_count > 0 {
            let page = crate::files::page_assets(
                &photos,
                &AssetQuery {
                    page_size: Some(page_size - items.len()),
                    ..sort
                },
                offset.saturating_sub(folder_count),
            );
            items.extend(
                page.items
                    .into_iter()
                    .map(|asset| TagBrowseItem::Asset { asset }),
            );
        }
        let end = offset.saturating_add(items.len());
        Ok(TagBrowsePage {
            items,
            total,
            photo_count,
            next_cursor: (end < total).then_some(end),
        })
    }

    fn compact_folder(&self, start: &Path, root: &Path, count: usize) -> TagBrowseFolder {
        let mut target = start;
        if let Some(children) = self.compact_children.get(root) {
            while let Some(child) = children.get(target) {
                if self.tree.roots.contains(child) {
                    break;
                }
                target = child;
            }
        }
        let mut folder = folder(target, root, count);
        if target != start
            && let Some(parent) = start.parent()
            && let Ok(relative) = target.strip_prefix(parent)
        {
            folder.name = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join(" / ");
        }
        folder
    }
}

fn folder(path: &Path, root: &Path, count: usize) -> TagBrowseFolder {
    let name = |path: &Path| {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    };
    let mut relative = PathBuf::from(name(root));
    if let Ok(suffix) = path.strip_prefix(root)
        && !suffix.as_os_str().is_empty()
    {
        relative.push(suffix);
    }
    TagBrowseFolder {
        path: path.to_owned(),
        root: root.to_owned(),
        name: name(path),
        relative_path: relative.to_string_lossy().into_owned(),
        count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::Tags;
    use oxy_media::types::AssetKind;

    fn asset(path: PathBuf) -> AssetSummary {
        AssetSummary {
            id: crate::files::asset_id(&path),
            name: path.file_name().unwrap().to_string_lossy().into_owned(),
            path,
            extension: "JPG".into(),
            kind: AssetKind::Jpeg,
            size_bytes: 1,
            modified_at_ms: 2,
            has_sidecar: false,
            rating: None,
            color_label: None,
            pick_label: None,
        }
    }

    fn snapshot(store: &Store, root: &Path, asset: &AssetSummary) {
        repo::store_snapshot(
            &store.write(),
            root,
            asset.path.parent().unwrap(),
            &serde_json::to_string(&[asset]).unwrap(),
        )
        .unwrap();
    }

    fn page(
        browser: &TagBrowser,
        tree: &TagBrowseTree,
        tag: Option<&str>,
        root: Option<&Path>,
        directory: Option<&Path>,
    ) -> TagBrowsePage {
        browser
            .page(
                TagBrowseQuery {
                    revision: tree.revision.clone(),
                    tag_key: tag.map(str::to_owned),
                    root: root.map(Path::to_owned),
                    directory: directory.map(Path::to_owned),
                    sort: AssetSort::Name,
                    direction: SortDirection::Ascending,
                    layout: TagFolderLayout::Flat,
                    ..Default::default()
                },
                0,
                || false,
            )
            .unwrap()
    }

    #[test]
    fn registered_offline_roots_resolve_mixed_pages_and_deduplicate_overlaps() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path().join("照片库");
        let outer = root.join("旅行");
        let day = outer.join("厦门").join("第一天");
        let weekend = root.join("家庭").join("周末");
        let same_name = root.join("朋友").join("周末");
        let similar_root = volume.path().join("照片库备份");
        let store = Arc::new(Store::in_memory().unwrap());
        for root in [&root, &day] {
            library::repo::insert_root(&store.write(), &root.to_string_lossy()).unwrap();
        }
        let tags = Tags::new(store.clone());
        let prefix = tags.create_custom_tag(None, "地点").unwrap();
        let shore = tags.create_custom_tag(Some(prefix.id), "海边").unwrap();
        tags.create_custom_tag(None, "没有分配").unwrap();
        let photos = [
            asset(outer.join("封面.jpg")),
            asset(day.join("日落.jpg")),
            asset(weekend.join("合照.jpg")),
            asset(same_name.join("合照.jpg")),
            asset(root.join("入口.jpg")),
            asset(similar_root.join("排除.jpg")),
        ];
        for photo in [&photos[0], &photos[2], &photos[3], &photos[4]] {
            snapshot(&store, &root, photo);
        }
        snapshot(&store, &day, &photos[1]);
        let paths = photos
            .iter()
            .map(|photo| photo.path.clone())
            .collect::<Vec<_>>();
        let manual_paths = paths
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != 2)
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>();
        tags.set_asset_tag(&manual_paths, shore.id, true).unwrap();
        // One photo has two independent sources and a second has only a
        // human-confirmed person contribution.
        let connection = store.write();
        for index in [0, 2] {
            let path = paths[index].to_string_lossy();
            tags::repo::insert_source(&connection, &path, shore.id, "person", "confirmed").unwrap();
            tags::repo::reconcile_effective(&connection, &path, shore.id).unwrap();
        }
        drop(connection);

        let browser = TagBrowser::new(store.clone(), MetadataFacade::new(None));
        let tree = browser.tree().unwrap();
        assert_eq!(tree.count, 5);
        assert_eq!(
            tree.nodes
                .iter()
                .map(|tag| (tag.name.as_str(), tag.count))
                .collect::<Vec<_>>(),
            [("地点", 5), ("海边", 5)]
        );
        let home = page(&browser, &tree, Some("地点"), None, None);
        assert_eq!((home.total, home.photo_count), (5, 0));
        let folders = home
            .items
            .into_iter()
            .map(|item| match item {
                TagBrowseItem::Folder { folder } => folder,
                _ => panic!("the tag home contains folders"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            folders
                .iter()
                .filter(|folder| folder.name == "周末")
                .count(),
            2
        );
        assert_eq!(
            folders
                .iter()
                .find(|folder| folder.path == day)
                .unwrap()
                .root,
            day
        );
        assert_eq!(
            folders
                .iter()
                .find(|folder| folder.path == root)
                .unwrap()
                .count,
            1
        );

        let mixed = page(
            &browser,
            &tree,
            Some("地点|海边"),
            Some(&root),
            Some(&outer),
        );
        assert_eq!((mixed.total, mixed.photo_count), (2, 1));
        assert!(
            matches!(&mixed.items[0], TagBrowseItem::Folder { folder } if folder.name == "厦门" && folder.count == 1)
        );
        assert!(
            matches!(&mixed.items[1], TagBrowseItem::Asset { asset } if asset.name == "封面.jpg")
        );
        let only_folder = page(
            &browser,
            &tree,
            None,
            Some(&root),
            Some(&outer.join("厦门")),
        );
        assert_eq!((only_folder.total, only_folder.photo_count), (1, 0));

        let snapshots = super::super::snapshots::BrowseSnapshots::new(
            store,
            Arc::new(crate::jobs::ForegroundGate::default()),
        );
        crate::app::workflows::remove_library_root::commit(&snapshots, &day).unwrap();
        let next = browser.tree().unwrap();
        assert_ne!(next.revision, tree.revision);
        assert_eq!(next.count, tree.count);
        assert!(page(&browser, &next, None, None, None).items.iter().any(|item|
            matches!(item, TagBrowseItem::Folder { folder } if folder.path == day && folder.root == root)));
        assert_eq!(page(&browser, &tree, None, None, None).total, 5);
        assert!(
            !root.exists(),
            "query ran against registered but inaccessible paths"
        );
    }

    #[test]
    fn search_and_markings_intersect_tags_before_folder_counts_and_offsets() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let subfolder = root.join("subfolder");
        std::fs::create_dir(&subfolder).unwrap();
        let store = Arc::new(Store::in_memory().unwrap());
        library::repo::insert_root(&store.write(), &root.to_string_lossy()).unwrap();
        let tags = Tags::new(store.clone());
        let parent = tags.create_custom_tag(None, "Places").unwrap();
        let coast = tags.create_custom_tag(Some(parent.id), "Coast").unwrap();
        let other = tags.create_custom_tag(None, "Other").unwrap();
        for (directory, inputs) in [
            (
                &root,
                &[
                    ("match", 5, "Blue", 2, coast.id),
                    ("low", 3, "Red", 3, coast.id),
                    ("wrong-color", 5, "Yellow", 3, coast.id),
                    ("wrong-flag", 5, "Red", 1, coast.id),
                    ("wrong-tag", 5, "Red", 3, other.id),
                ][..],
            ),
            (&subfolder, &[("match", 4, "Red", 3, coast.id)][..]),
        ] {
            let photos = inputs.iter().map(|(name, rating, color, flag, tag)| {
                let photo = asset(directory.join(format!("{name}.jpg")));
                std::fs::write(&photo.path, []).unwrap();
                std::fs::write(crate::files::sidecar_path(&photo.path), format!(
                    "<rdf:Description xmp:Rating='{rating}' xmp:Label='{color}' digiKam:PickLabel='{flag}' />"
                )).unwrap();
                tags.set_asset_tag(std::slice::from_ref(&photo.path), *tag, true).unwrap();
                photo
            }).collect::<Vec<_>>();
            repo::store_snapshot(
                &store.write(),
                &root,
                directory,
                &serde_json::to_string(&photos).unwrap(),
            )
            .unwrap();
        }
        let browser = TagBrowser::new(store, MetadataFacade::new(None));
        let tree = browser.tree().unwrap();
        let query = TagBrowseQuery {
            revision: tree.revision,
            tag_key: Some("places".into()),
            root: Some(root.clone()),
            directory: Some(root.clone()),
            search: Some(" MATCH ".into()),
            tag_keys: vec!["places|coast".into(), "other".into()],
            tag_match: TagMatchMode::Any,
            minimum_rating: Some(4),
            color_labels: vec!["RED".into(), "blue".into()],
            pick_labels: vec!["accepted".into(), "pending".into()],
            ..Default::default()
        };
        let first = browser.page(query.clone(), 0, || false).unwrap();
        assert_eq!((first.total, first.photo_count), (2, 1));
        assert!(
            matches!(&first.items[0], TagBrowseItem::Folder { folder } if folder.path == subfolder && folder.count == 1)
        );
        let next = browser.page(query.clone(), 1, || false).unwrap();
        assert_eq!((next.total, next.photo_count), (2, 1));
        assert!(
            matches!(next.items.as_slice(), [TagBrowseItem::Asset { asset }] if asset.name == "match.jpg" && asset.rating == Some(5))
        );
        let strict = browser
            .page(
                TagBrowseQuery {
                    tag_match: TagMatchMode::All,
                    ..query.clone()
                },
                0,
                || false,
            )
            .unwrap();
        assert_eq!(strict.total, 0);

        let home = browser
            .page(
                TagBrowseQuery {
                    revision: query.revision,
                    sort: AssetSort::Size,
                    direction: SortDirection::Descending,
                    ..Default::default()
                },
                0,
                || false,
            )
            .unwrap();
        assert!(
            matches!(home.items.as_slice(), [TagBrowseItem::Folder { folder: first }, TagBrowseItem::Folder { folder: second }]
            if first.path == root && first.count == 5 && second.path == subfolder && second.count == 1)
        );
    }

    #[test]
    fn removed_nested_root_rehomes_its_completed_index_without_reviving_tombstones() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path().join("outer");
        let nested = root.join("inner");
        let missing = nested.join("missing");
        let kept = asset(nested.join("kept.jpg"));
        let retired = asset(missing.join("retired.jpg"));
        let store = Arc::new(Store::in_memory().unwrap());
        {
            let connection = store.write();
            for path in [&root, &nested] {
                library::repo::insert_root(&connection, &path.to_string_lossy()).unwrap();
            }
            for photo in [&kept, &retired] {
                connection.execute(
                    "INSERT INTO indexed_assets(root_path,path,parent_path,id,name,extension,kind,modified_at_ms,size_bytes,has_sidecar,scan_id)
                     VALUES (?1,?2,?3,?4,?5,'JPG','jpeg',2,1,0,1)",
                    rusqlite::params![nested.to_string_lossy(), photo.path.to_string_lossy(),
                        photo.path.parent().unwrap().to_string_lossy(), photo.id, photo.name],
                ).unwrap();
            }
            connection.execute("INSERT INTO indexed_roots(root_path,asset_count,directory_count) VALUES (?1,2,2)",
                [nested.to_string_lossy()]).unwrap();
            repo::store_snapshot(&connection, &nested, &missing, "").unwrap();
        }
        let tags = Tags::new(store.clone());
        let tag = tags.create_custom_tag(None, "shore").unwrap();
        tags.set_asset_tag(&[kept.path, retired.path], tag.id, true)
            .unwrap();
        let browser = TagBrowser::new(store.clone(), MetadataFacade::new(None));
        let before = browser.tree().unwrap();
        assert_eq!(before.count, 1);
        let snapshots = super::super::snapshots::BrowseSnapshots::new(
            store,
            Arc::new(crate::jobs::ForegroundGate::default()),
        );
        crate::app::workflows::remove_library_root::commit(&snapshots, &nested).unwrap();
        let after = browser.tree().unwrap();
        assert_eq!(after.count, 1);
        assert!(
            matches!(&page(&browser, &after, None, None, None).items[..],
            [TagBrowseItem::Folder { folder }] if folder.path == nested && folder.root == root)
        );
    }

    #[test]
    fn indexed_candidates_respect_empty_snapshots_and_ancestor_tombstones() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("offline");
        let directory = root.join("sub").join("leaf");
        let photo = asset(directory.join("a.jpg"));
        let store = Arc::new(Store::in_memory().unwrap());
        let tags = Tags::new(store.clone());
        let tag = tags.create_custom_tag(None, "shore").unwrap();
        tags.set_asset_tag(std::slice::from_ref(&photo.path), tag.id, true)
            .unwrap();
        {
            let conn = store.write();
            let root_key = root.to_string_lossy();
            library::repo::insert_root(&conn, &root_key).unwrap();
            conn.execute(
                "INSERT INTO indexed_assets(root_path,path,parent_path,id,name,extension,kind,modified_at_ms,size_bytes,has_sidecar,scan_id)
                 VALUES (?1,?2,?3,?4,'a.jpg','JPG','jpeg',2,1,0,1)",
                rusqlite::params![root_key, photo.path.to_string_lossy(), directory.to_string_lossy(), photo.id],
            ).unwrap();
        }
        let browser = TagBrowser::new(store.clone(), MetadataFacade::new(None));
        assert_eq!(browser.tree().unwrap().count, 0);
        store
            .write()
            .execute(
                "INSERT INTO indexed_roots(root_path,asset_count,directory_count) VALUES (?1,1,2)",
                [root.to_string_lossy()],
            )
            .unwrap();
        assert_eq!(browser.tree().unwrap().count, 1);
        repo::store_snapshot(&store.write(), &root, &directory, "[]").unwrap();
        assert_eq!(browser.tree().unwrap().count, 0);
        repo::forget_root(&store.write(), &root).unwrap();
        repo::store_snapshot(&store.write(), &root, &root.join("sub"), "").unwrap();
        assert_eq!(browser.tree().unwrap().count, 0);
        snapshot(&store, &root, &photo);
        assert_eq!(browser.tree().unwrap().count, 1);
    }
}
