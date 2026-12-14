//! Single-photo edits go through core. Keep the target fixed even if selection moves.
use crate::{Viewer, workspace::Filters};
use gpui::{Context, PromptLevel, Window};
use oxy_core::{
    OxyApp,
    contracts::{
        CustomTag, EditableMetadata, MetadataPatch, MetadataProjection, MetadataRequestPriority,
        PickLabel,
    },
};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct Changes {
    projections: HashMap<PathBuf, MetadataProjection>,
    tags: BTreeSet<PathBuf>,
}
#[derive(Clone)]
pub struct Inbox {
    pending: Arc<Mutex<Changes>>,
    wake: async_channel::Sender<()>,
}
impl Inbox {
    pub fn new(wake: async_channel::Sender<()>) -> Self {
        Self {
            pending: Default::default(),
            wake,
        }
    }
    pub fn changed(&self, path: PathBuf, projection: Option<MetadataProjection>) {
        let mut changes = self.pending.lock().unwrap();
        if let Some(value) = projection {
            if changes
                .projections
                .get(&path)
                .is_none_or(|old| old.state_revision < value.state_revision)
            {
                changes.projections.insert(path, value);
            }
        } else {
            changes.tags.insert(path);
        }
        drop(changes);
        let _ = self.wake.try_send(());
    }
}

#[derive(Default)]
pub struct Management {
    pub tags: Vec<CustomTag>,
    pub dirty: BTreeSet<usize>,
    pub draft: Option<(Field, String)>,
    pub saving: bool,
    pub notice: Option<String>,
    pub reading: bool,
    pub cursor: usize,
}
impl Management {
    pub fn reset(&mut self) {
        self.cursor = 0;
        self.dirty.clear();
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
    Tag,
}
impl Field {
    pub fn text(self, m: &EditableMetadata) -> &str {
        match self {
            Self::Title => &m.title,
            Self::Description => &m.description,
            Self::Creator => &m.creator,
            Self::Copyright => &m.copyright,
            Self::Tag => return "",
        }
        .as_deref()
        .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Minimum(u8),
    Pick(PickLabel),
    Color(&'static str),
    Tag(i64),
    Extension,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Manage {
    Rating(u8),
    Pick(Option<PickLabel>),
    Color(Option<&'static str>),
    Edit(Field),
    Save,
    Cancel,
    Tag(i64, bool),
    Filter(Filter),
    Up(usize),
    Remove(usize),
}

enum Write {
    Metadata(MetadataPatch),
    NewTag(String),
    Tag(i64, bool),
    Reorder(Vec<PathBuf>),
    Remove(PathBuf),
}

impl Write {
    fn apply(self, core: &OxyApp, path: Option<PathBuf>) -> Result<Option<Vec<PathBuf>>, String> {
        let target = || path.ok_or_else(|| "Select a photo".to_string());
        match self {
            Self::Metadata(patch) => {
                core.metadata_service
                    .patch(vec![target()?], patch)?
                    .recv()
                    .map_err(|e| e.to_string())??;
            }
            Self::NewTag(name) => {
                core.tags
                    .create_custom_tag(None, name.trim())
                    .map_err(|e| e.to_string())?;
            }
            Self::Tag(id, on) => {
                core.tags
                    .set_asset_tag(&[target()?], id, on)
                    .map_err(|e| e.to_string())?;
                core.tag_sync.schedule();
            }
            Self::Reorder(roots) => return core.library_service.reorder_roots(&roots).map(Some),
            Self::Remove(root) => return core.library_service.remove_root(&root).map(Some),
        }
        Ok(None)
    }
}

impl Viewer {
    pub fn apply_changes(&mut self, cx: &mut Context<Self>) {
        let changes = std::mem::take(&mut *self.services.inbox.pending.lock().unwrap());
        for projection in changes.projections.values() {
            self.session.project(projection);
        }
        for path in changes.tags {
            if let Some(i) = self.session.index(&path) {
                self.management.dirty.insert(i);
            }
        }
        cx.notify();
    }

    // One small batch at a time. Follow thumbnail warming unless an explicit
    // filter needs the unseen entries. Never block the initial folder page.
    pub fn summaries(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.management;
        if state.reading || self.smoke {
            return;
        }
        let start = state.cursor;
        let limit = if self.session.filters != Filters::default() {
            self.session.len()
        } else {
            self.grid.images.len()
        };
        let end = (start + 32).min(limit).max(start);
        let mut indices: BTreeSet<_> = (start..end).collect();

        while indices.len() < 64
            && let Some(i) = state.dirty.pop_first()
        {
            indices.insert(i);
        }
        if indices.is_empty() {
            return;
        }
        let paths: Vec<_> = indices
            .iter()
            .map(|&i| self.session.path(i).to_owned())
            .collect();
        let epoch = self.grid.epoch;
        let app = Arc::clone(&self.services.core);
        let (tx, rx) = async_channel::bounded(1);
        state.reading = true;
        state.cursor = end;
        let priority = if self.session.filters == Filters::default() {
            MetadataRequestPriority::Background
        } else {
            MetadataRequestPriority::Filter
        };
        let work = move || {
            let mut failure = None;
            for (&i, path) in indices.iter().zip(&paths) {
                if app.runtime.is_stopping() || tx.is_closed() {
                    return;
                }
                if (start..end).contains(&i)
                    && let Err(e) = app.metadata_service.request(vec![path.clone()], priority)
                {
                    failure = Some(e);
                }
            }
            let tags = app
                .tags
                .asset_tag_assignments_by_path(&paths)
                .and_then(|rows| app.tags.custom_tags().map(|all| (all, rows)))
                .map_err(|e| e.to_string());
            let _ = tx.try_send((tags, failure));
        };
        if let Err(e) = self
            .services
            .core
            .runtime
            .spawn_named("gpui-summaries".into(), work)
        {
            state.reading = false;
            state.notice = Some(e.to_string());
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                if view.grid.epoch != epoch {
                    return;
                }
                view.management.reading = false;
                match result {
                    Ok((Ok((all, rows)), failure)) => {
                        view.management.tags = all;
                        if failure.is_some() {
                            view.management.notice = failure;
                        }
                        for row in rows {
                            if let Some(i) = view.session.index(&row.path) {
                                view.session.marks[i].tags =
                                    row.assignments.into_iter().map(|a| a.tag.id).collect();
                                view.session.refresh_match(i);
                            }
                        }
                    }
                    Ok((Err(e), _)) => view.management.notice = Some(e),
                    Err(_) => view.management.notice = Some("Metadata reader stopped".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn change_filter(&mut self, choice: Filter) {
        let f = &mut self.session.filters;
        match choice {
            Filter::Minimum(n) => f.minimum = if f.minimum == n { 0 } else { n },
            Filter::Pick(p) => f.pick = (f.pick != Some(p)).then_some(p),
            Filter::Color(c) => f.color = (f.color != Some(c)).then_some(c),
            Filter::Tag(id) => f.tag = (f.tag != Some(id)).then_some(id),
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
        if self.management.saving {
            return;
        }
        let mut patch = MetadataPatch::default();
        let write = match op {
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
                                view.write(Write::Remove(path), cx);
                            }
                        });
                    }
                })
                .detach();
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
            Tag(id, on) => Write::Tag(id, on),
            Edit(field) => {
                if let Some(Ok(d)) = &self.details {
                    self.management.draft = Some((field, field.text(&d.metadata).to_owned()));
                    self.management.notice = None;
                }
                return;
            }
            Save => {
                let Some((field, value)) = self.management.draft.clone() else {
                    return;
                };
                if field == Field::Tag {
                    Write::NewTag(value)
                } else {
                    let value = Some((!value.is_empty()).then_some(value));
                    match field {
                        Field::Title => patch.title = value,
                        Field::Description => patch.description = value,
                        Field::Creator => patch.creator = value,
                        Field::Copyright => patch.copyright = value,
                        Field::Tag => unreachable!(),
                    }
                    Write::Metadata(patch)
                }
            }
        };
        self.write(write, cx);
    }

    fn write(&mut self, write: Write, cx: &mut Context<Self>) {
        let path = self.session.current().map(ToOwned::to_owned);
        let is_root = matches!(write, Write::Remove(_) | Write::Reorder(_));
        let removed = if let Write::Remove(root) = &write {
            Some(root.clone())
        } else {
            None
        };
        let app = Arc::clone(&self.services.core);
        let target = path.clone();
        let (tx, rx) = async_channel::bounded(1);
        if let Err(e) = self
            .services
            .core
            .runtime
            .spawn_named("gpui-edit".into(), move || {
                let _ = tx.try_send(write.apply(&app, target));
            })
        {
            self.management.notice = Some(e.to_string());
            return;
        }
        self.management.saving = true;
        self.management.notice = None;
        if is_root {
            self.library.busy = true;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Edit worker stopped".into()));
            let _ = this.update(cx, |view, cx| {
                view.management.saving = false;
                if is_root {
                    view.library.busy = false;
                }
                match result {
                    Err(e) if is_root => view.library.notice = Some(e),
                    Err(e) => view.management.notice = Some(e),
                    Ok(Some(roots)) => {
                        view.library.roots = roots;
                        if removed.as_ref().is_some_and(|root| {
                            view.library
                                .nodes
                                .first()
                                .is_some_and(|node| node.1 == *root)
                        }) {
                            view.clear_folder(cx);
                            view.library = crate::library::Library {
                                roots: std::mem::take(&mut view.library.roots),
                                generation: view.library.generation + 1,
                                ..Default::default()
                            };
                        }
                    }
                    Ok(None) => {
                        view.management.draft = None;
                        if let Some(path) = path {
                            if let Some(i) = view.session.index(&path) {
                                view.management.dirty.insert(i);
                            }
                            if view.session.current() == Some(path.as_path()) {
                                view.request_details(crate::Request::new(view.count, path), cx);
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
mod tests {
    use super::*;
    use crate::{profile::Profile, workspace::Session};
    use oxy_core::contracts::ResourceLoadStatus;
    use std::time::Duration;

    #[test]
    fn writes_round_trip_and_removing_a_root_keeps_photos() {
        let temp = tempfile::tempdir().unwrap();
        let profile = Profile::under(temp.path());
        let photos = temp.path().join("photos");
        let other = temp.path().join("other");
        std::fs::create_dir(&photos).unwrap();
        std::fs::create_dir(&other).unwrap();
        let photos = photos.canonicalize().unwrap();
        let other = other.canonicalize().unwrap();
        let path = photos.join("test.jpg");
        image::RgbImage::new(16, 12).save(&path).unwrap();
        let original = std::fs::read(&path).unwrap();
        let (core, _events) = OxyApp::open(profile.paths()).unwrap();
        let patch = MetadataPatch {
            rating: Some(Some(4)),
            pick_label: Some(Some(PickLabel::Accepted)),
            color_label: Some(Some("Red".into())),
            title: Some(Some("海".into())),
            ..Default::default()
        };
        Write::Metadata(patch)
            .apply(&core, Some(path.clone()))
            .unwrap();
        core.library_service.add_root(&photos).unwrap();
        core.library_service.add_root(&other).unwrap();
        let roots = vec![other.clone(), photos.clone()];
        assert_eq!(
            Write::Reorder(roots.clone()).apply(&core, None).unwrap(),
            Some(roots)
        );
        Write::NewTag("test".into()).apply(&core, None).unwrap();
        let tag = core
            .tags
            .custom_tags()
            .unwrap()
            .into_iter()
            .find(|t| t.name == "test")
            .unwrap();
        Write::Tag(tag.id, true)
            .apply(&core, Some(path.clone()))
            .unwrap();
        assert!(core.shutdown(Duration::from_secs(5)));
        drop(core);
        let (core, _events) = OxyApp::open(profile.paths()).unwrap();
        let metadata = core
            .metadata_service
            .details(path.clone())
            .unwrap()
            .details
            .metadata;
        assert_eq!(metadata.rating, Some(4));
        assert_eq!(metadata.pick_label, Some(PickLabel::Accepted));
        assert_eq!(metadata.color_label.as_deref(), Some("Red"));
        assert_eq!(metadata.title.as_deref(), Some("海"));
        let assigned = || {
            core.tags
                .asset_tag_assignments_by_path(std::slice::from_ref(&path))
                .unwrap()[0]
                .assignments
                .iter()
                .any(|a| a.tag.id == tag.id)
        };
        assert!(assigned());
        Write::Tag(tag.id, false)
            .apply(&core, Some(path.clone()))
            .unwrap();
        assert!(!assigned());
        assert_eq!(
            Write::Remove(photos).apply(&core, None).unwrap(),
            Some(vec![other])
        );
        assert!(core.shutdown(Duration::from_secs(5)));
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn combined_filter_tracks_revisions_without_changing_selection() {
        let mut s = Session::default();
        s.selected = s.add(vec!["a.jpg".into(), "b.jpg".into(), "a.png".into()]);
        s.filters = Filters {
            minimum: 3,
            pick: Some(PickLabel::Accepted),
            color: Some("Red"),
            tag: Some(7),
            extension: Some("jpg".into()),
        };
        s.filter("A".into());
        s.append(vec!["aa.jpg".into()]);
        for i in 0..s.len() {
            s.marks[i].tags.push(7);
            s.project(&MetadataProjection {
                path: s.path(i).to_owned(),
                source_revision: "source".into(),
                state_revision: 3,
                valid_at: 1,
                status: ResourceLoadStatus::Ready,
                rating: Some(5),
                color_label: Some("red".into()),
                pick_label: Some(PickLabel::Accepted),
                error: None,
            });
        }
        assert_eq!(s.visible, [0, 3]);
        let mut update = MetadataProjection {
            path: "a.jpg".into(),
            source_revision: "source".into(),
            state_revision: 2,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            rating: None,
            color_label: None,
            pick_label: None,
            error: None,
        };
        s.project(&update);
        assert_eq!(s.visible, [0, 3]);
        update.state_revision = 4;
        s.project(&update);
        assert_eq!(s.visible, [3]);
        assert_eq!(s.selected, Some(0));
        s.marks[3].tags.clear();
        s.refresh_match(3);
        assert!(s.visible.is_empty());
    }
}
