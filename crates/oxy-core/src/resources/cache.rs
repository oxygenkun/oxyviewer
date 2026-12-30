use crate::jobs::ForegroundGate;
use crate::resources::types::{CacheSettings, CacheSettingsUpdate};
use crate::runtime::CoreRuntime;
use oxy_media::{MediaCache, MediaError};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

pub const DEFAULT_MAX_SIZE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
pub const MIN_MAX_SIZE_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_MAX_SIZE_BYTES: u64 = 500 * 1024 * 1024 * 1024;
const CUSTOM_CACHE_FOLDER: &str = "OxyViewer Cache";
const PRUNE_IDLE: u8 = 0;
const PRUNE_RUNNING: u8 = 1;
const PRUNE_PENDING: u8 = 2;
const PRUNE_INTERVAL: Duration = Duration::from_secs(5);
const PRUNE_BATCH: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedCacheConfig {
    #[serde(default)]
    custom_parent: Option<PathBuf>,
    #[serde(default = "default_max_size_bytes")]
    max_size_bytes: u64,
}

fn default_max_size_bytes() -> u64 {
    DEFAULT_MAX_SIZE_BYTES
}

pub struct CacheManager {
    runtime: CoreRuntime,
    foreground: Arc<ForegroundGate>,
    default_preview_dir: PathBuf,
    config_path: PathBuf,
    config: RwLock<PersistedCacheConfig>,
    prune_state: AtomicU8,
}

impl CacheManager {
    pub fn load(
        runtime: CoreRuntime,
        default_preview_dir: PathBuf,
        config_path: PathBuf,
    ) -> Result<Self, String> {
        Self::load_with_foreground(runtime, default_preview_dir, config_path, Arc::default())
    }

    pub(crate) fn load_with_foreground(
        runtime: CoreRuntime,
        default_preview_dir: PathBuf,
        config_path: PathBuf,
        foreground: Arc<ForegroundGate>,
    ) -> Result<Self, String> {
        let mut config = fs::read(&config_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<PersistedCacheConfig>(&bytes).ok())
            .filter(|config| valid_limit(config.max_size_bytes))
            .unwrap_or(PersistedCacheConfig {
                custom_parent: None,
                max_size_bytes: DEFAULT_MAX_SIZE_BYTES,
            });
        // A removable or disconnected custom volume must never prevent the
        // photo browser from opening. Fall back for this run; the user can
        // select the location again when it becomes available.
        if config
            .custom_parent
            .as_ref()
            .is_some_and(|parent| !parent.is_dir())
        {
            config.custom_parent = None;
        }
        let preview_dir =
            resolve_preview_dir(&default_preview_dir, config.custom_parent.as_deref());
        fs::create_dir_all(&preview_dir).map_err(|error| error.to_string())?;
        oxy_media::DiskMediaCache::new(&preview_dir, 256).map_err(|error| error.to_string())?;
        let manager = Self {
            runtime,
            foreground,
            default_preview_dir,
            config_path,
            config: RwLock::new(config),
            prune_state: AtomicU8::new(PRUNE_IDLE),
        };
        Ok(manager)
    }

    pub fn preview_dir(&self) -> PathBuf {
        let config = self
            .config
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        resolve_preview_dir(&self.default_preview_dir, config.custom_parent.as_deref())
    }

    pub fn max_size_bytes(&self) -> u64 {
        self.config
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .max_size_bytes
    }

    pub fn settings(&self) -> Result<CacheSettings, String> {
        let config = self
            .config
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let location =
            resolve_preview_dir(&self.default_preview_dir, config.custom_parent.as_deref());
        let usage = oxy_media::DiskMediaCache::new(&location, 256)
            .and_then(|cache| cache.usage())
            .map_err(|error| error.to_string())?;
        Ok(CacheSettings {
            location,
            default_location: self.default_preview_dir.clone(),
            custom_parent: config.custom_parent.clone(),
            is_custom_location: config.custom_parent.is_some(),
            max_size_bytes: config.max_size_bytes,
            used_size_bytes: usage.size_bytes,
        })
    }

    pub fn update(&self, update: CacheSettingsUpdate) -> Result<CacheSettings, String> {
        if !valid_limit(update.max_size_bytes) {
            return Err("cache size must be between 1 GB and 500 GB".into());
        }
        let custom_parent = update
            .custom_parent
            .map(|parent| {
                if !parent.is_dir() {
                    return Err("selected cache parent is not a directory".to_owned());
                }
                parent.canonicalize().map_err(|error| error.to_string())
            })
            .transpose()?;
        let next = PersistedCacheConfig {
            custom_parent,
            max_size_bytes: update.max_size_bytes,
        };
        let preview_dir =
            resolve_preview_dir(&self.default_preview_dir, next.custom_parent.as_deref());
        fs::create_dir_all(&preview_dir).map_err(|error| error.to_string())?;
        self.persist(&next)?;
        *self
            .config
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = next;
        oxy_media::DiskMediaCache::new(&preview_dir, 256)
            .map_err(|error| error.to_string())?
            .prune(update.max_size_bytes)
            .map_err(|error| error.to_string())?;
        self.settings()
    }

    pub fn clear(&self) -> Result<CacheSettings, String> {
        let preview_dir = self.preview_dir();
        oxy_media::DiskMediaCache::new(&preview_dir, 256)
            .and_then(|cache| cache.clear())
            .map_err(|error| error.to_string())?;
        self.settings()
    }

    /// Coalesces publication bursts into one maintenance worker. Maintenance
    /// is never part of a thumbnail reply or run once per cache hit.
    pub fn schedule_prune(self: &Arc<Self>, protected_path: Option<PathBuf>) {
        if self.runtime.is_stopping() || !self.try_start_prune() {
            return;
        }
        let cache = Arc::clone(self);
        let result = self
            .runtime
            .spawn_named("oxy-cache-maintenance".into(), move || {
                loop {
                    if cache.runtime.wait_for_stop(PRUNE_INTERVAL)
                        || !cache.admit_prune(PRUNE_INTERVAL)
                    {
                        cache.prune_state.store(PRUNE_IDLE, Ordering::Release);
                        return;
                    }
                    match cache.prune_after_write(protected_path.as_deref()) {
                        Ok(()) | Err(MediaError::Cancelled) => {}
                        Err(error) => eprintln!("preview cache pruning failed: {error}"),
                    }
                    if !cache.finish_prune() {
                        break;
                    }
                }
            });
        if result.is_err() {
            self.prune_state.store(PRUNE_IDLE, Ordering::Release);
        }
    }

    // Wait only before opening the cache or starting a deletion batch. Never
    // hold media locks or restart an enumeration on foreground activity.
    fn admit_prune(&self, budget: Duration) -> bool {
        self.foreground
            .admit_background(budget, &|| self.runtime.is_stopping())
    }

    fn prune_batch_admission(&self) -> impl Fn(usize) -> bool + '_ {
        // Opening and enumerating the cache can outlast the idle period.
        // Continuous pressure already consumed the worker's startup budget.
        let busy_at_open = self.foreground.is_busy();
        move |checked| {
            let recheck = if checked == 0 {
                !busy_at_open && self.foreground.is_busy()
            } else {
                checked.is_multiple_of(PRUNE_BATCH)
            };
            !recheck || self.admit_prune(ForegroundGate::QUIET_PERIOD)
        }
    }

    fn try_start_prune(&self) -> bool {
        loop {
            match self.prune_state.load(Ordering::Acquire) {
                PRUNE_IDLE => {
                    if self
                        .prune_state
                        .compare_exchange(
                            PRUNE_IDLE,
                            PRUNE_RUNNING,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return true;
                    }
                }
                PRUNE_RUNNING => {
                    if self
                        .prune_state
                        .compare_exchange(
                            PRUNE_RUNNING,
                            PRUNE_PENDING,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return false;
                    }
                }
                PRUNE_PENDING => return false,
                _ => unreachable!("invalid prune state"),
            }
        }
    }

    /// Completes one prune pass. Returns true while this worker owns a latched
    /// follow-up pass requested by a publication that overlapped the first.
    fn finish_prune(&self) -> bool {
        loop {
            match self.prune_state.load(Ordering::Acquire) {
                PRUNE_PENDING => {
                    if self
                        .prune_state
                        .compare_exchange(
                            PRUNE_PENDING,
                            PRUNE_RUNNING,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return true;
                    }
                }
                PRUNE_RUNNING => {
                    if self
                        .prune_state
                        .compare_exchange(
                            PRUNE_RUNNING,
                            PRUNE_IDLE,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return false;
                    }
                }
                PRUNE_IDLE => return false,
                _ => unreachable!("invalid prune state"),
            }
        }
    }

    fn prune_after_write(&self, protected_path: Option<&Path>) -> Result<(), MediaError> {
        let admit = self.prune_batch_admission();
        let cache_dir = self.preview_dir();
        // An in-flight decode may have completed in the previous location.
        // Leave that old artifact alone; the selected location is authoritative
        // for all subsequent requests.
        let cache = oxy_media::DiskMediaCache::new(&cache_dir, 256)?;
        let protected_path = protected_path.filter(|path| path.starts_with(cache.root()));
        cache.prune_background(
            self.max_size_bytes(),
            protected_path,
            &|| self.runtime.is_stopping(),
            admit,
        )
    }

    fn persist(&self, config: &PersistedCacheConfig) -> Result<(), String> {
        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?;
        fs::write(&self.config_path, bytes).map_err(|error| error.to_string())
    }
}

fn resolve_preview_dir(default: &Path, custom_parent: Option<&Path>) -> PathBuf {
    custom_parent.map_or_else(
        || default.to_owned(),
        |parent| {
            parent
                .join(CUSTOM_CACHE_FOLDER)
                .join(crate::settings::DATA_NAMESPACE)
                .join("previews")
        },
    )
}

fn valid_limit(value: u64) -> bool {
    (MIN_MAX_SIZE_BYTES..=MAX_MAX_SIZE_BYTES).contains(&value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, Barrier, mpsc},
        thread,
        time::Instant,
    };

    #[test]
    fn custom_cache_is_always_scoped_to_an_app_owned_child() {
        let parent = tempfile::tempdir().unwrap();
        let default = parent.path().join("default/previews");
        let manager = CacheManager::load(
            CoreRuntime::default(),
            default,
            parent.path().join("settings.json"),
        )
        .unwrap();

        let settings = manager
            .update(CacheSettingsUpdate {
                custom_parent: Some(parent.path().to_owned()),
                max_size_bytes: DEFAULT_MAX_SIZE_BYTES,
            })
            .unwrap();

        assert_eq!(
            settings.location,
            parent
                .path()
                .canonicalize()
                .unwrap()
                .join(CUSTOM_CACHE_FOLDER)
                .join(crate::settings::DATA_NAMESPACE)
                .join("previews")
        );
        assert!(settings.is_custom_location);
    }

    #[test]
    fn prune_admission_yields_until_release_or_stop_and_bounds_continuous_pressure() {
        let parent = tempfile::tempdir().unwrap();
        let runtime = CoreRuntime::default();
        let foreground = Arc::new(ForegroundGate::default());
        let manager = CacheManager::load_with_foreground(
            runtime.clone(),
            parent.path().join("previews"),
            parent.path().join("settings.json"),
            Arc::clone(&foreground),
        )
        .unwrap();

        thread::scope(|scope| {
            let wait = |budget| {
                let (tx, rx) = mpsc::channel();
                let cache = &manager;
                scope.spawn(move || tx.send(cache.admit_prune(budget)).unwrap());
                rx
            };
            let timeout = Duration::from_secs(1);
            let reading = foreground.enter_continuation();
            let first = wait(PRUNE_INTERVAL);
            assert_eq!(
                first.recv_timeout(Duration::from_millis(20)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            drop(reading);
            assert!(first.recv_timeout(timeout).unwrap());

            let _held = foreground.enter_continuation();
            let budget = Duration::from_millis(30);
            let start = Instant::now();
            assert!(wait(budget).recv_timeout(timeout).unwrap());
            assert!(start.elapsed() >= budget);

            let stopping = wait(PRUNE_INTERVAL);
            runtime.stop();
            assert!(!stopping.recv_timeout(timeout).unwrap());
        });
    }

    #[test]
    fn background_prune_rechecks_new_foreground_reads_before_first_deletion() {
        let parent = tempfile::tempdir().unwrap();
        let manager = CacheManager::load(
            CoreRuntime::default(),
            parent.path().join("previews"),
            parent.path().join("settings.json"),
        )
        .unwrap();
        let cache = oxy_media::DiskMediaCache::new(manager.preview_dir(), 8).unwrap();
        let staging = cache.root().join(".backend-tmp");
        fs::create_dir_all(&staging).unwrap();
        let candidate = staging.join("candidate");
        fs::write(&candidate, b"staged").unwrap();

        let admit = manager.prune_batch_admission();
        let result = cache.prune_background(0, None, &|| false, |checked| {
            assert_eq!(checked, 0);
            let _reading = manager.foreground.enter_continuation();
            // Only a fresh admission sees this stop. Keep the runtime live
            // so cancellation cannot mask a skipped first checkpoint.
            manager.foreground.stop();
            admit(checked)
        });
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert!(candidate.exists());
    }

    #[test]
    fn background_prune_yields_between_batches_and_progresses_under_continuous_reads() {
        let parent = tempfile::tempdir().unwrap();
        let manager = CacheManager::load(
            CoreRuntime::default(),
            parent.path().join("previews"),
            parent.path().join("settings.json"),
        )
        .unwrap();
        // Exceed a test-only limit without allocating a production-sized cache.
        manager.config.write().unwrap().max_size_bytes = 0;
        let cache = oxy_media::DiskMediaCache::new(manager.preview_dir(), 8).unwrap();
        let staging = cache.root().join(".backend-tmp");
        fs::create_dir_all(&staging).unwrap();
        let populate = || {
            for i in 0..=PRUNE_BATCH {
                fs::write(staging.join(i.to_string()), b"staged").unwrap();
            }
        };
        populate();
        thread::scope(|scope| {
            let _reading = manager.foreground.enter_continuation();
            let (tx, rx) = mpsc::channel();
            let start = Instant::now();
            let worker = &manager;
            scope.spawn(move || {
                let _ = tx.send(worker.prune_after_write(None));
            });
            rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
            assert!(start.elapsed() >= ForegroundGate::QUIET_PERIOD);
            assert_eq!(cache.usage().unwrap().artifact_count, 0);
        });

        // Simulate a stop after admission of the first batch.
        populate();
        manager.foreground.stop();
        assert!(matches!(
            manager.prune_after_write(None),
            Err(MediaError::Cancelled)
        ));
        assert_eq!(cache.usage().unwrap().artifact_count, 1);
    }

    #[test]
    fn background_prune_observes_runtime_stop() {
        let parent = tempfile::tempdir().unwrap();
        let runtime = CoreRuntime::default();
        let manager = CacheManager::load(
            runtime.clone(),
            parent.path().join("previews"),
            parent.path().join("settings.json"),
        )
        .unwrap();
        runtime.stop();
        assert!(matches!(
            manager.prune_after_write(None),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    fn completion_prune_latches_an_overlapping_follow_up() {
        let parent = tempfile::tempdir().unwrap();
        let manager = CacheManager::load(
            CoreRuntime::default(),
            parent.path().join("default/previews"),
            parent.path().join("settings.json"),
        )
        .unwrap();

        assert!(manager.try_start_prune());
        assert!(!manager.try_start_prune());
        assert!(manager.finish_prune());
        assert!(!manager.finish_prune());
        assert!(manager.try_start_prune());
        assert!(!manager.finish_prune());
    }

    #[test]
    fn completion_prune_preserves_a_barrier_overlapped_trigger() {
        let parent = tempfile::tempdir().unwrap();
        let manager = Arc::new(
            CacheManager::load(
                CoreRuntime::default(),
                parent.path().join("default/previews"),
                parent.path().join("settings.json"),
            )
            .unwrap(),
        );
        assert!(manager.try_start_prune());
        let barrier = Arc::new(Barrier::new(2));
        let requester = {
            let manager = Arc::clone(&manager);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                assert!(!manager.try_start_prune());
            })
        };
        barrier.wait();
        requester.join().unwrap();
        assert!(manager.finish_prune());
        assert!(!manager.finish_prune());
    }

    #[test]
    fn invalid_capacity_is_rejected() {
        let parent = tempfile::tempdir().unwrap();
        let manager = CacheManager::load(
            CoreRuntime::default(),
            parent.path().join("default/previews"),
            parent.path().join("settings.json"),
        )
        .unwrap();

        assert!(
            manager
                .update(CacheSettingsUpdate {
                    custom_parent: None,
                    max_size_bytes: MIN_MAX_SIZE_BYTES - 1,
                })
                .is_err()
        );
    }
}
