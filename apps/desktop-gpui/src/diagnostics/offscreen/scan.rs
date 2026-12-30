//! Optional concurrent work for the isolated zoom replay. Observe the
//! existing event stream without consuming events or polling queue locks.
use super::{Profile, Replay};
use crate::inspector::management::ScanDelivery;
use oxy_core::{OxyApp, events::CoreEvent};
use std::{
    cell::OnceCell,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tempfile::TempDir;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Load {
    Control,
    Index,
    IndexAndTags,
}

pub(super) struct Workload {
    root: TempDir,
    storage: String,
    load: Load,
    files: usize,
    repeats: usize,
    embedded_at_exit: OnceCell<usize>,
    pub events: Arc<Progress>,
}

#[derive(Default)]
pub(super) struct Progress {
    directories: OnceLock<Instant>,
    index: OnceLock<(Instant, usize)>,
    embedded: OnceLock<Instant>,
    embedded_count: AtomicUsize,
    tags: OnceLock<(Instant, usize)>,
    error: OnceLock<String>,
}

impl Progress {
    pub fn observe(&self, event: &CoreEvent) {
        match event {
            CoreEvent::LibraryDirectoriesIndexed(_) => {
                self.directories.get_or_init(Instant::now);
            }
            CoreEvent::LibraryIndexed(update) => {
                let _ = self.index.set((Instant::now(), update.asset_count));
            }
            CoreEvent::LibraryDirectoryIndexFailed(_) => {
                let _ = self.error.set("Background index failed".into());
            }
            CoreEvent::TagScanProgress(status) => {
                if status.cancelled || status.failed != 0 {
                    let _ = self.error.set("Background tag scan failed".into());
                }
                if status.reading_embedded {
                    self.embedded.get_or_init(Instant::now);
                    self.embedded_count
                        .store(status.processed, Ordering::Relaxed);
                }
                if !status.running {
                    let _ = self.tags.set((Instant::now(), status.processed));
                }
            }
            _ => {}
        }
    }
}

impl Workload {
    pub fn prepare(mode: &Replay, profile: &Profile) -> Result<Option<Self>, String> {
        let repeats = std::env::var_os("OXY_GPUI_ZOOM_SCAN_REPEATS");
        let parent = std::env::var_os("OXY_GPUI_ZOOM_SCAN_PARENT").map(PathBuf::from);
        let Some(value) = std::env::var_os("OXY_GPUI_ZOOM_SCAN") else {
            if parent.is_some() {
                return Err("OXY_GPUI_ZOOM_SCAN_PARENT requires OXY_GPUI_ZOOM_SCAN".into());
            }
            if repeats.is_some() {
                return Err("OXY_GPUI_ZOOM_SCAN_REPEATS requires OXY_GPUI_ZOOM_SCAN".into());
            }
            return Ok(None);
        };
        let Replay::Zoom {
            paths,
            rapid: false,
        } = mode
        else {
            return Err("OXY_GPUI_ZOOM_SCAN requires --perf-zoom --offscreen".into());
        };
        let load = match value.to_str() {
            Some("control") => Load::Control,
            Some("index") => Load::Index,
            Some("scan") => Load::IndexAndTags,
            _ => return Err("Expected OXY_GPUI_ZOOM_SCAN=control, index or scan".into()),
        };
        let repeats = match repeats {
            None => 1,
            Some(n) => n
                .to_str()
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| (1..=1024).contains(n))
                .ok_or("Expected OXY_GPUI_ZOOM_SCAN_REPEATS between 1 and 1024")?,
        };
        Self::stage(paths, profile, parent.as_deref(), load, repeats).map(Some)
    }

    fn stage(
        paths: &[PathBuf],
        profile: &Profile,
        parent: Option<&Path>,
        load: Load,
        repeats: usize,
    ) -> Result<Self, String> {
        // Both arms stage identical files before opening the window. Never
        // register the caller's photo directory or write mirrors beside it.
        if parent.is_some_and(|dir| !dir.is_absolute() || !dir.is_dir()) {
            return Err("OXY_GPUI_ZOOM_SCAN_PARENT must be an existing absolute directory".into());
        }
        let files = paths
            .len()
            .checked_mul(repeats)
            .ok_or("Too many background photos")?;
        let data = profile.paths().data_dir;
        std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let root = builder
            .prefix("oxy-gpui-scan-")
            .tempdir_in(parent.unwrap_or(&data))
            .map_err(|e| format!("Cannot create scan directory: {}", e.kind()))?;
        let mut scan_volume = None;
        let mut foreground = String::with_capacity(paths.len());
        for (i, path) in paths.iter().enumerate() {
            let extension = path.extension().ok_or("Expected photos with extensions")?;
            let copy = root.path().join(i.to_string()).with_extension(extension);
            std::fs::copy(path, &copy).map_err(|e| e.to_string())?;
            if i == 0 {
                scan_volume = volume(&copy);
            }
            foreground.push(match same_volume(scan_volume, volume(path)) {
                Some(true) => 's',
                Some(false) => 'd',
                None => 'u',
            });
            // Exercise more paths without duplicating a camera card's bytes.
            // Only link the private copy, never the caller's file.
            for pass in 1..repeats {
                let name = (pass * paths.len() + i).to_string();
                std::fs::hard_link(&copy, root.path().join(name).with_extension(extension))
                    .map_err(|e| e.to_string())?;
            }
        }
        // Use a regular file so the profile measurement works with Windows
        // file handles too. All observations precede the timed replay.
        let profile_volume = tempfile::NamedTempFile::new_in(data)
            .ok()
            .and_then(|probe| volume(probe.path()));
        let relation = match same_volume(scan_volume, profile_volume) {
            Some(true) => "shared",
            Some(false) => "separate",
            None => "unknown",
        };
        let location = if parent.is_some() {
            "custom"
        } else {
            "profile"
        };
        Ok(Self {
            root,
            storage: format!(
                "scan_parent={location} profile_volume={relation} scan_volumes={foreground}"
            ),
            load,
            files,
            repeats,
            embedded_at_exit: OnceCell::new(),
            events: Arc::default(),
        })
    }

    pub fn start(&self, app: &Arc<OxyApp>) -> Result<(), String> {
        if self.load == Load::Control {
            return Ok(());
        }
        let root = self.root.path().to_owned();
        let scan_tags = self.load == Load::IndexAndTags;
        let core = Arc::clone(app);
        let events = Arc::clone(&self.events);
        app.runtime
            .spawn_named("gpui-zoom-scan".into(), move || {
                // Core canonicalizes the temporary path during registration.
                if let Err(e) = core.library_service.add_root(&root).and_then(|roots| {
                    let [registered] = roots.as_slice() else {
                        return Err("Expected one isolated scan root".into());
                    };
                    if scan_tags {
                        core.tag_scan.start(Some(registered.clone()))?;
                    }
                    Ok(())
                }) {
                    let _ = events.error.set(e);
                }
            })
            .map_err(|e| e.to_string())
    }

    pub fn finished(
        &self,
        start: Instant,
        left: Option<(Instant, ScanDelivery)>,
    ) -> Result<bool, String> {
        let progress = &self.events;
        if let Some(e) = progress.error.get() {
            return Err(e.clone());
        }
        let Some((left, ui)) = left else {
            return Ok(false);
        };
        let elapsed = |at: Instant| at.duration_since(start).as_micros();
        let zoom = elapsed(left);
        let repeats = self.repeats;
        let storage = format_args!(
            "{} ui_selected={} ui_batches={} ui_marks={} ui_tags={}",
            self.storage, ui.selected, ui.batches, ui.marks, ui.tags,
        );
        if self.load == Load::Control {
            println!(
                "zoom_scan=control files={} repeats={repeats} zoom_us={zoom} {storage}",
                self.files
            );
            return Ok(true);
        }
        // Freeze the last periodic count before dispatching frames during
        // the drain. Index-only runs never report tag progress.
        let observed = (self.load == Load::IndexAndTags).then(|| {
            *self
                .embedded_at_exit
                .get_or_init(|| progress.embedded_count.load(Ordering::Relaxed))
        });
        let pending = || {
            if left.elapsed() > Duration::from_secs(60) {
                Err("Background zoom work did not finish".into())
            } else {
                Ok(false)
            }
        };
        let Some(&(index, indexed)) = progress.index.get() else {
            return pending();
        };
        if indexed != self.files {
            return Err(format!(
                "Expected {} background photos, indexed {indexed}",
                self.files
            ));
        }
        let directories = *progress.directories.get().ok_or("Missing index stage")?;
        let Some(observed) = observed else {
            if progress.tags.get().is_some() || progress.embedded.get().is_some() {
                return Err("Unexpected tag scan during index replay".into());
            }
            println!(
                "zoom_scan=index files={indexed} repeats={repeats} zoom_us={zoom} directories_us={} index_us={} {storage}",
                elapsed(directories),
                elapsed(index),
            );
            return Ok(true);
        };
        let Some(&(tags, scanned)) = progress.tags.get() else {
            return pending();
        };
        if scanned != self.files {
            return Err(format!(
                "Expected {} background photos, scanned {scanned}",
                self.files
            ));
        }
        let embedded = *progress.embedded.get().ok_or("Missing tag stage")?;
        println!(
            "zoom_scan=scan files={indexed} repeats={repeats} embedded_at_exit={observed} zoom_us={zoom} directories_us={} index_us={} embedded_us={} tags_us={} {storage}",
            elapsed(directories),
            elapsed(index),
            elapsed(embedded),
            elapsed(tags),
        );
        Ok(true)
    }

    pub fn close(self) -> Result<(), String> {
        self.root
            .close()
            .map_err(|e| format!("Cannot remove staged photos: {}", e.kind()))
    }
}

fn volume(path: &Path) -> Option<u64> {
    oxy_media::SourceRevision::observe(path)
        .ok()?
        .diagnostic_volume()
}

fn same_volume(scan: Option<u64>, source: Option<u64>) -> Option<bool> {
    Some(scan? == source?)
}

#[test]
fn zoom_scan_compares_only_observed_volumes() {
    assert_eq!(same_volume(Some(7), Some(7)), Some(true));
    assert_eq!(same_volume(Some(7), Some(8)), Some(false));
    assert_eq!(same_volume(None, None), None);
    assert_eq!(same_volume(None, Some(7)), None);
    assert_eq!(same_volume(Some(7), None), None);
}

#[test]
fn zoom_scan_custom_parent_keeps_siblings_on_cleanup_and_copy_failure() {
    let profile = Profile::new(true).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("storage");
    let source = dir.path().join("input.jpg");
    let sentinel = parent.join("0.jpg");
    std::fs::write(&source, b"photo").unwrap();
    let stage =
        |paths: &[PathBuf], at: &Path| Workload::stage(paths, &profile, Some(at), Load::Control, 1);
    let paths = std::slice::from_ref(&source);
    for invalid in [Path::new(""), Path::new("."), &parent, &source] {
        assert!(stage(paths, invalid).is_err());
    }
    std::fs::create_dir(&parent).unwrap();
    std::fs::write(&sentinel, b"untouched").unwrap();
    let a = stage(paths, &parent).unwrap();
    let b = stage(paths, &parent).unwrap();
    assert_eq!(
        a.storage,
        "scan_parent=custom profile_volume=shared scan_volumes=s"
    );
    assert_eq!(a.root.path().parent(), Some(parent.as_path()));
    assert_ne!(a.root.path(), b.root.path());
    a.close().unwrap();
    assert_eq!(
        std::fs::read(b.root.path().join("0.jpg")).unwrap(),
        b"photo"
    );
    drop(b);
    assert!(stage(&[source.clone(), dir.path().join("missing.jpg")], &parent).is_err());
    assert_eq!(std::fs::read(&source).unwrap(), b"photo");
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"untouched");
    assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
}

#[test]
fn zoom_scan_registers_only_the_staged_photos_and_waits_for_both_events() {
    check_load(Load::IndexAndTags);
}

#[test]
fn zoom_scan_index_finishes_without_starting_a_tag_read() {
    check_load(Load::Index);
}

#[cfg(test)]
fn check_load(load: Load) {
    let input = tempfile::tempdir().unwrap();
    let path = input.path().join("test.jpg");
    image::RgbImage::new(20, 10).save(&path).unwrap();
    let profile = Profile::new(true).unwrap();
    let scan = Workload::stage(&[path.clone(), path.clone()], &profile, None, load, 3).unwrap();
    assert_eq!(scan.files, 6);
    assert_eq!(
        scan.storage,
        "scan_parent=profile profile_volume=shared scan_volumes=ss"
    );
    // Updating a private file must never modify the supplied original.
    let original = std::fs::read(&path).unwrap();
    let root = scan.root.path();
    std::fs::write(root.join("2.jpg"), b"private").unwrap();
    assert_eq!(std::fs::read(root.join("0.jpg")).unwrap(), b"private");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::write(root.join("0.jpg"), original).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let start = Instant::now();
    scan.start(&app).unwrap();
    let deadline = start + Duration::from_secs(5);
    loop {
        let event = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        scan.events.observe(&event);
        let ready = scan
            .finished(start, Some((start, ScanDelivery::default())))
            .unwrap();
        assert_eq!(
            ready,
            scan.events.index.get().is_some()
                && (load == Load::Index || scan.events.tags.get().is_some())
        );
        if ready {
            break;
        }
    }
    assert!(!scan.finished(start, None).unwrap());
    if load == Load::Index {
        assert!(scan.events.embedded.get().is_none() && scan.events.tags.get().is_none());
        assert!(!app.tag_scan.status().running);
    } else {
        assert_eq!(scan.events.embedded_count.load(Ordering::Relaxed), 6);
    }
    assert_eq!(
        scan.embedded_at_exit.get(),
        (load == Load::IndexAndTags).then_some(&0)
    );
    let registered = app.library_service.roots().unwrap();
    assert_eq!(registered, [root.canonicalize().unwrap()]);
    assert_eq!(std::fs::read_dir(input.path()).unwrap().count(), 1);
    assert!(app.shutdown(Duration::from_secs(3)));
    scan.close().unwrap();
}
