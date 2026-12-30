//! Batch edits go through core. Keep the target fixed even if selection moves.
use crate::{
    Viewer,
    shell::drag::IndexOutcome,
    workspace::{Filters, Marks, Session},
};
use gpui::{Context, PromptLevel, Window};
use oxy_core::{
    OxyApp,
    contracts::{
        CustomTag, EditableMetadata, MetadataPatch, MetadataProjection, MetadataRequestPriority,
        PickLabel, ResourceLoadStatus, TagPresence,
    },
    events::EditReceipt,
    metadata::{EditRefreshWindow, MetadataService, SummaryWake},
    tags::{AssetTagSummary, TagSummaries, TagVocabulary},
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, btree_map::Entry},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

// At capacity fall back to refreshing the entire active view.
const SCAN_DIRECTORY_LIMIT: usize = 64;
// Keep bulk edits from running an entire folder's worth of UI work
// before the selected photo or a ready tile gets another turn.
const MARK_BATCH: usize = 256;

// Limit each lane independently. Charge the stored pair and the owned
// buffers, excluding allocator and tree overhead. One path must always fit.
const MARK_BATCH_BYTES: usize = 128 * 1024;

pub(crate) fn edit_refresh_window(core: &OxyApp) -> EditRefreshWindow {
    EditRefreshWindow::with_byte_limit(&core.runtime, 2 * MARK_BATCH, 2 * MARK_BATCH_BYTES)
}

struct MarkUpdate {
    state_revision: u64,
    failed: bool,
    rating: Option<u8>,
    pick_label: Option<PickLabel>,
    color_label: Option<String>,
}

impl MarkUpdate {
    // Keep the full projection on the selected stream. Loading has no
    // marks to apply on either the summary or the ordinary event path.
    fn from_projection(value: MetadataProjection) -> Option<(PathBuf, Self)> {
        let failed = match value.status {
            ResourceLoadStatus::Loading => return None,
            ResourceLoadStatus::Ready => false,
            ResourceLoadStatus::Error => true,
        };
        Some((
            value.path,
            Self {
                state_revision: value.state_revision,
                failed,
                rating: value.rating,
                pick_label: value.pick_label,
                color_label: if failed { None } else { value.color_label },
            },
        ))
    }

    fn apply(self, marks: &mut Marks) -> bool {
        !self.failed
            && marks.apply_ready(
                self.state_revision,
                self.rating,
                self.pick_label,
                self.color_label.map(Cow::Owned),
            )
    }
}

fn color_bytes((mark, _): &(MarkUpdate, EditReceipt)) -> usize {
    mark.color_label.as_ref().map_or(0, String::capacity)
}

struct MarkBatch<T> {
    // Keep the unserved part of a burst ahead of new paths. Replacements
    // retain their existing position, even when the path sorts last.
    waiting: BTreeMap<PathBuf, T>,
    entries: BTreeMap<PathBuf, T>,
    bytes: usize,
}

impl<T> Default for MarkBatch<T> {
    fn default() -> Self {
        Self {
            waiting: BTreeMap::new(),
            entries: BTreeMap::new(),
            bytes: 0,
        }
    }
}

impl<T> MarkBatch<T> {
    fn turns(&self) -> usize {
        let count = self.waiting.len() + self.entries.len();
        count
            .div_ceil(MARK_BATCH)
            .max(self.bytes.div_ceil(MARK_BATCH_BYTES))
            .min(count)
    }

    fn get(&self, path: &Path) -> Option<&T> {
        self.waiting.get(path).or_else(|| self.entries.get(path))
    }

    fn insert(&mut self, path: PathBuf, value: T, extra: fn(&T) -> usize) {
        // Replacing an entry retains the original key and its allocation.
        let entries = if self.waiting.contains_key(&path) {
            &mut self.waiting
        } else {
            &mut self.entries
        };
        match entries.entry(path) {
            Entry::Vacant(entry) => {
                self.bytes += size_of::<(PathBuf, T)>() + entry.key().capacity() + extra(&value);
                entry.insert(value);
            }
            Entry::Occupied(mut entry) => {
                self.bytes -= extra(entry.get());
                self.bytes += extra(&value);
                entry.insert(value);
            }
        }
    }

    fn defer(&mut self, selected: Option<&Path>, extra: fn(&T) -> usize) -> Self {
        if self.turns() <= 1 {
            self.entries.append(&mut self.waiting);
            return Self::default();
        }

        let mut rest = std::mem::take(self);
        if let Some((path, value)) = selected.and_then(|p| {
            rest.waiting
                .remove_entry(p)
                .or_else(|| rest.entries.remove_entry(p))
        }) {
            self.insert(path, value, extra);
        }

        // Split at most one prefix from each group. Never rebuild the
        // whole backlog or move a receipt into both groups.
        let mut count = self.entries.len();
        for paths in [&mut rest.waiting, &mut rest.entries] {
            let next = paths.iter().find_map(|(key, value)| {
                let cost = size_of::<(PathBuf, T)>() + key.capacity() + extra(value);
                if count == MARK_BATCH || (count != 0 && self.bytes + cost > MARK_BATCH_BYTES) {
                    return Some(key.clone());
                }
                count += 1;
                self.bytes += cost;
                None
            });
            let tail = next.map_or_else(BTreeMap::new, |key| paths.split_off(&key));
            self.entries.append(paths);
            *paths = tail;
            if !paths.is_empty() {
                break;
            }
        }
        if rest.waiting.is_empty() {
            std::mem::swap(&mut rest.waiting, &mut rest.entries);
        }
        rest.bytes -= self.bytes;
        rest
    }
}

struct SummaryRead {
    tags: Result<TagSummaries, String>,
    failure: Option<String>,
    failed: BTreeSet<usize>,
    projections: Vec<(PathBuf, MarkUpdate)>,
    deferred: Option<usize>,
    wait: Option<WarmWait>,
}

struct WarmWait {
    interest: SummaryWake,
    ready: async_channel::Receiver<()>,
}

impl WarmWait {
    fn subscribe(service: &MetadataService) -> Option<Self> {
        let (wake, ready) = async_channel::bounded(1);
        let interest = service.defer_warming(move || {
            let _ = wake.try_send(());
        })?;
        Some(Self { interest, ready })
    }

    async fn resume(self) {
        let _ = self.ready.recv().await;
        drop(self.interest);
    }
}

#[derive(Default)]
struct Changes {
    // Non-mark events must wake even when ordinary paths wait for a frame.
    // Tag batches request a redraw on take. Projections can prove at merge
    // time that nothing visible changed.
    redraw: bool,
    // While ordinary changes wait for a frame, a change to this photo
    // still wakes the receiver immediately.
    wake_selection: Option<PathBuf>,
    // Turns left in the burst that deferred a warm pass. Zero admits one
    // batch even if more changes have arrived in the meantime.
    resume_summaries_after: Option<usize>,
    trees: HashMap<String, oxy_core::contracts::DirectoryTreeSnapshot>,
    tree_failures: BTreeSet<(String, PathBuf)>,
    updated: BTreeSet<(String, PathBuf, u64)>,
    indexed: bool,
    completed: HashMap<PathBuf, IndexOutcome>,
    tag_status: Option<oxy_core::contracts::TagSyncStatus>,
    scanned: BTreeSet<PathBuf>,
    sync: Option<oxy_core::contracts::EmbeddedSyncProgress>,
    projections: MarkBatch<(MarkUpdate, EditReceipt)>,
    tags: MarkBatch<EditReceipt>,
}

impl Changes {
    fn includes(&self, path: &Path) -> bool {
        self.projections.get(path).is_some() || self.tags.get(path).is_some()
    }

    fn mark_batches(&self) -> usize {
        self.projections.turns().max(self.tags.turns())
    }
}

#[derive(Clone)]
pub struct Inbox {
    pending: Arc<Mutex<Option<Changes>>>,
    wake: async_channel::Sender<()>,
}
impl Inbox {
    pub fn new(wake: async_channel::Sender<()>) -> Self {
        Self {
            pending: Default::default(),
            wake,
        }
    }
    fn accumulate(&self, update: impl FnOnce(&mut Changes)) {
        let mut pending = self.pending.lock().unwrap();
        let first = pending.is_none();
        let changes = pending.get_or_insert_default();
        update(changes);
        // A nonempty inbox already has a wake, a consumer or a scheduled
        // resume. Do not wake for every path in the same ordinary burst.
        let notify = first
            || changes.redraw
            || changes
                .wake_selection
                .as_deref()
                .is_some_and(|p| changes.includes(p));
        drop(pending);
        if notify {
            let _ = self.wake.try_send(());
        }
    }
    fn defer_marks(&self, selected: Option<&Path>) -> bool {
        let mut pending = self.pending.lock().unwrap();
        let Some(changes) = pending.as_mut() else {
            return false;
        };
        if changes.redraw || selected.is_some_and(|p| changes.includes(p)) {
            return false;
        }
        changes.wake_selection = selected.map(Path::to_owned);
        true
    }
    fn enqueue(&self, update: impl FnOnce(&mut Changes)) {
        self.accumulate(|changes| {
            changes.redraw = true;
            update(changes);
        });
    }
    // A cache hit can publish another projection. Postpone the idle pass
    // while consuming a burst, without waiting on the shared event thread.
    fn defer_summaries(&self) -> bool {
        let Ok(mut pending) = self.pending.try_lock() else {
            return false;
        };
        let Some(changes) = pending.as_mut() else {
            return false;
        };
        let batches = changes.mark_batches();
        if batches <= 1 || changes.resume_summaries_after == Some(0) {
            changes.resume_summaries_after = None;
            return false;
        }
        changes.resume_summaries_after.get_or_insert(batches - 1);
        true
    }
    fn take(&self, selected: Option<&Path>) -> Option<Changes> {
        let mut pending = self.pending.lock().unwrap();
        let mut batch = pending.take()?;
        // Leave unsent paths in the same inbox so newer revisions can
        // replace them. Progress and configuration always go in this turn.
        let mut rest = Changes {
            projections: batch.projections.defer(selected, color_bytes),
            tags: batch.tags.defer(selected, |_| 0),
            ..Default::default()
        };
        batch.redraw |= batch.tags.turns() > 0;
        if rest.mark_batches() == 0 {
            // A shorter replacement may have removed the remaining byte debt.
            batch.redraw |= batch.resume_summaries_after.is_some_and(|turns| turns > 0);
            return Some(batch);
        }
        // Even identical marks must wake a deferred cursor. Later arrivals
        // cannot extend the wait or consume the next admission.
        if let Some(turns) = batch.resume_summaries_after {
            let remaining = if rest.mark_batches() <= 1 {
                0
            } else {
                turns.saturating_sub(1)
            };
            rest.resume_summaries_after = Some(remaining);
            batch.redraw |= turns > 0 && remaining == 0;
        }
        *pending = Some(rest);
        drop(pending);
        let _ = self.wake.try_send(());
        Some(batch)
    }
    pub fn progress(&self) {
        // Input configuration changes require a refresh even without a payload.
        self.enqueue(|_| {});
    }
    pub fn scan_progress(&self) {
        // Both scan panels read the latest counters from Core when drawn.
        // A wake alone leaves any queued edits or configuration changes intact.
        let _ = self.wake.try_send(());
    }
    pub fn tag_status(&self, value: oxy_core::contracts::TagSyncStatus) {
        self.enqueue(|changes| changes.tag_status = Some(value));
    }
    pub fn directory_updated(&self, session: String, directory: PathBuf, revision: u64) {
        self.enqueue(|changes| {
            changes.updated.insert((session, directory, revision));
        });
    }
    pub fn tree_failed(&self, session: String, directory: PathBuf) {
        self.enqueue(|changes| {
            changes.tree_failures.insert((session, directory));
        });
    }
    pub fn tree(&self, tree: oxy_core::contracts::DirectoryTreeSnapshot) {
        self.enqueue(|changes| {
            if changes
                .trees
                .get(&tree.session_id)
                .is_none_or(|old| old.revision < tree.revision)
            {
                changes.trees.insert(tree.session_id.clone(), tree);
            }
        });
    }
    pub fn indexed(&self, completed: Option<(PathBuf, IndexOutcome)>) {
        self.enqueue(|changes| {
            changes.indexed = true;
            if let Some((path, outcome)) = completed {
                changes.completed.insert(path, outcome);
            }
        });
    }
    pub fn scanned(&self, directory: PathBuf) {
        self.enqueue(|changes| {
            if changes.scanned.len() < SCAN_DIRECTORY_LIMIT {
                changes.scanned.insert(directory);
            }
        });
    }
    pub fn sync(&self, value: oxy_core::contracts::EmbeddedSyncProgress) {
        self.enqueue(|changes| changes.sync = Some(value));
    }
    pub fn projection(&self, value: MetadataProjection, receipt: EditReceipt) {
        let Some((path, update)) = MarkUpdate::from_projection(value) else {
            return;
        };
        self.accumulate(|changes| {
            if changes
                .projections
                .get(&path)
                .is_none_or(|(old, _)| old.state_revision < update.state_revision)
            {
                changes
                    .projections
                    .insert(path, (update, receipt), color_bytes);
            }
        });
    }

    pub fn tags_changed(&self, path: PathBuf, receipt: EditReceipt) {
        self.accumulate(|changes| changes.tags.insert(path, receipt, |_| 0));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TagOrder {
    Recent,
    MostUsed,
    #[default]
    Tree,
}

// Only the offscreen scan compares UI delivery with Core progress.
#[cfg(feature = "quality-check")]
#[derive(Clone, Copy, Default)]
pub(crate) struct ScanDelivery {
    pub selected: usize,
    pub batches: usize,
    pub marks: usize,
    pub tags: usize,
}

#[derive(Default)]
struct MarkBudget {
    interval: Duration,
    spent: Duration,
    batches: usize,
    resume: Option<gpui::Task<()>>,
}

impl MarkBudget {
    fn exhausted(&self) -> bool {
        // The count also bounds short receives while another thread is
        // still filling the inbox. One batch may exceed the time budget.
        !self.interval.is_zero() && (self.batches >= 4 || self.spent >= self.interval / 10)
    }
}

#[derive(Default)]
pub struct Management {
    mark_budget: MarkBudget,
    #[cfg(feature = "quality-check")]
    pub(crate) scan_delivery: Option<ScanDelivery>,
    pub sync: Option<oxy_core::contracts::TagSyncStatus>,
    pub search: crate::browsing::search::Search,
    pub tags: Arc<TagVocabulary>,
    parents_synced: bool,
    tag_revision: usize,
    pub(crate) picker: Option<super::tags::Picker>,
    pub(super) tag_query: String,
    pub(crate) tag_hint: Option<(String, gpui::Task<()>)>,
    pub fields_open: bool,
    pub(super) tags_loaded: bool,
    refresh_vocabulary: bool,
    pub tag_error: Option<String>,
    pub last_tag: Option<i64>,
    pub dirty: BTreeSet<usize>,
    pub failed: BTreeSet<usize>,
    retry: BTreeSet<usize>,
    pub draft: Option<(Field, String)>,
    pub saving: bool,
    quiet_tag_write: bool,
    pub notice: Option<String>,
    pub reading: bool,
    pub cursor: usize,
    // Visible indices already admitted ahead of the sequential warm pass.
    ahead: BTreeSet<usize>,
    summary_task: Option<gpui::Task<()>>,
    warm_wait: Option<gpui::Task<()>>,
    pub(crate) slow_details: bool,
    pub(crate) details_task: Option<gpui::Task<()>>,
}
impl Management {
    const SUMMARY_BATCH: usize = MetadataService::SUMMARY_BATCH;
    const TAG_BATCH: usize = 64;

    // Offscreen thumbnail completions do not trigger a paint. Once there
    // is a batch (or the end of a page), resume the idle summary cursor.
    pub(crate) fn summaries_due(&self, retained: usize, prefix: usize) -> bool {
        !self.reading
            && self.cursor < prefix
            && retained >= (self.cursor + Self::SUMMARY_BATCH).min(prefix)
    }

    pub(crate) fn set_tags(&mut self, tags: Vec<CustomTag>) {
        self.tags = Arc::new(tags.into());
        self.parents_synced = false;
    }

    pub(crate) fn tag(&self, id: i64) -> Option<&CustomTag> {
        self.tags.by_id(id)
    }

    // A new folder can reuse the same vocabulary but has a fresh parent map.
    // Saved searches can also restore obsolete IDs between identical batches.
    fn apply_vocabulary(&mut self, session: &mut Session, tags: Arc<TagVocabulary>) -> bool {
        let changed = !Arc::ptr_eq(&self.tags, &tags) && self.tags[..] != tags[..];
        self.tags = tags;
        self.tags_loaded = true;
        self.tag_error = None;
        let mut refilter = false;
        if changed || !self.parents_synced {
            let parents = self
                .tags
                .iter()
                .filter_map(|t| Some((t.id, t.parent_id?)))
                .collect();
            if session.parents != parents {
                session.parents = parents;
                refilter = !session.filters.tags.is_empty();
            }
            self.parents_synced = true;
        }
        let previous = session.filters.tags.len();
        session
            .filters
            .tags
            .retain(|id| self.tags.by_id(*id).is_some());
        if session.filters.tags.len() != previous {
            if session.filters.tags.is_empty() {
                session.filters.any = false;
            }
            refilter = true;
        }
        if refilter {
            session.filter(session.query.clone());
        }
        changed
    }

    pub(super) fn show_saving(&self) -> bool {
        self.saving && !self.quiet_tag_write
    }

    fn committed_tag(
        &mut self,
        session: &mut Session,
        mut edited: Vec<usize>,
        id: i64,
        adding: bool,
    ) {
        self.last_tag = Some(id);
        edited.retain(|&i| {
            // Removal can leave a person contribution. Reconcile it from Core.
            self.dirty.insert(i);
            if !adding || session.marks[i].tags.contains(&id) {
                return false;
            }
            session.marks[i].tags.push(id);
            true
        });
        session.refresh_matches(edited);
    }

    // Apply both parts before filtering so that a photo can change its rating
    // and tags in the same reply without briefly entering the visible list.
    fn apply_summary_rows(
        &mut self,
        session: &mut Session,
        batch: BTreeSet<usize>,
        tag_revision: usize,
        projections: Vec<(PathBuf, MarkUpdate)>,
        rows: Vec<AssetTagSummary>,
    ) -> bool {
        let mut updated = Vec::new();
        for (path, projection) in projections {
            let Some(i) = session.index(&path) else {
                continue;
            };
            let marks = &mut session.marks[i];
            if projection.failed && projection.state_revision >= marks.revision {
                self.failed.insert(i);
            } else if projection.apply(marks) {
                updated.push(i);
            }
        }
        // Metadata has its own revisions. Only the tags and vocabulary are stale.
        if tag_revision != self.tag_revision {
            session.refresh_matches(updated);
            self.dirty.extend(batch);
            return false;
        }
        for row in rows {
            let Some(i) = session.index(&row.path) else {
                continue;
            };
            let marks = &mut session.marks[i];
            let has_embedded = row
                .embedded_version
                .is_some_and(|version| marks.file.is_none_or(|f| (f.bytes, f.modified) == version));
            let previous = marks.embedded_tags.replace(has_embedded);
            if row.ids != marks.tags
                || (session.filters.tag_presence != TagPresence::All
                    && previous != Some(has_embedded))
            {
                marks.tags = row.ids;
                updated.push(i);
            }
        }
        session.refresh_matches(updated);
        true
    }

    fn warm_range(&self, limit: usize) -> std::ops::Range<usize> {
        self.cursor..(self.cursor + Self::SUMMARY_BATCH).min(limit)
    }

    fn summary_batch(
        &mut self,
        visible: &[usize],
        limit: usize,
        filtering: bool,
    ) -> (BTreeSet<usize>, MetadataRequestPriority) {
        let mut requests = BTreeSet::new();
        for &i in visible {
            let first_request = i >= self.cursor && self.ahead.insert(i);
            if first_request || self.retry.contains(&i) {
                requests.insert(i);
                if requests.len() == Self::SUMMARY_BATCH {
                    break;
                }
            }
        }
        let priority = if !requests.is_empty() {
            MetadataRequestPriority::Visible
        } else if filtering {
            MetadataRequestPriority::Filter
        } else {
            MetadataRequestPriority::Background
        };
        // Keep visible work in its own batch. Limit gap traversal even if the
        // viewport has jumped far ahead and visited many disjoint ranges.
        if requests.is_empty() {
            for i in self.warm_range(limit) {
                if !self.ahead.remove(&i) {
                    requests.insert(i);
                }
                self.cursor += 1;
            }
        }
        (requests, priority)
    }

    // Only an ordinary sequential pass can return an unsubmitted suffix.
    // Restore gaps (visible work, retired photos or videos) already skipped
    // by summary_batch. A scan may have reset the cursor during the read.
    fn defer_warm_tail(&mut self, batch: &mut BTreeSet<usize>, first: usize) {
        let deferred = batch.split_off(&first);
        if first < self.cursor {
            self.ahead
                .extend((first..self.cursor).filter(|i| !deferred.contains(i)));
            self.cursor = first;
        }
    }

    // Every metadata read also returns tags. Fill the remaining places
    // with retries and tag-only reads under one limit.
    fn tag_batch(
        &mut self,
        requests: &mut BTreeSet<usize>,
        selected: Option<usize>,
    ) -> BTreeSet<usize> {
        let mut indices = requests.clone();
        // The selected photo may need tags alone or both kinds of read.
        // Reserve its place before older retries fill the batch.
        if indices.len() < Self::TAG_BATCH
            && let Some(i) = selected
            && self.dirty.remove(&i)
        {
            indices.insert(i);
        }
        if !self.retry.is_empty() {
            // Claim any overlap before taking older retries up to the limit.
            // A new failure after dispatch can still queue another retry.
            for i in requests.iter() {
                self.retry.remove(i);
            }
            let mut preferred = selected;
            while indices.len() < Self::TAG_BATCH
                && let Some(i) = preferred
                    .take()
                    .filter(|i| self.retry.remove(i))
                    .or_else(|| self.retry.pop_first())
            {
                // A scan can restart the cursor behind an explicit retry.
                if i >= self.cursor {
                    self.ahead.insert(i);
                }
                requests.insert(i);
                indices.insert(i);
            }
        }
        while indices.len() < Self::TAG_BATCH
            && let Some(i) = self.dirty.pop_first()
        {
            indices.insert(i);
        }
        // A full batch may leave higher indices queued even though the
        // metadata requests (including retries) already read their tags.
        // Claim them before dispatch so a later edit can queue them again.
        if !self.dirty.is_empty() {
            for i in requests.iter() {
                self.dirty.remove(i);
            }
        }
        indices
    }

    fn apply_scans(
        &mut self,
        scanned: &BTreeSet<PathBuf>,
        directory: Option<&Path>,
        selected: Option<usize>,
    ) {
        // Global picker counts may change even when no visible photo did.
        // Reject a batch that already captured the old vocabulary.
        self.tag_revision += 1;
        self.refresh_vocabulary |= self.tags_loaded || self.reading;
        self.tags_loaded = false;
        if scanned.len() == SCAN_DIRECTORY_LIMIT
            || directory.is_none_or(|path| scanned.contains(path))
        {
            self.cursor = 0;
            self.ahead.clear();
            self.dirty.extend(selected);
        }
    }

    pub(crate) fn retry_tags(&mut self) {
        self.tags_loaded = false;
        if self.notice == self.tag_error {
            self.notice = None;
        }
        self.tag_error = None;
    }

    pub fn reset(&mut self) {
        self.parents_synced = false;
        self.cursor = 0;
        self.ahead.clear();
        self.summary_task = None;
        self.warm_wait = None;
        self.details_task = None;
        self.picker = None;
        self.tag_query.clear();
        self.tag_hint = None;
        self.fields_open = false;
        self.dirty.clear();
        self.failed.clear();
        self.retry.clear();
        self.draft = None;
        self.notice = None;
        self.reading = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Title,
    Description,
    Creator,
    Copyright,
}
impl Field {
    pub fn text(self, m: &EditableMetadata) -> &str {
        match self {
            Self::Title => &m.title,
            Self::Description => &m.description,
            Self::Creator => &m.creator,
            Self::Copyright => &m.copyright,
        }
        .as_deref()
        .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Minimum(u8),
    CycleTagPresence,
    Pick(PickLabel),
    Color(&'static str),
    Tag(i64),
    Extension,
    Videos,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Manage {
    ClosePicker,
    ShowPeople,
    CreateTag,
    RenameTag(i64),
    MoveTag(i64),
    SaveTag,
    CancelTag,
    RemoveCurrent(i64),
    ToggleFields,
    Order(TagOrder),
    RetryMetadata,
    Rating(u8),
    Pick(Option<PickLabel>),
    Color(Option<&'static str>),
    Edit(Field),
    Save,
    Cancel,
    Tag(i64, bool),
    Filter(Filter),
    DeleteImpact(i64),
    Up(usize),
    Remove(usize),
}

pub(crate) enum WriteOrigin {
    Direct,
    Editor,
    Removal(usize),
}

pub(crate) enum Write {
    Metadata(MetadataPatch),
    NewTag(Option<i64>, String),
    Rename(i64, Option<i64>, String),
    Delete(CustomTag, oxy_core::contracts::TagDeleteImpact),
    Tag(i64, bool),
    Reorder(Vec<PathBuf>),
    Remove(PathBuf),
}

#[derive(Default)]
struct Applied {
    roots: Option<Vec<PathBuf>>,
    tag: Option<i64>,
}

fn ensure_path(core: &OxyApp, mut parent: Option<i64>, path: &str) -> Result<i64, String> {
    let parts: Vec<_> = path
        .split(['|', '/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() || parts.iter().any(|s| s.chars().any(char::is_control)) {
        return Err("Invalid tag path".into());
    }
    let tags = core.tags.custom_tags().map_err(|e| e.to_string())?;
    for part in parts {
        let key = part.to_lowercase();
        let id = if let Some(found) = tags
            .iter()
            .find(|t| t.parent_id == parent && t.name.to_lowercase() == key)
        {
            found.id
        } else {
            core.tags
                .create_custom_tag(parent, part)
                .map_err(|e| e.to_string())?
                .id
        };
        parent = Some(id);
    }
    parent.ok_or_else(|| "Invalid tag path".into())
}
impl Write {
    #[cfg(test)]
    fn apply(self, core: &OxyApp, paths: Vec<PathBuf>) -> Result<Applied, String> {
        self.apply_in_view(core, paths, edit_refresh_window(core), None)
    }

    fn apply_in_view(
        self,
        core: &OxyApp,
        paths: Vec<PathBuf>,
        refreshes: EditRefreshWindow,
        selected: Option<PathBuf>,
    ) -> Result<Applied, String> {
        if paths
            .iter()
            .any(|p| oxy_media::video::is_video_candidate(p))
        {
            return Err("Videos are read-only. Select photos only to edit.".into());
        }
        let mut applied = Applied::default();
        if paths.is_empty() && matches!(self, Self::Metadata(_) | Self::Tag(..)) {
            return Err("Select a photo".into());
        }
        match self {
            Self::Metadata(patch) => {
                core.metadata_service
                    .patch_in_view(paths, patch, refreshes, selected)?
                    .recv()
                    .map_err(|e| e.to_string())??;
            }
            Self::Rename(id, parent, name) => {
                core.tags
                    .update_custom_tag(id, parent, name.trim())
                    .map_err(|e| e.to_string())?;
                core.tag_sync.schedule();
            }
            Self::Delete(tag, impact) => {
                let current = core.tags.custom_tags().map_err(|e| e.to_string())?;
                if !current.iter().any(|t| t.id == tag.id && t.path == tag.path)
                    || core
                        .tags
                        .custom_tag_delete_impact(tag.id)
                        .map_err(|e| e.to_string())?
                        != impact
                {
                    return Err("Tag changed. Review its contents again.".into());
                }
                core.tags
                    .delete_custom_tag(tag.id)
                    .map_err(|e| e.to_string())?;
                core.tag_sync.schedule();
            }
            Self::NewTag(parent, name) => {
                let id = ensure_path(core, parent, &name)?;
                if !paths.is_empty() {
                    return Self::Tag(id, true).apply_in_view(core, paths, refreshes, selected);
                }
            }
            Self::Tag(id, on) => {
                if !on && paths.len() == 1 {
                    let kinds = core
                        .tags
                        .asset_tag_source_kinds(&paths[0], id)
                        .map_err(|e| e.to_string())?;
                    if !kinds.is_empty()
                        && !kinds
                            .iter()
                            .any(|k| matches!(k.as_str(), "manual" | "sidecar" | "legacy"))
                    {
                        return Err("This tag comes from a person review.".into());
                    }
                }
                applied.tag = Some(id);
                core.tags
                    .set_asset_tag(&paths, id, on)
                    .map_err(|e| e.to_string())?;
                core.tag_sync.schedule();
            }
            Self::Reorder(roots) => {
                applied.roots = Some(core.library_service.reorder_roots(&roots)?);
            }
            Self::Remove(root) => applied.roots = Some(core.library_service.remove_root(&root)?),
        }
        Ok(applied)
    }
}

impl Viewer {
    pub(crate) fn begin_mark_frame(&mut self, interval: Option<Duration>) {
        let budget = &mut self.management.mark_budget;
        budget.interval = interval.unwrap_or(Duration::from_nanos(16_666_667));
        budget.spent = Duration::ZERO;
        budget.batches = 0;
        if budget.resume.take().is_some() {
            let _ = self.services.inbox.wake.try_send(());
        }
    }

    pub(crate) fn recheck_deferred_marks(&self) {
        // Let the receiver check the new selection against the backlog
        // and watch for later arrivals without locking the inbox here.
        if self.management.mark_budget.resume.is_some() {
            let _ = self.services.inbox.wake.try_send(());
        }
    }

    fn receive_batch(&mut self, cx: &mut Context<Self>) {
        let budget = &mut self.management.mark_budget;
        if budget.exhausted() && self.services.inbox.defer_marks(self.session.current()) {
            if budget.resume.is_none() {
                // A hidden window or duplicate revisions may never trigger
                // a draw. Arm one fallback only when work is actually held.
                let interval = budget.interval;
                budget.resume = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(interval).await;
                    let _ = this.update(cx, |view, _| view.begin_mark_frame(Some(interval)));
                }));
            }
            // A manual scan wake carries no payload and can share this turn.
            if self.catalog.active || self.settings.open {
                self.notify_metadata(cx);
            }
            return;
        }

        let start = Instant::now();
        self.apply_changes(cx);
        let budget = &mut self.management.mark_budget;
        budget.spent += start.elapsed();
        budget.batches += 1;
        // A selected edit can drain a held batch ahead of the timer.
        // take() always queues a wake if any paths remain.
        if budget.resume.is_some() && self.services.changes.is_empty() {
            budget.resume = None;
        }
    }

    pub(crate) fn receive_changes(&mut self, cx: &mut Context<Self>) -> gpui::Task<()> {
        let changes = self.services.changes.clone();
        cx.spawn(async move |this, cx| {
            while changes.recv().await.is_ok() {
                if this.update(cx, Viewer::receive_batch).is_err() {
                    break;
                }
                // A ready receive would keep draining on the UI thread.
                // Yield between batches even while there is still time
                // for another ordinary receive in this frame.
                if !changes.is_empty() {
                    let mut yielded = false;
                    std::future::poll_fn(|cx| {
                        if std::mem::replace(&mut yielded, true) {
                            std::task::Poll::Ready(())
                        } else {
                            cx.waker().wake_by_ref();
                            std::task::Poll::Pending
                        }
                    })
                    .await;
                }
            }
        })
    }

    pub fn apply_changes(&mut self, cx: &mut Context<Self>) {
        // A scan progress wake carries no payload and can share this batch.
        let scan_visible = self.catalog.active || self.settings.open;
        let Some(changes) = self.services.inbox.take(self.session.current()) else {
            if scan_visible {
                self.notify_metadata(cx);
            }
            return;
        };
        #[cfg(feature = "quality-check")]
        if let Some(counts) = &mut self.management.scan_delivery {
            counts.batches += 1;
            counts.marks += changes.projections.entries.len();
            counts.tags += changes.tags.entries.len();
        }
        self.refresh_input_config(cx);
        self.library.updated.extend(changes.updated);
        if let Some(status) = changes.tag_status {
            // The mirror may have created the first sidecar. Avoid re-reading
            // camera metadata and restarting neighbor preloads for a tag edit.
            if status.pending_count == 0
                && let Some(Ok(details)) = &self.details
                && !details.asset.has_sidecar
            {
                let path = details.asset.path.clone();
                let selection = self.count;
                self.run_worker(
                    "gpui-tag-sidecar",
                    move |core| core.files.get_asset(path).map_err(|e| e.to_string()),
                    move |view, result, _| {
                        if view.count == selection
                            && let Ok(asset) = result
                            && asset.has_sidecar
                            && let Some(i) = view.session.selected
                            && view.session.path(i) == asset.path
                            && let Some(Ok(details)) = &mut view.details
                        {
                            details.asset.has_sidecar = true;
                            view.session.marks[i].file = Some((&details.asset).into());
                        }
                    },
                    cx,
                );
            }
            self.management.sync = Some(status);
        }
        for (session, directory) in changes.tree_failures {
            self.tree_failed(&session, &directory, cx);
        }
        for tree in changes.trees.into_values() {
            self.receive_tree(tree, cx);
        }
        if !changes.completed.is_empty() && self.imports.record(changes.completed) {
            self.finish_import(cx);
        }
        if changes.indexed {
            self.refresh_folder_search(cx);
        }
        if !changes.scanned.is_empty() {
            self.catalog.dirty = self.catalog.active;
            // Only a non-recursive snapshot proves a single source directory.
            let directory = self.library.directory.as_deref().filter(|_| {
                self.library.snapshot_revision.is_some()
                    && !self.catalog.active
                    && !self.session.indexed
            });
            self.management
                .apply_scans(&changes.scanned, directory, self.session.selected);
        }
        if let Some(p) = changes.sync
            && self.operations.request.as_ref() == Some(&p.request_id)
        {
            if self.operations.stopping {
                self.services.core.jobs.cancel(&p.job_id);
            }
            self.operations.notice = Some(format!(
                "Writing XMP · {} / {} · {} updated · {} skipped",
                p.completed, p.total, p.updated, p.skipped
            ));
            self.operations.progress = Some(p);
        }
        // The selected photo can already have applied these same marks.
        // Keep checking revisions and failure state even on a duplicate.
        let mut redraw = changes.redraw || scan_visible;
        let mut updated = Vec::new();
        for (path, (projection, _receipt)) in changes.projections.entries {
            let Some(i) = self.session.index(&path) else {
                continue;
            };
            let marks = &mut self.session.marks[i];
            if projection.state_revision < marks.revision {
                continue;
            }
            redraw |= if projection.failed {
                self.management.failed.insert(i)
            } else {
                self.management.failed.remove(&i)
            };
            if projection.apply(marks) {
                updated.push(i);
            }
        }
        redraw |= !updated.is_empty();
        self.session.refresh_matches(updated);
        for path in changes.tags.entries.into_keys() {
            if let Some(i) = self.session.index(&path) {
                self.management.dirty.insert(i);
            }
        }
        if redraw {
            self.notify_metadata(cx);
        }
    }

    // Keep the normal summary task available to visible and selected reads.
    // A queue wake must work even if no projection reaches the event inbox.
    fn wait_for_reader(
        &mut self,
        wait: impl Future<Output = ()> + 'static,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.grid.epoch;
        self.management.warm_wait = Some(cx.spawn(async move |this, cx| {
            wait.await;
            let _ = this.update(cx, |view, cx| {
                if view.grid.epoch == epoch {
                    view.management.warm_wait = None;
                    view.notify_metadata(cx);
                }
            });
        }));
    }

    // One small batch at a time. Visible photos do not wait for their thumbnails.
    pub fn summaries(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.management;
        if state.reading || self.smoke {
            return;
        }
        let order = if self.grid.shown {
            self.session.tiles()
        } else {
            &self.session.visible
        };
        let range = self.grid.thumbnail_range();
        let visible = &order[range.start.min(order.len())..range.end.min(order.len())];
        // Core already filtered indexed pages. Only local matches depend
        // on offscreen summaries arriving before ordinary warming.
        let filtering = !self.session.indexed && self.session.filters.depends_on_marks();
        let limit = if filtering {
            self.session.prefix()
        } else {
            let retained = self.grid.images.len().min(self.session.prefix());
            let next = state.warm_range(retained);
            // The loupe may have no filmstrip. Never defer its next read.
            let selected_due = self
                .session
                .selected
                .is_some_and(|i| next.contains(&i) && !state.ahead.contains(&i));
            if !next.is_empty()
                && !selected_due
                && (state.warm_wait.is_some() || self.services.inbox.defer_summaries())
            {
                state.cursor
            } else {
                retained
            }
        };
        let warming = state.retry.is_empty() && state.dirty.is_empty();
        let (mut requests, priority) = state.summary_batch(visible, limit, filtering);
        let warming = warming
            && priority == MetadataRequestPriority::Background
            && self.session.selected.is_none_or(|i| !requests.contains(&i));
        // Video posters and playback use the media service. Photo summary
        // requests would parse an unrelated same-stem sidecar.
        let photo = |i| {
            !self.session.retired(i) && !oxy_media::video::is_video_candidate(self.session.path(i))
        };
        // The loupe remains on screen even if its filmstrip cell scrolls away.
        let on_screen = if self.grid.shown { visible } else { order };
        let selected = self.session.selected.filter(|&i| {
            requests.len() + state.retry.len() + state.dirty.len() > Management::TAG_BATCH
                && self.video.is_none()
                && on_screen.binary_search(&i).is_ok()
                && photo(i)
        });
        let mut indices = state.tag_batch(&mut requests, selected);
        indices.retain(|&i| photo(i));
        // The vocabulary can be searched even when the active folder has no photos.
        if indices.is_empty()
            && !state.refresh_vocabulary
            && (state.tags_loaded
                || state.tag_error.is_some()
                || !(self.finding
                    || self.show_filters
                    || self.catalog.active
                    || state.picker.is_some()))
        {
            if state.cursor < limit {
                cx.notify();
            }
            return;
        }
        let mut paths: Vec<_> = indices
            .iter()
            .map(|&i| self.session.path(i).to_owned())
            .collect();
        let epoch = self.grid.epoch;
        let app = Arc::clone(&self.services.core);
        let (tx, rx) = async_channel::bounded(1);
        state.reading = true;
        state.refresh_vocabulary = false;
        let tag_revision = state.tag_revision;
        let mut batch = indices.clone();
        let work = move || {
            let mut failed = BTreeSet::new();
            let mut failure = None;
            let mut projections = Vec::new();
            let mut deferred = None;
            for (position, (&i, path)) in indices.iter().zip(&paths).enumerate() {
                if app.runtime.is_stopping() || tx.is_closed() {
                    return;
                }
                if warming && app.metadata_service.warming_batch_full() {
                    deferred = Some(i);
                    paths.truncate(position);
                    break;
                }
                if requests.contains(&i) {
                    match app.metadata_service.request(vec![path.clone()], priority) {
                        Ok(result) => projections
                            .extend(result.into_iter().filter_map(MarkUpdate::from_projection)),
                        Err(e) => {
                            failed.insert(i);
                            failure = Some(e);
                        }
                    }
                }
            }
            if app.runtime.is_stopping() || tx.is_closed() {
                return;
            }
            let tags = app.tags.summaries(paths).map_err(|e| e.to_string());
            // Loading returns before the serial reader has actually read a
            // photo. Check its backlog off the UI thread, outside path gates.
            let _ = tx.try_send(SummaryRead {
                tags,
                failure,
                failed,
                projections,
                deferred,
                wait: WarmWait::subscribe(&app.metadata_service),
            });
        };
        if let Err(e) = self
            .services
            .core
            .runtime
            .spawn_named("gpui-summaries".into(), work)
        {
            state.reading = false;
            state.failed.extend(batch);
            state.tag_error = Some(e.to_string());
            state.notice = Some(e.to_string());
            return;
        }
        state.summary_task = Some(cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                if view.grid.epoch != epoch {
                    return;
                }
                view.management.reading = false;
                let Ok(read) = result else {
                    view.management.failed.extend(batch);
                    view.management.tag_error = Some("Metadata reader stopped".into());
                    view.management.notice = view.management.tag_error.clone();
                    view.notify_metadata(cx);
                    return;
                };
                if let Some(first) = read.deferred {
                    view.management.defer_warm_tail(&mut batch, first);
                }
                // The reader can free space during a visible batch. Use its
                // latest observation even if an earlier wake is still queued.
                if let Some(wait) = read.wait {
                    view.wait_for_reader(wait.resume(), cx);
                } else {
                    view.management.warm_wait = None;
                }
                match read.tags {
                    Ok(summary) => {
                        let all = summary.vocabulary;
                        view.management.failed.extend(read.failed);
                        if !view.management.apply_summary_rows(
                            &mut view.session,
                            batch,
                            tag_revision,
                            read.projections,
                            summary.assets,
                        ) {
                            view.notify_metadata(cx);
                            return;
                        }
                        let previous = view.session.filters.tags.len();
                        if view.management.apply_vocabulary(&mut view.session, all) {
                            view.refresh_picker();
                        }
                        if view.session.filters.tags.len() != previous {
                            view.catalog.dirty = view.catalog.active;
                        }
                        if read.failure.is_some() {
                            view.management.notice = read.failure;
                        }
                    }
                    Err(e) => {
                        view.management.failed.extend(batch);
                        view.management.tag_error = Some(e.clone());
                        view.management.notice = Some(e);
                    }
                }
                view.notify_metadata(cx);
            });
        }));
    }

    fn change_filter(&mut self, choice: Filter) {
        fn toggle<T: PartialEq>(list: &mut Vec<T>, value: T) {
            if let Some(i) = list.iter().position(|v| *v == value) {
                list.remove(i);
            } else {
                list.push(value);
            }
        }
        let f = &mut self.session.filters;
        if !matches!(choice, Filter::Videos) {
            f.videos_only = false;
        }
        match choice {
            Filter::Videos => {
                *f = Filters {
                    videos_only: !f.videos_only,
                    ..Default::default()
                };
            }
            Filter::CycleTagPresence => f.cycle_tag_presence(),
            Filter::Minimum(n) => f.minimum = if f.minimum == n { 0 } else { n },
            Filter::Pick(p) => toggle(&mut f.picks, p),
            Filter::Color(c) => toggle(&mut f.colors, c),
            Filter::Tag(id) => {
                toggle(&mut f.tags, id);
                if f.tags.is_empty() {
                    f.any = false;
                }
            }
            Filter::Extension => {
                let ext = self
                    .session
                    .current()
                    .and_then(|p| p.extension())
                    .map(|e| e.to_string_lossy().to_lowercase());
                self.session.filters.extension = if self.session.filters.extension.is_some() {
                    None
                } else {
                    ext
                };
            }
            Filter::Reset => {
                *f = Filters::default();
                self.session.query.clear();
            }
        }
        self.filter(self.session.query.clone());
        self.grid.shown = true;
        self.grid.reveal(0);
    }

    pub fn manage(&mut self, op: Manage, window: &mut Window, cx: &mut Context<Self>) {
        use Manage::*;
        if self.smoke || self.probe.is_some() {
            return;
        }
        if let Filter(choice) = op {
            self.change_filter(choice);
            return;
        }
        if self.management.saving && !matches!(op, ClosePicker | Order(_) | ShowPeople) {
            return;
        }
        let mut patch = MetadataPatch::default();
        let write = match op {
            RetryMetadata => {
                self.management.retry_tags();
                self.management.retry.append(&mut self.management.failed);
                self.management.notice = None;
                return;
            }
            ClosePicker => {
                self.management.picker = None;
                return;
            }
            ShowPeople => {
                self.layout.show_person_tags = !self.layout.show_person_tags;
                self.refresh_picker();
                return;
            }
            RenameTag(id) | MoveTag(id) => {
                self.edit_tag(id, matches!(op, MoveTag(_)), window, cx);
                return;
            }
            CancelTag => {
                self.cancel_tag_form(window, cx);
                return;
            }
            SaveTag => {
                let Some(write) = self.tag_form_write(cx) else {
                    return;
                };
                write
            }
            CreateTag => {
                if !self.can_create_tag() {
                    return;
                }
                Write::NewTag(None, self.management.tag_query.clone())
            }
            ToggleFields => {
                self.management.fields_open = !self.management.fields_open;
                return;
            }
            Order(order) => {
                self.layout.tag_order = order;
                self.refresh_picker();
                return;
            }
            Up(i) if !self.library.busy && i > 0 && i < self.library.roots.len() => {
                let mut roots = self.library.roots.clone();
                roots.swap(i - 1, i);
                Write::Reorder(roots)
            }
            Remove(i) if !self.library.busy => {
                let Some(path) = self.library.roots.get(i).cloned() else {
                    return;
                };
                let answer = window.prompt(
                    PromptLevel::Warning,
                    "Remove folder from library?",
                    Some(&format!("{}\nFiles on disk will be kept.", path.display())),
                    &["Cancel", "Remove"],
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    if let Ok(1) = answer.await {
                        let _ = this.update(cx, |view, cx| {
                            if !view.library.busy
                                && !view.management.saving
                                && view.library.roots.contains(&path)
                            {
                                view.write(Write::Remove(path), false, cx);
                            }
                        });
                    }
                })
                .detach();
                return;
            }
            DeleteImpact(id) => {
                self.management.tag_hint = None;
                let Some(tag) = self.management.tags.iter().find(|t| t.id == id).cloned() else {
                    return;
                };
                let epoch = self.grid.epoch;
                self.management.saving = true;
                self.run_worker(
                    "gpui-tag-impact",
                    move |app| {
                        app.tags
                            .custom_tag_delete_impact(id)
                            .map_err(|e| e.to_string())
                    },
                    move |view, result, cx| {
                        view.management.saving = false;
                        if view.grid.epoch == epoch {
                            match result {
                                Ok(impact) => view.defer_removal(
                                    crate::operations::deferred::Removal::Vocabulary(tag, impact),
                                    cx,
                                ),
                                Err(e) => view.management.notice = Some(e),
                            }
                        }
                    },
                    cx,
                );
                return;
            }
            Cancel => {
                self.management.draft = None;
                return;
            }
            Up(_) | Remove(_) | Filter(_) => return,
            _ if self.session.current().is_none() || self.session.position().is_none() => return,
            Rating(n) => {
                patch.rating = Some((n != 0).then_some(n));
                Write::Metadata(patch)
            }
            Pick(p) => {
                patch.pick_label = Some(p);
                Write::Metadata(patch)
            }
            Color(c) => {
                patch.color_label = Some(c.map(str::to_owned));
                Write::Metadata(patch)
            }
            RemoveCurrent(id) => {
                self.management.tag_hint = None;
                self.management.picker = None;
                if let Some(path) = self.session.current().map(ToOwned::to_owned) {
                    let target = path.clone();
                    self.management.saving = true;
                    self.management.quiet_tag_write = true;
                    self.run_worker(
                        "gpui-tag-sources",
                        move |app| {
                            app.tags
                                .asset_tag_source_kinds(&target, id)
                                .map_err(|e| e.to_string())
                        },
                        move |view, result, cx| {
                            view.management.saving = false;
                            view.management.quiet_tag_write = false;
                            match result {
                                Ok(sources)
                                    if sources.iter().any(|s| {
                                        matches!(s.as_str(), "manual" | "legacy" | "sidecar")
                                    }) =>
                                {
                                    view.defer_removal(
                                        crate::operations::deferred::Removal::Assignment(id, path),
                                        cx,
                                    );
                                }
                                _ if view.session.current() != Some(path.as_path()) => {}
                                Ok(_) => view.show_tag_hint(
                                    view.layout.text("Person sync is active. Stop syncing this person on this photo in person management.").into(),
                                    cx,
                                ),
                                Err(e) => view.show_tag_hint(e, cx),
                            }
                        },
                        cx,
                    );
                }
                return;
            }
            Tag(id, on) => Write::Tag(id, on),
            Edit(field) => {
                if let Some(Ok(d)) = &self.details {
                    let text = if self.grid.target_count(&self.session) > 1 {
                        String::new()
                    } else {
                        field.text(&d.metadata).to_owned()
                    };
                    self.management.draft = Some((field, text));
                    self.management.notice = None;
                }
                return;
            }
            Save => {
                let Some((field, value)) = self.management.draft.clone() else {
                    return;
                };
                if value.is_empty() && self.grid.target_count(&self.session) > 1 {
                    self.management.notice = Some(
                        self.layout
                            .text("Enter a value for the selected photos")
                            .into(),
                    );
                    return;
                }
                let value = Some((!value.is_empty()).then_some(value));
                match field {
                    Field::Title => patch.title = value,
                    Field::Description => patch.description = value,
                    Field::Creator => patch.creator = value,
                    Field::Copyright => patch.copyright = value,
                }
                Write::Metadata(patch)
            }
        };
        self.write(write, matches!(op, Save), cx);
    }

    pub fn reorder_root(
        &mut self,
        source: &std::path::Path,
        target: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        if self.library.busy
            || self.management.saving
            || self.editing()
            || self.operations.busy
            || self.smoke
            || self.probe.is_some()
        {
            return;
        }
        let mut roots = self.library.roots.clone();
        if let (Some(from), Some(to)) = (
            roots.iter().position(|r| r == source),
            roots.iter().position(|r| r == target),
        ) && from != to
        {
            let root = roots.remove(from);
            let insert = to + usize::from(self.roots.after) - usize::from(from < to);
            roots.insert(insert, root);
            self.write(Write::Reorder(roots), false, cx);
        }
    }

    fn write(&mut self, write: Write, from_editor: bool, cx: &mut Context<Self>) {
        let targets = if matches!(
            write,
            Write::Metadata(_) | Write::Tag(..) | Write::NewTag(..)
        ) {
            self.grid.targets(&self.session)
        } else {
            Vec::new()
        };
        let origin = if from_editor {
            WriteOrigin::Editor
        } else {
            WriteOrigin::Direct
        };
        self.write_frozen(write, targets, origin, cx);
    }
    pub(crate) fn write_frozen(
        &mut self,
        write: Write,
        targets: Vec<PathBuf>,
        origin: WriteOrigin,
        cx: &mut Context<Self>,
    ) {
        let draft = matches!(origin, WriteOrigin::Editor)
            .then(|| self.management.draft.clone())
            .flatten();
        let deleting = matches!(write, Write::Delete(..));
        let report_error = move |view: &mut Self, error: String| {
            if let WriteOrigin::Removal(id) = origin {
                let label = view.layout.text(if deleting {
                    "Tag deletion failed"
                } else {
                    "Tag removal failed"
                });
                let reason = view.layout.text(&error);
                let separator = if view.layout.chinese { "：" } else { ": " };
                view.removal_failed(id, format!("{label}{separator}{reason}"));
            } else {
                view.management.notice = Some(error);
            }
        };
        let path = self
            .session
            .current()
            .filter(|p| {
                matches!(write, Write::Metadata(_)) && targets.iter().any(|target| target == p)
            })
            .map(ToOwned::to_owned);
        let is_root = matches!(write, Write::Remove(_) | Write::Reorder(_));
        let removed = if let Write::Remove(root) = &write {
            Some(root.clone())
        } else {
            None
        };
        let app = Arc::clone(&self.services.core);
        let creation = matches!(write, Write::NewTag(..));
        let adding = creation || matches!(write, Write::Tag(_, true));
        let tag_write = creation || matches!(write, Write::Tag(..));
        let form = matches!(write, Write::Rename(..));
        let picker = self.management.picker.as_ref().map(|p| p.search.clone());
        let hierarchy = matches!(
            write,
            Write::Delete(..) | Write::Rename(..) | Write::NewTag(..)
        );
        // Refresh every affected photo, including a deferred removal after selection changed.
        let edited: Vec<_> = if tag_write {
            targets
                .iter()
                .filter_map(|p| self.session.index(p))
                .collect()
        } else {
            Vec::new()
        };
        let count = targets.len();
        let refreshes = self.services.edit_refreshes.clone();
        let selected = path.clone();
        let epoch = self.grid.epoch;
        let (tx, rx) = async_channel::bounded(1);
        if let Err(e) = self
            .services
            .core
            .runtime
            .spawn_named("gpui-edit".into(), move || {
                let result = write
                    .apply_in_view(&app, targets, refreshes, selected)
                    .and_then(|applied| {
                        let tags = if hierarchy {
                            Some(app.tags.custom_tags().map_err(|e| e.to_string())?)
                        } else {
                            None
                        };
                        Ok((applied.roots, tags, applied.tag))
                    });
                let _ = tx.try_send(result);
            })
        {
            report_error(self, e.to_string());
            return;
        }
        self.management.saving = true;
        self.management.quiet_tag_write = tag_write;
        self.management.notice = None;
        if is_root {
            self.library.busy = true;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            use gpui::FutureExt;
            let mut reply = std::pin::pin!(rx.recv());
            let result = match reply
                .as_mut()
                .with_timeout(
                    std::time::Duration::from_millis(150),
                    cx.background_executor(),
                )
                .await
            {
                Ok(result) => result,
                Err(_) => {
                    if tag_write {
                        let _ = this.update(cx, |view, cx| {
                            view.management.quiet_tag_write = false;
                            cx.notify();
                        });
                    }
                    reply.await
                }
            }
            .unwrap_or_else(|_| Err("Edit worker stopped".into()));
            let _ = this.update(cx, |view, cx| {
                view.management.saving = false;
                view.management.quiet_tag_write = false;
                if is_root {
                    view.library.busy = false;
                }
                if !is_root && epoch != view.grid.epoch {
                    if let Err(e) = result {
                        report_error(view, e);
                    }
                    cx.notify();
                    return;
                }
                match result {
                    Err(e) if is_root => view.library.notice = Some(e),
                    Err(e) => {
                        report_error(view, e);
                        view.refresh_picker();
                    }
                    Ok((Some(roots), _, _)) => {
                        view.set_library_roots(roots, cx);
                        if let Some(root) = &removed {
                            view.history.forget(root);
                            view.roots.forget(root);
                        }
                        if removed.is_some() && removed == view.library.root {
                            view.clear_folder(cx);
                            view.library = crate::browsing::library::Library {
                                roots: std::mem::take(&mut view.library.roots),
                                generation: view.library.generation + 1,
                                ..Default::default()
                            };
                            view.resume_library(cx);
                        }
                    }
                    Ok((None, tags, applied_tag)) => {
                        view.catalog.dirty = view.catalog.active;
                        if tags.is_some() || applied_tag.is_some() {
                            view.management.tag_revision += 1;
                        }
                        if let Some(tags) = tags {
                            let ids: BTreeSet<_> = tags.iter().map(|t| t.id).collect();
                            view.management.set_tags(tags);
                            view.refresh_picker();
                            view.management.last_tag =
                                view.management.last_tag.filter(|id| ids.contains(id));
                            view.session.filters.tags.retain(|id| ids.contains(id));
                            view.session.parents = view
                                .management
                                .tags
                                .iter()
                                .filter_map(|t| Some((t.id, t.parent_id?)))
                                .collect();
                            if view.session.filters.tags.is_empty() {
                                view.session.filters.any = false;
                            }
                            for m in view.session.marks.iter_mut() {
                                m.tags.retain(|id| ids.contains(id));
                            }
                            view.session.filter(view.session.query.clone());
                        }
                        if let Some(picker) = picker
                            && (creation || form)
                        {
                            view.finish_tag_edit(&picker, creation, cx);
                        }
                        if let Some(id) = applied_tag {
                            view.management
                                .committed_tag(&mut view.session, edited, id, adding);
                        }
                        if draft.is_some() && draft == view.management.draft {
                            view.management.draft = None;
                        }
                        if count > 1 && applied_tag.is_none() {
                            view.management.notice = Some(format!("Updated {count} photos"));
                        }
                        if let Some(path) = path {
                            if let Some(i) = view.session.index(&path) {
                                view.management.dirty.insert(i);
                            }
                            if view.session.current() == Some(path.as_path()) {
                                view.request_details(
                                    crate::app::services::Request::new(view.count, path),
                                    cx,
                                );
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
