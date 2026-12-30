//! A selected photo can have independently scheduled preview and metadata readers.
//! Keep only weak references in the registry. A selection or an active reader
//! owns the mapping, so browsing a directory never retains its image contents.
use crate::source::{FileObservation, observe_media_file, open_observed};
use oxy_metadata_parser::{SiftFile, Tag};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Default)]
struct Slot {
    mapping: Mutex<Option<Arc<Mapping>>>,
    opens: AtomicUsize,
}

struct Mapping {
    source: FileObservation,
    file: SiftFile,
    tags: OnceLock<Result<Vec<Tag>, String>>,
    raw_dimensions: Mutex<Option<crate::ImageDimensions>>,
}

/// Retains a lazily opened media input across consumers of one selection.
/// Creating a scope performs no filesystem access or wait on native reads.
pub struct MediaReadScope(Arc<Slot>);

impl MediaReadScope {
    pub fn for_path(path: &Path) -> Option<Self> {
        crate::types::AssetKind::from_path(path)
            .is_some()
            .then(|| Self::acquire(path))
    }

    /// Number of successful content opens across the active selection.
    /// Does not wait on a reader or access the filesystem.
    pub fn content_opens(&self) -> usize {
        self.0.opens.load(Ordering::Relaxed)
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn hold_mapping_lock(&self) -> impl Drop + '_ {
        self.0.mapping.lock().unwrap()
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn has_another_reader(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }

    fn slots() -> &'static Mutex<HashMap<PathBuf, Weak<Slot>>> {
        static SLOTS: OnceLock<Mutex<HashMap<PathBuf, Weak<Slot>>>> = OnceLock::new();
        SLOTS.get_or_init(Mutex::default)
    }

    fn existing(path: &Path) -> Option<Self> {
        Self::slots()
            .lock()
            .unwrap()
            .get(path)
            .and_then(Weak::upgrade)
            .map(Self)
    }

    fn acquire(path: &Path) -> Self {
        let mut slots = Self::slots().lock().unwrap();
        if let Some(slot) = slots.get(path).and_then(Weak::upgrade) {
            return Self(slot);
        }
        slots.retain(|_, slot| slot.strong_count() > 0);
        let slot = Arc::new(Slot::default());
        slots.insert(path.to_owned(), Arc::downgrade(&slot));
        Self(slot)
    }
}

pub(crate) struct MediaInput {
    _scope: MediaReadScope,
    mapping: Arc<Mapping>,
}

impl MediaInput {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        Self::open_in(path, MediaReadScope::acquire(path))
    }

    /// Validate the actual mapping used by the decoder, rather than opening
    /// the path once for validation and again for the bytes.
    pub(crate) fn open_for_revision(
        path: &Path,
        expected: &crate::SourceRevision,
    ) -> Result<Self, crate::MediaError> {
        let input = Self::open(path)?;
        let observed = &input.mapping.source;
        if observed.canonical_path != expected.canonical_path
            || observed.file_identity != expected.file_identity
            || observed.size_bytes != expected.size_bytes
            || observed.modified != expected.modified
            || observed.revision_id() != expected.revision_id
        {
            return Err(crate::MediaError::StaleSourceRevision);
        }
        Ok(input)
    }

    pub(crate) fn open_if_active(path: &Path) -> Option<io::Result<Self>> {
        MediaReadScope::existing(path).map(|scope| Self::open_in(path, scope))
    }

    fn open_in(path: &Path, scope: MediaReadScope) -> io::Result<Self> {
        let mapping = {
            // Only readers of this exact path wait for its first open. Parsing
            // and decoding run independently once the shared mapping is ready.
            let mut slot = scope.0.mapping.lock().unwrap();
            if let Some(current) = slot.as_ref()
                && current.source == observe_media_file(path)?
            {
                Arc::clone(current)
            } else {
                let (handle, source) = open_observed(path)?;
                scope.0.opens.fetch_add(1, Ordering::Relaxed);
                let file = SiftFile::from_file(&handle, path).map_err(io::Error::other)?;
                let mapping = Arc::new(Mapping {
                    source,
                    file,
                    tags: OnceLock::new(),
                    raw_dimensions: Mutex::new(None),
                });
                *slot = Some(Arc::clone(&mapping));
                mapping
            }
        };
        Ok(Self {
            _scope: scope,
            mapping,
        })
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.mapping.file.data()
    }

    pub(crate) fn reader(&self) -> io::Cursor<&[u8]> {
        io::Cursor::new(self.bytes())
    }

    /// Metadata and full viewing share the same RAW probe for this
    /// mapping. Other paths and readers of its bytes never wait on it.
    pub(crate) fn raw_dimensions(&self) -> Result<crate::ImageDimensions, String> {
        let mut dimensions = self.mapping.raw_dimensions.lock().unwrap();
        if let Some(size) = *dimensions {
            return Ok(size);
        }
        let size = if self.bytes().starts_with(b"FOVb") {
            crate::formats::raw::x3f::preview(self.bytes())?.1.0
        } else {
            crate::backends::libraw::buffer_dimensions(self.bytes())?
        };
        *dimensions = Some(size);
        Ok(size)
    }

    pub(crate) fn tags(&self) -> Result<&[Tag], crate::metadata::MetadataReadError> {
        self.mapping
            .tags
            .get_or_init(|| {
                self.mapping
                    .file
                    .parse()
                    .map(|doc| doc.tags())
                    .map_err(|e| e.to_string())
            })
            .as_deref()
            .map_err(|e| crate::metadata::MetadataReadError::Read(e.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{
        MetadataReader, NativeMetadataReader, read_capture_summary, read_with_dimensions,
    };
    use crate::types::AssetKind;
    use std::{fs, sync::Barrier, thread};

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires AJKC0638.CR3 and exclusive RAW admission (--test-threads=1)"]
    fn hdr_grid_releases_the_raw_slot_before_geometry() {
        use crate::{
            control::CancellationToken,
            decode_control::{DecodePriority, acquire_raw_full_decode},
            pipeline::raw::full_with_interim,
        };
        use std::{
            cell::Cell,
            time::{Duration, Instant},
        };

        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/AJKC0638.CR3")
            .canonicalize()
            .unwrap();
        let cache = tempfile::tempdir().unwrap();
        let selected = MediaReadScope::for_path(&path).unwrap();
        let load = |token: &CancellationToken| {
            full_with_interim(&path, cache.path(), DecodePriority::Background, true, token)
        };
        let foreground_admitted = || {
            // Try once. A later wakeup must not make a blocked attempt pass.
            let tried = Cell::new(false);
            acquire_raw_full_decode(DecodePriority::Foreground, &|| tried.replace(true)).is_ok()
        };
        let token = CancellationToken::timed();
        thread::scope(|scope| {
            let worker = scope.spawn(|| load(&token));
            let deadline = Instant::now() + Duration::from_secs(10);
            while token.decode_started_at().is_none() {
                assert!(
                    !worker.is_finished() && Instant::now() < deadline,
                    "no HDR decode"
                );
                thread::sleep(Duration::from_millis(1));
            }
            // Decode uses the candidate's existing mapping. Geometry needs a
            // third owner (selection, candidate, revision check) before locking.
            let lock = selected.0.mapping.lock().unwrap();
            let during_decode = foreground_admitted();
            while Arc::strong_count(&selected.0) < 3
                && !worker.is_finished()
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(1));
            }
            let checking_geometry = Arc::strong_count(&selected.0) == 3 && !worker.is_finished();
            let during_geometry = foreground_admitted();
            token.cancel();
            drop(lock);
            let result = worker.join().unwrap();
            assert!(!during_decode, "grid decoded without the RAW slot");
            assert!(checking_geometry, "missed the blocked CR3 geometry check");
            assert!(during_geometry, "CR3 geometry held the RAW slot");
            assert!(matches!(result, Err(crate::MediaError::Cancelled)));
        });

        // Cancellation during the revision check must leave no cached grid.
        let retry = CancellationToken::timed();
        let grid = load(&retry).unwrap();
        assert!(retry.decode_started_at().is_some());
        assert_eq!(
            grid.image_facts.unwrap().source.candidate_id,
            "canon-pq-grid"
        );
    }

    #[test]
    fn a_selection_shares_one_mapping_and_releases_it_on_last_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ARW");
        let selected = MediaReadScope::for_path(&path).unwrap();
        assert!(selected.0.mapping.lock().unwrap().is_none());
        assert!(MediaInput::open(&path).is_err());
        fs::write(&path, b"II*\0\x08\0\0\0\0\0\0\0\0\0").unwrap();
        let barrier = Barrier::new(4);
        let readers = thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        MediaInput::open(&path).unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|job| job.join().unwrap())
                .collect::<Vec<_>>()
        });
        let weak = Arc::downgrade(&readers[0].mapping);
        assert!(
            readers
                .iter()
                .all(|reader| Arc::ptr_eq(&reader.mapping, &readers[0].mapping))
        );
        assert_eq!(selected.content_opens(), 1);
        drop(readers);
        assert!(weak.upgrade().is_some());
        drop(selected);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn replacement_with_same_size_and_time_cannot_reuse_old_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("same.arw");
        let replacement = dir.path().join("replacement.arw");
        fs::write(&path, b"first version").unwrap();
        let original = crate::SourceRevision::observe(&path).unwrap();
        let first = MediaInput::open_for_revision(&path, &original).unwrap();
        *first.mapping.raw_dimensions.lock().unwrap() = Some((4000, 3000).into());
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&replacement, b"other version").unwrap();
        fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert!(matches!(
            MediaInput::open_for_revision(&path, &original),
            Err(crate::MediaError::StaleSourceRevision)
        ));
        let next = MediaInput::open(&path).unwrap();
        assert!(next.mapping.raw_dimensions.lock().unwrap().is_none());
        assert_eq!(first.raw_dimensions().unwrap(), (4000, 3000).into());
        assert_eq!(next._scope.content_opens(), 2);
        assert_eq!(first.bytes(), b"first version");
        assert_eq!(next.bytes(), b"other version");
        assert_ne!(
            first.mapping.source.revision_id(),
            next.mapping.source.revision_id()
        );
    }

    #[test]
    fn sony_preview_and_details_share_input_and_keep_camera_geometry() {
        let path = std::env::var_os("OXY_SONY_ARW_FIXTURE").map_or_else(
            || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/DSC00529.ARW"),
            PathBuf::from,
        );
        if !path.exists() {
            return;
        }
        let selected = MediaReadScope::for_path(&path).unwrap();
        let (dimensions, document) = read_with_dimensions(&path, AssetKind::Raw);
        let document = document.unwrap();
        let mapping = selected.0.mapping.lock().unwrap().clone().unwrap();
        let probed = mapping.raw_dimensions.lock().unwrap().unwrap();
        assert_eq!(crate::pipeline::raw::dimensions(&path).unwrap(), probed);
        let (thumbnail, size) = crate::backends::libraw::embedded(&path, 512).unwrap();
        drop(thumbnail);
        let (_, reference) = crate::backends::libraw::embedded(&path, 0).unwrap();
        assert_eq!(reference, size);
        assert_eq!(selected.content_opens(), 1);
        assert_eq!(dimensions, Some((size.0.width, size.0.height)));
        assert_eq!(read_capture_summary(&path).unwrap(), document.capture);
        assert_eq!(
            NativeMetadataReader.read(&path, dimensions).unwrap(),
            document
        );
        assert!(Arc::ptr_eq(
            selected.0.mapping.lock().unwrap().as_ref().unwrap(),
            &mapping
        ));
    }
}
