//! Optional concurrent work for the isolated zoom replay. Observe the
//! existing event stream without consuming events or polling queue locks.
use super::{Profile, Replay};
use oxy_core::{OxyApp, events::CoreEvent};
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

pub(super) struct Workload {
    root: Option<PathBuf>,
    files: usize,
    pub events: Arc<Progress>,
}

#[derive(Default)]
pub(super) struct Progress {
    directories: OnceLock<Instant>,
    index: OnceLock<(Instant, usize)>,
    embedded: OnceLock<Instant>,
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
        let Some(value) = std::env::var_os("OXY_GPUI_ZOOM_SCAN") else {
            return Ok(None);
        };
        let Replay::Zoom {
            paths,
            rapid: false,
        } = mode
        else {
            return Err("OXY_GPUI_ZOOM_SCAN requires --perf-zoom --offscreen".into());
        };
        let scan = match value.to_str() {
            Some("control") => false,
            Some("scan") => true,
            _ => return Err("Expected OXY_GPUI_ZOOM_SCAN=control or scan".into()),
        };
        Self::stage(paths, profile, scan).map(Some)
    }

    fn stage(paths: &[PathBuf], profile: &Profile, scan: bool) -> Result<Self, String> {
        // Both arms stage identical files before opening the window. Never
        // register the caller's photo directory or write mirrors beside it.
        let root = profile.paths().data_dir.join("zoom-scan");
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        for (i, path) in paths.iter().enumerate() {
            let extension = path.extension().ok_or("Expected photos with extensions")?;
            let copy = root.join(i.to_string()).with_extension(extension);
            std::fs::copy(path, copy).map_err(|e| e.to_string())?;
        }
        Ok(Self {
            root: scan.then_some(root),
            files: paths.len(),
            events: Arc::default(),
        })
    }

    pub fn start(&self, app: &Arc<OxyApp>) -> Result<(), String> {
        let Some(root) = self.root.clone() else {
            return Ok(());
        };
        let core = Arc::clone(app);
        let events = Arc::clone(&self.events);
        app.runtime
            .spawn_named("gpui-zoom-scan".into(), move || {
                // Core canonicalizes the temporary path during registration.
                if let Err(e) = core.library_service.add_root(&root).and_then(|roots| {
                    let [registered] = roots.as_slice() else {
                        return Err("Expected one isolated scan root".into());
                    };
                    core.tag_scan.start(Some(registered.clone()))
                }) {
                    let _ = events.error.set(e);
                }
            })
            .map_err(|e| e.to_string())
    }

    pub fn finished(&self, start: Instant, left: Option<Instant>) -> Result<bool, String> {
        let progress = &self.events;
        if let Some(e) = progress.error.get() {
            return Err(e.clone());
        }
        let Some(left) = left else {
            return Ok(false);
        };
        let elapsed = |at: Instant| at.duration_since(start).as_micros();
        let zoom = elapsed(left);
        if self.root.is_none() {
            println!("zoom_scan=control files={} zoom_us={zoom}", self.files);
            return Ok(true);
        }
        let (Some(&(index, indexed)), Some(&(tags, scanned))) =
            (progress.index.get(), progress.tags.get())
        else {
            if left.elapsed() > Duration::from_secs(60) {
                return Err("Background zoom work did not finish".into());
            }
            return Ok(false);
        };
        if indexed != self.files || scanned != self.files {
            return Err(format!(
                "Expected {} background photos, indexed {indexed}, scanned {scanned}",
                self.files
            ));
        }
        let directories = *progress.directories.get().ok_or("Missing index stage")?;
        let embedded = *progress.embedded.get().ok_or("Missing tag stage")?;
        println!(
            "zoom_scan=scan files={indexed} zoom_us={zoom} directories_us={} index_us={} embedded_us={} tags_us={}",
            elapsed(directories),
            elapsed(index),
            elapsed(embedded),
            elapsed(tags),
        );
        Ok(true)
    }
}

#[test]
fn zoom_scan_registers_only_the_staged_photos_and_waits_for_both_events() {
    let input = tempfile::tempdir().unwrap();
    let path = input.path().join("test.jpg");
    image::RgbImage::new(20, 10).save(&path).unwrap();
    let profile = Profile::new(true).unwrap();
    let scan = Workload::stage(&[path.clone(), path], &profile, true).unwrap();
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
        let ready = scan.finished(start, Some(start)).unwrap();
        assert_eq!(
            ready,
            scan.events.index.get().is_some() && scan.events.tags.get().is_some()
        );
        if ready {
            break;
        }
    }
    assert!(!scan.finished(start, None).unwrap());
    let registered = app.library_service.roots().unwrap();
    assert_eq!(registered, [scan.root.unwrap().canonicalize().unwrap()]);
    assert_eq!(std::fs::read_dir(input.path()).unwrap().count(), 1);
    assert!(app.shutdown(Duration::from_secs(3)));
}
