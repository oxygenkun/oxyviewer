//! A first listing by name can defer ordinary file attributes until a page
//! actually needs them. The complete scanner still owns the durable list.
use super::{
    AssetFormat, AssetKind, AssetOrder, AssetQuery, AssetSort, AssetSummary, FsError, Page,
    SCAN_PROGRESS_INTERVAL, ScanContext, ScanProgress, Sidecars, page_positions,
    summary_from_metadata,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

struct Entry {
    name: String,
    kind: AssetKind,
    // A symlink needs a target lookup during enumeration to determine
    // membership. Never resolve it again to materialize a later page.
    link: Option<Box<fs::Metadata>>,
}

enum Cache {
    Partial(HashMap<usize, AssetSummary>),
    Complete(Arc<Vec<AssetSummary>>, Arc<AssetOrder>),
}

pub(crate) struct NameListing {
    root: PathBuf,
    resolved: PathBuf,
    entries: Vec<Entry>,
    sidecars: Sidecars,
    cache: Mutex<Cache>,
}

impl NameListing {
    pub(crate) fn supports(query: &AssetQuery) -> bool {
        query.sort == AssetSort::Name
            && query.search.as_ref().is_none_or(String::is_empty)
            && query.kind.is_none()
            && query.tag_ids.is_empty()
            && query.person_tuple_filter.is_none()
            && !query.needs_metadata_enrichment()
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn scan(
        root: &Path,
        expected_resolved: &Path,
        mut report: impl FnMut(ScanProgress),
        cancelled: impl Fn() -> bool,
        context: &mut ScanContext,
    ) -> Result<Self, FsError> {
        let start = Instant::now();
        let mut progress = ScanProgress::default();
        report(progress);
        if cancelled() {
            return Err(FsError::Cancelled);
        }
        let resolved = root.canonicalize()?;
        if resolved != expected_resolved {
            return Err(FsError::OutsideSessionRoot(resolved));
        }
        let mut keyed = Vec::new();
        let mut sidecars = Sidecars::default();
        for (index, entry) in fs::read_dir(root)?.enumerate() {
            if cancelled() {
                return Err(FsError::Cancelled);
            }
            if index != 0 && index.is_multiple_of(SCAN_PROGRESS_INTERVAL) {
                progress.discovered_count = keyed.len();
                progress.enumeration_ms = start.elapsed().as_millis() as u64;
                report(progress);
            }
            let entry = entry?;
            let ty = entry.file_type()?;
            let name = entry.file_name();
            if ty.is_dir() {
                context.add(root, &name);
                continue;
            }
            if ty.is_symlink() {
                context.discard();
            } else if !ty.is_file() {
                continue;
            }
            let path = Path::new(&name);
            let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
                continue;
            };
            if extension.eq_ignore_ascii_case("xmp") {
                if ty.is_file() || entry.path().is_file() {
                    sidecars.insert(path);
                }
                continue;
            }
            let Some(kind) = AssetKind::from_extension(extension) else {
                continue;
            };
            let link = if ty.is_symlink() {
                match fs::metadata(entry.path()) {
                    Ok(metadata) if metadata.is_file() => Some(Box::new(metadata)),
                    Ok(_) => continue,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                }
            } else {
                None
            };
            let name = name.into_string().map_err(|_| FsError::InvalidFileName)?;
            keyed.push((name.to_ascii_lowercase(), Entry { name, kind, link }));
        }
        progress.discovered_count = keyed.len();
        progress.enumeration_ms = start.elapsed().as_millis() as u64;
        report(progress);
        if cancelled() {
            return Err(FsError::Cancelled);
        }
        keyed.sort_unstable_by(|(a, left), (b, right)| {
            a.cmp(b).then_with(|| left.name.cmp(&right.name))
        });
        let entries = keyed.into_iter().map(|(_, entry)| entry).collect();
        if cancelled() {
            return Err(FsError::Cancelled);
        }
        let listing = Self {
            root: root.to_owned(),
            resolved,
            entries,
            sidecars,
            cache: Mutex::new(Cache::Partial(HashMap::new())),
        };
        listing.check_directory()?;
        Ok(listing)
    }

    fn check_directory(&self) -> Result<(), FsError> {
        if self.root.canonicalize()? != self.resolved {
            return Err(FsError::OutsideSessionRoot(self.root.clone()));
        }
        Ok(())
    }

    fn read(&self, position: usize) -> Result<AssetSummary, FsError> {
        let entry = &self.entries[position];
        let name = Path::new(&entry.name);
        let path = self.root.join(name);
        let observed;
        let metadata = if let Some(link) = &entry.link {
            link.as_ref()
        } else {
            // An ordinary entry may have been replaced since the name scan.
            observed = fs::symlink_metadata(&path)?;
            if !observed.is_file() {
                return Err(FsError::InvalidFileName);
            }
            &observed
        };
        let format = AssetFormat {
            kind: entry.kind,
            extension: name
                .extension()
                .and_then(|ext| ext.to_str())
                .ok_or(FsError::InvalidFileName)?
                .to_ascii_uppercase(),
        };
        summary_from_metadata(
            path,
            format,
            metadata,
            self.sidecars.contains(name, entry.kind),
        )
    }

    fn read_missing(
        &self,
        missing: Vec<usize>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Vec<(usize, AssetSummary)>, FsError> {
        let mut new = Vec::with_capacity(missing.len());
        if !missing.is_empty() {
            self.check_directory()?;
            for index in missing {
                if cancelled() {
                    return Err(FsError::Cancelled);
                }
                new.push((index, self.read(index)?));
            }
            self.check_directory()?;
        }
        Ok(new)
    }

    pub(crate) fn page(
        &self,
        query: &AssetQuery,
        offset: usize,
        cancelled: impl Fn() -> bool,
    ) -> Result<Page<AssetSummary>, FsError> {
        if cancelled() {
            return Err(FsError::Cancelled);
        }
        if !Self::supports(query) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected unfiltered name order",
            )
            .into());
        }
        let (positions, next_cursor) = page_positions(self.len(), query, offset);
        let missing: Vec<_> = match &*self.cache.lock() {
            Cache::Complete(assets, order) => return Ok(order.page(assets, query, offset)),
            Cache::Partial(known) => positions
                .clone()
                .filter(|i| !known.contains_key(i))
                .collect(),
        };
        // No I/O under the cache lock. A concurrent read or reconciliation
        // gets priority over this read when it commits first.
        let new = self.read_missing(missing, &cancelled);
        if cancelled() {
            return Err(FsError::Cancelled);
        }
        match &mut *self.cache.lock() {
            Cache::Complete(assets, order) => Ok(order.page(assets, query, offset)),
            Cache::Partial(known) => {
                for (index, summary) in new? {
                    known.entry(index).or_insert(summary);
                }
                Ok(Page {
                    items: positions.map(|index| known[&index].clone()).collect(),
                    total: self.len(),
                    next_cursor,
                })
            }
        }
    }

    /// Validate membership outside the publication lock. Under it, check
    /// every committed page before handing all later readers the same Arc.
    pub(crate) fn reconcile(&self, assets: Arc<Vec<AssetSummary>>) -> bool {
        if assets.len() != self.len() {
            return false;
        }
        let order = Arc::new(AssetOrder::new(&assets, &AssetQuery::default()));
        for (entry, &index) in self.entries.iter().zip(&order.indices) {
            let asset = &assets[index];
            if asset.name != entry.name
                || asset.kind != entry.kind
                || asset.path.parent() != Some(self.root.as_path())
                || asset.path.file_name() != Some(entry.name.as_ref())
                || asset.has_sidecar != self.sidecars.contains(Path::new(&entry.name), entry.kind)
            {
                return false;
            }
        }
        let mut cache = self.cache.lock();
        match &*cache {
            Cache::Complete(current, _) => return Arc::ptr_eq(current, &assets),
            Cache::Partial(known) => {
                if known
                    .iter()
                    .any(|(&position, value)| assets[order.indices[position]] != *value)
                {
                    return false;
                }
            }
        }
        *cache = Cache::Complete(assets, order);
        true
    }

    pub(crate) fn reconciled_order(&self) -> Option<Arc<AssetOrder>> {
        match &*self.cache.lock() {
            Cache::Partial(_) => None,
            Cache::Complete(_, order) => Some(Arc::clone(order)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        browse::types::SortDirection,
        files::{FsCatalog, page_assets, scan_index_assets},
    };
    use std::cell::Cell;

    fn scan(root: &Path) -> NameListing {
        NameListing::scan(
            root,
            &root.canonicalize().unwrap(),
            |_| {},
            || false,
            &mut ScanContext::Background,
        )
        .unwrap()
    }

    fn query() -> AssetQuery {
        AssetQuery {
            page_size: Some(1),
            ..Default::default()
        }
    }

    #[test]
    fn pages_match_complete_order_and_pairing_in_both_directions() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        for name in [
            "A.CR3",
            "A.JpG",
            "A.MP4",
            "A.xMp",
            "b.NeF",
            "旅.png",
            "notes.txt",
        ] {
            fs::write(root.join(name), name).unwrap();
        }
        fs::create_dir(root.join("child.jpg")).unwrap();
        fs::write(root.join("child.jpg/nested.png"), "nested").unwrap();
        let files = FsCatalog::default();
        let mut children = ScanContext::begin(&files);
        let listing = NameListing::scan(
            root,
            &root.canonicalize().unwrap(),
            |_| {},
            || false,
            &mut children,
        )
        .unwrap();
        children.publish(&files, root);
        assert_eq!(files.directory_cache.read()[root][0].name, "child.jpg");
        assert_eq!(listing.len(), 5);
        let complete = scan_index_assets(root).unwrap();
        for direction in [SortDirection::Ascending, SortDirection::Descending] {
            let query = AssetQuery {
                page_size: Some(2),
                direction,
                ..Default::default()
            };
            for offset in [0, 2, 4, usize::MAX] {
                let page = listing.page(&query, offset, || false).unwrap();
                let expected = page_assets(&complete, &query, offset);
                assert_eq!(page.items, expected.items);
                assert_eq!(page.total, expected.total);
                assert_eq!(page.next_cursor, expected.next_cursor);
            }
        }
        assert!(listing.reconcile(Arc::new(complete)));
    }

    #[test]
    fn only_requested_names_are_observed_and_accepted_results_never_drift() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        fs::write(root.join("a.jpg"), "a").unwrap();
        fs::write(root.join("b.jpg"), "b").unwrap();
        let listing = scan(root);
        let first = listing.page(&query(), 0, || false).unwrap();
        assert_eq!(first.items[0].size_bytes, 1);
        fs::write(root.join("a.jpg"), "changed").unwrap();
        fs::write(root.join("b.jpg"), "changed").unwrap();
        assert_eq!(
            first.items,
            listing.page(&query(), 0, || false).unwrap().items
        );
        assert_eq!(
            listing.page(&query(), 1, || false).unwrap().items[0].size_bytes,
            7
        );
        assert!(!listing.reconcile(Arc::new(scan_index_assets(root).unwrap())));
        assert_eq!(
            first.items,
            listing.page(&query(), 0, || false).unwrap().items
        );
    }

    #[test]
    fn promotion_requires_identical_membership_and_shares_the_completed_list() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        fs::write(root.join("a.jpg"), "a").unwrap();
        fs::write(root.join("b.jpg"), "b").unwrap();
        let listing = scan(root);
        let first = listing.page(&query(), 0, || false).unwrap();
        fs::rename(root.join("b.jpg"), root.join("c.jpg")).unwrap();
        assert!(!listing.reconcile(Arc::new(scan_index_assets(root).unwrap())));
        fs::rename(root.join("c.jpg"), root.join("b.jpg")).unwrap();
        fs::write(root.join("b.xmp"), "xmp").unwrap();
        assert!(!listing.reconcile(Arc::new(scan_index_assets(root).unwrap())));
        fs::remove_file(root.join("b.xmp")).unwrap();
        let assets = Arc::new(scan_index_assets(root).unwrap());
        assert!(listing.reconciled_order().is_none());
        assert!(listing.reconcile(Arc::clone(&assets)));
        assert_eq!(Arc::strong_count(&assets), 2);
        let order = listing.reconciled_order().unwrap();
        assert_eq!(order.page(&assets, &query(), 0).items, first.items);
        fs::remove_file(root.join("b.jpg")).unwrap();
        assert_eq!(
            first.items,
            listing.page(&query(), 0, || false).unwrap().items
        );
        assert_eq!(
            listing.page(&query(), 1, || false).unwrap().items[0].name,
            "b.jpg"
        );
    }

    #[test]
    fn concurrent_promotion_and_page_commit_choose_one_observation() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        fs::write(root.join("a.jpg"), "a").unwrap();
        let listing = scan(root);
        let mut complete = scan_index_assets(root).unwrap();
        complete[0].size_bytes = 4;
        let (promoted, page) = std::thread::scope(|scope| {
            let task = scope.spawn(|| listing.page(&query(), 0, || false).unwrap());
            let promoted = listing.reconcile(Arc::new(complete));
            (promoted, task.join().unwrap())
        });
        assert_eq!(page.items[0].size_bytes, if promoted { 4 } else { 1 });
        assert_eq!(
            listing.page(&query(), 0, || false).unwrap().items,
            page.items
        );
    }

    #[test]
    fn cancellation_and_unsupported_queries_never_return_partial_pages() {
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path();
        fs::write(root.join("a.jpg"), "a").unwrap();
        let stop = Cell::new(false);
        let result = NameListing::scan(
            root,
            &root.canonicalize().unwrap(),
            |progress| stop.set(progress.discovered_count > 0),
            || stop.get(),
            &mut ScanContext::Background,
        );
        assert!(matches!(result, Err(FsError::Cancelled)));
        let listing = scan(root);
        for query in [
            AssetQuery {
                sort: AssetSort::Modified,
                ..query()
            },
            AssetQuery {
                minimum_rating: Some(1),
                ..query()
            },
            AssetQuery {
                search: Some("a".into()),
                ..query()
            },
            AssetQuery {
                kind: Some(AssetKind::Raw),
                ..query()
            },
        ] {
            assert!(!NameListing::supports(&query));
            assert!(listing.page(&query, 0, || false).is_err());
        }
        let checkpoints = Cell::new(0);
        let page = listing.page(&query(), 0, || {
            checkpoints.set(checkpoints.get() + 1);
            checkpoints.get() > 2
        });
        assert!(matches!(page, Err(FsError::Cancelled)));
        fs::remove_file(root.join("a.jpg")).unwrap();
        assert!(listing.page(&query(), 0, || false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn existing_links_are_observed_once_and_later_links_are_not_followed() {
        use std::os::unix::fs::symlink;
        let volume = tempfile::tempdir().unwrap();
        let root = volume.path().join("photos");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("b.jpg"), "b").unwrap();
        symlink("b.jpg", root.join("a.jpg")).unwrap();
        symlink("absent", root.join("broken.jpg")).unwrap();
        let listing = scan(&root);
        assert_eq!(listing.len(), 2);
        fs::remove_file(root.join("b.jpg")).unwrap();
        fs::write(volume.path().join("outside.jpg"), "outside").unwrap();
        symlink("../outside.jpg", root.join("b.jpg")).unwrap();
        assert_eq!(
            listing.page(&query(), 0, || false).unwrap().items[0].size_bytes,
            1
        );
        assert!(matches!(
            listing.page(&query(), 1, || false),
            Err(FsError::InvalidFileName)
        ));
        fs::rename(&root, volume.path().join("moved")).unwrap();
        symlink(volume.path(), &root).unwrap();
        assert!(matches!(
            NameListing::scan(
                &root,
                &listing.resolved,
                |_| {},
                || false,
                &mut ScanContext::Background
            ),
            Err(FsError::OutsideSessionRoot(_))
        ));
        assert!(matches!(
            listing.page(&query(), 1, || false),
            Err(FsError::OutsideSessionRoot(_))
        ));
    }
}
