//! UI-only session. No catalog scanning or persistent library changes.
pub(crate) mod slots;
use slots::Slots;
use std::{
    borrow::Cow,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use oxy_core::contracts::{
    AssetSummary, MetadataProjection, PickLabel, ResourceLoadStatus, TagPresence,
};

#[derive(Clone, Copy)]
pub struct FileInfo {
    pub bytes: u64,
    pub modified: u64,
    pub sidecar: bool,
}

impl From<&AssetSummary> for FileInfo {
    fn from(asset: &AssetSummary) -> Self {
        Self {
            bytes: asset.size_bytes,
            modified: asset.modified_at_ms,
            sidecar: asset.has_sidecar,
        }
    }
}

#[derive(Default)]
pub struct Marks {
    pub file: Option<FileInfo>,
    pub rating: u8,
    pub pick: Option<PickLabel>,
    pub color: Option<String>,
    pub tags: Vec<i64>,
    // None until the assignment and embedded keyword batch has returned.
    pub embedded_tags: Option<bool>,
    pub revision: u64,
}

impl Marks {
    pub(crate) fn apply_ready(
        &mut self,
        revision: u64,
        rating: Option<u8>,
        pick: Option<PickLabel>,
        color: Option<Cow<'_, str>>,
    ) -> bool {
        if self.revision > revision {
            return false;
        }
        // Advance the stale-result guard even if the marks match the folder
        // snapshot. Only a visible value change invalidates multi-selection.
        self.revision = revision;
        let rating = rating.unwrap_or_default();
        if self.rating == rating && self.pick == pick && self.color.as_deref() == color.as_deref() {
            return false;
        }
        self.rating = rating;
        self.pick = pick;
        self.color = color.map(Cow::into_owned);
        true
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Filters {
    pub any: bool,
    pub minimum: u8,
    pub tag_presence: TagPresence,
    pub videos_only: bool,
    pub picks: Vec<PickLabel>,
    pub colors: Vec<&'static str>,
    pub tags: Vec<i64>,
    pub extension: Option<String>,
}

impl Filters {
    // Video type and extension are known from the path. A tag selected
    // through search can still be combined with either of those rules.
    pub(crate) fn depends_on_marks(&self) -> bool {
        self.minimum > 0
            || !self.picks.is_empty()
            || !self.colors.is_empty()
            || !self.tags.is_empty()
            || self.tag_presence != TagPresence::All
    }

    pub fn cycle_tag_presence(&mut self) {
        self.tag_presence = match self.tag_presence {
            TagPresence::All => TagPresence::Tagged,
            TagPresence::Tagged => TagPresence::Untagged,
            TagPresence::Untagged => TagPresence::All,
        };
    }

    fn accepts(&self, marks: &Marks, file: &str, parents: &HashMap<i64, i64>) -> bool {
        let has = |id: &i64| {
            marks.tags.iter().any(|tag| {
                let mut current = tag;
                for _ in 0..=parents.len() {
                    if current == id {
                        return true;
                    }
                    let Some(parent) = parents.get(current) else {
                        break;
                    };
                    current = parent;
                }
                false
            })
        };
        (!self.videos_only || oxy_media::video::is_video_candidate(Path::new(file)))
            && match self.tag_presence {
                TagPresence::All => true,
                TagPresence::Tagged => !marks.tags.is_empty() || marks.embedded_tags == Some(true),
                TagPresence::Untagged => {
                    marks.tags.is_empty()
                        && (marks.embedded_tags == Some(false)
                            || oxy_media::video::is_video_candidate(Path::new(file)))
                }
            }
            && marks.rating >= self.minimum
            && (self.picks.is_empty() || marks.pick.is_some_and(|p| self.picks.contains(&p)))
            && (self.colors.is_empty()
                || marks
                    .color
                    .as_ref()
                    .is_some_and(|v| self.colors.iter().any(|c| v.eq_ignore_ascii_case(c))))
            && (self.tags.is_empty()
                || if self.any {
                    self.tags.iter().any(has)
                } else {
                    self.tags.iter().all(has)
                })
            && self
                .extension
                .as_ref()
                .is_none_or(|ext| file.rsplit_once('.').is_some_and(|(_, e)| e == ext))
    }
}

#[derive(Default)]
pub struct Session {
    pub indexed: bool,
    pub(crate) bursts: crate::browsing::bursts::Bursts,
    pub revision: usize,
    files: Slots<Arc<Path>>,
    prefix: usize,
    by_path: HashMap<Arc<Path>, usize>,
    names: Slots<String>,
    pub marks: Slots<Marks>,
    pub filters: Filters,
    pub parents: HashMap<i64, i64>,
    pub hidden: std::collections::HashSet<PathBuf>,
    // Keep the indices of surviving photos stable until the next directory snapshot.
    retired: std::collections::HashSet<usize>,
    needle: String,
    pub visible: Vec<usize>,
    pub(crate) matches_changed_from: Option<usize>,
    pub selected: Option<usize>,
    pub query: String,
}

pub fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

impl Session {
    pub fn len(&self) -> usize {
        self.by_path.len() + self.retired.len()
    }

    // Background cursors traverse only the known contiguous prefix. Visible
    // requests carry actual snapshot indices and can run ahead of this limit.
    pub fn prefix(&self) -> usize {
        self.prefix
    }

    pub fn loaded(&self, i: usize) -> bool {
        self.files.contains(i)
    }

    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.files.indices()
    }

    pub fn index(&self, path: &Path) -> Option<usize> {
        self.by_path.get(path).copied()
    }
    pub fn retired(&self, i: usize) -> bool {
        self.retired.contains(&i)
    }
    pub fn retire_hidden(&mut self, path: &Path) -> Option<usize> {
        if !self.hidden.remove(path) {
            return None;
        }
        let i = self.by_path.remove(path)?;
        self.retired.insert(i);
        Some(i)
    }
    pub fn all_retired(&self) -> bool {
        self.by_path.is_empty() && !self.retired.is_empty()
    }
    pub fn hide_pending(&mut self, paths: &[PathBuf]) {
        self.hidden.extend(paths.iter().cloned());
        self.revision += 1;
        if let [path] = paths
            && !self.bursts.enabled
        {
            if let Some(i) = self.index(path)
                && let Ok(pos) = self.visible.binary_search(&i)
            {
                self.visible.remove(pos);
            }
            return;
        }
        let hidden: std::collections::HashSet<_> =
            paths.iter().filter_map(|path| self.index(path)).collect();
        self.visible.retain(|i| !hidden.contains(i));
        self.bursts.hide_pending(&hidden, &self.visible);
    }
    pub fn restore_pending(&mut self, paths: &[PathBuf]) {
        for path in paths {
            self.hidden.remove(path);
        }
        if let [path] = paths
            && !self.bursts.enabled
        {
            // The query, selection or folder may have changed during the undo window.
            if let Some(i) = self.index(path)
                && self.matches(i)
                && let Err(pos) = self.visible.binary_search(&i)
            {
                self.visible.insert(pos, i);
                self.mark_matches_changed(i);
                self.revision += 1;
            }
        } else {
            self.filter(self.query.clone());
        }
    }
    pub fn add(&mut self, paths: Vec<PathBuf>) -> Option<usize> {
        let first = paths.first()?.clone();
        if self.filtered() {
            self.filters = Filters::default();
            self.filter(String::new());
        }
        self.append(paths);
        self.by_path.get(first.as_path()).copied()
    }

    pub fn append(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            self.push(path, Marks::default());
        }
    }

    pub fn push_asset(&mut self, asset: AssetSummary) {
        self.insert_asset(self.len(), asset);
    }

    pub fn insert_page(&mut self, start: usize, assets: Vec<AssetSummary>) {
        let previous = self.visible.len();
        for (offset, asset) in assets.into_iter().enumerate() {
            self.insert_asset(start + offset, asset);
        }
        // Merge one sorted run, rather than shifting the far rows per item.
        let added = self.visible.len() - previous;
        if added > 0 && previous > 0 && self.visible[previous - 1] > start {
            let position = self.visible[..previous].partition_point(|i| *i < start);
            self.visible[position..].rotate_right(added);
            self.bursts.rebuild(&self.visible);
        }
    }

    fn insert_asset(&mut self, index: usize, asset: AssetSummary) {
        let file = Some(FileInfo::from(&asset));
        self.insert(
            index,
            asset.path,
            Marks {
                file,
                rating: asset.rating.unwrap_or_default(),
                pick: asset.pick_label,
                color: asset.color_label,
                ..Default::default()
            },
        );
    }

    pub fn push(&mut self, path: PathBuf, marks: Marks) {
        self.insert(self.len(), path, marks);
    }

    fn insert(&mut self, index: usize, path: PathBuf, marks: Marks) {
        if self.by_path.contains_key(path.as_path()) {
            return;
        }
        let path: Arc<Path> = path.into();
        self.names.push_at(index, name(&path).to_lowercase());
        self.by_path.insert(Arc::clone(&path), index);
        self.files.push_at(index, path);
        self.marks.push_at(index, marks);
        if self.prefix == index {
            self.prefix += 1;
            while self.prefix < self.len() && self.loaded(self.prefix) {
                self.prefix += 1;
            }
        }
        if self.matches(index) {
            self.visible.push(index);
            self.bursts.append(index);
        }
    }

    pub fn filtered(&self) -> bool {
        !self.hidden.is_empty() || !self.query.is_empty() || self.filters != Filters::default()
    }

    fn matches(&self, i: usize) -> bool {
        !self.retired(i)
            && !self.hidden.contains(self.path(i))
            && (self.indexed || self.matches_local(i))
    }
    fn matches_local(&self, i: usize) -> bool {
        let file = &self.names[i];
        (self.needle.is_empty() || file.contains(&self.needle))
            && self.filters.accepts(&self.marks[i], file, &self.parents)
    }

    fn mark_matches_changed(&mut self, first: usize) {
        self.matches_changed_from = Some(self.matches_changed_from.unwrap_or(first).min(first));
    }

    pub fn filter(&mut self, query: String) {
        self.mark_matches_changed(0);
        self.revision += 1;
        self.needle = crate::browsing::search::split(&query).0.to_lowercase();
        self.query = query;
        self.bursts.invalidate();
        self.visible = self.indices().filter(|&i| self.matches(i)).collect();
    }

    pub fn refresh_match(&mut self, i: usize) {
        self.refresh_matches([i]);
    }

    /// Merge a batch once. A single change still uses the original in-place
    /// insert/remove path. Preserve the stable photo indices and selection.
    pub fn refresh_matches(&mut self, indices: impl IntoIterator<Item = usize>) {
        let mut changed = Vec::new();
        let check_membership = self.filters.depends_on_marks();
        for i in indices {
            self.revision += 1;
            if check_membership && self.visible.binary_search(&i).is_ok() != self.matches(i) {
                changed.push(i);
            }
        }
        if changed.is_empty() {
            return;
        }
        self.bursts.invalidate();
        changed.sort_unstable();
        changed.dedup();
        self.mark_matches_changed(changed[0]);
        let start = self.visible.partition_point(|&i| i < changed[0]);
        let end = self
            .visible
            .partition_point(|&i| i <= changed[changed.len() - 1]);
        if changed.len() == 1 {
            if start == end {
                self.visible.insert(start, changed[0]);
            } else {
                self.visible.remove(start);
            }
            return;
        }
        // Each changed photo toggles membership. Copy only the affected span.
        let mut merged = Vec::with_capacity(end - start + changed.len());
        let mut old = self.visible[start..end].iter().copied().peekable();
        for i in changed {
            while let Some(index) = old.next_if(|&index| index < i) {
                merged.push(index);
            }
            if old.next_if_eq(&i).is_none() {
                merged.push(i);
            }
        }
        merged.extend(old);
        self.visible.splice(start..end, merged);
    }

    pub fn project(&mut self, value: &MetadataProjection) {
        if let Some(i) = self.apply_projection(value) {
            self.refresh_match(i);
        }
    }

    pub fn apply_projection(&mut self, value: &MetadataProjection) -> Option<usize> {
        let i = self.index(&value.path)?;
        (value.status == ResourceLoadStatus::Ready
            && self.marks[i].apply_ready(
                value.state_revision,
                value.rating,
                value.pick_label,
                value.color_label.as_deref().map(Cow::Borrowed),
            ))
        .then_some(i)
    }

    pub fn path(&self, index: usize) -> &Path {
        &self.files[index]
    }

    pub fn current(&self) -> Option<&Path> {
        self.selected.map(|i| self.path(i))
    }

    pub fn position(&self) -> Option<usize> {
        self.selected
            .and_then(|i| self.visible.binary_search(&i).ok())
    }

    // Keep speculative metadata small even when many full images are requested.
    pub fn detail_neighbors(&self, grid: bool, backward: bool, count: usize) -> Vec<PathBuf> {
        let (order, pos) = if grid {
            (self.tiles(), self.tile_position())
        } else {
            (self.visible.as_slice(), self.position())
        };
        let Some(pos) = pos else { return Vec::new() };
        let direction = if backward { -1 } else { 1 };
        (1..=count.min(2))
            .map_while(|step| {
                let delta = direction * step as isize;
                if grid && self.bursts.enabled {
                    order.get(pos.checked_add_signed(delta)?).copied()
                } else {
                    self.neighbor(delta)
                }
            })
            .map(|i| self.path(i).to_owned())
            .collect()
    }

    pub fn snapshot_range(&self, viewport: std::ops::Range<usize>) -> std::ops::Range<usize> {
        self.visible.partition_point(|&i| i < viewport.start)
            ..self.visible.partition_point(|&i| i < viewport.end)
    }

    pub fn neighbor(&self, delta: isize) -> Option<usize> {
        let Some(pos) = self.position() else {
            return self.visible.first().copied();
        };
        let target = *self.visible.get(pos.checked_add_signed(delta)?)?;
        if self.prefix < self.len()
            && !self.filtered()
            && self.selected?.checked_add_signed(delta) != Some(target)
        {
            return None;
        }
        Some(target)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Panel {
    Sidebar,
    Inspector,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Layout {
    pub show_person_tags: bool,
    pub tag_order: crate::inspector::management::TagOrder,
    pub guide: crate::shell::guidance::Guide,
    pub folder_order: crate::browsing::directory::Order,
    pub folder_drag: bool,
    pub tag_tree: bool,
    pub sidebar: bool,
    pub auto_updates: bool,
    pub chinese: bool,
    pub focus_boxes: bool,
    pub wheel_zoom: bool,
    pub auto_hide: bool,
    pub video_controls_auto_hide: bool,
    pub video_controls_opacity: u8,
    #[serde(skip)]
    pub navigator_hidden: bool,
    #[serde(skip)]
    pub navigator_corner: crate::loupe::Corner,
    pub filmstrip_height: f32,
    pub sensitivity: u16,
    pub grid_metadata: bool,
    pub loupe_metadata: bool,
    pub sharpen: bool,
    pub prefetch: usize,
    pub thumb_size: usize,
    pub portrait: bool,
    pub sort: oxy_core::contracts::AssetSort,
    pub direction: oxy_core::contracts::SortDirection,
    pub font_percent: u16,
    pub density: crate::ui::tokens::Density,
    pub inspector: bool,
    left: f32,
    right: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            tag_order: Default::default(),
            show_person_tags: false,
            guide: Default::default(),
            folder_order: Default::default(),
            folder_drag: false,
            tag_tree: false,
            sidebar: true,
            auto_updates: true,
            chinese: true,
            focus_boxes: false,
            wheel_zoom: true,
            sensitivity: 200,
            auto_hide: false,
            video_controls_auto_hide: true,
            video_controls_opacity: 80,
            navigator_hidden: false,
            navigator_corner: Default::default(),
            filmstrip_height: crate::ui::theme::FILMSTRIP,
            grid_metadata: true,
            loupe_metadata: true,
            sharpen: oxy_core::resources::service::LoupeOptions::default().display_sharpening,
            prefetch: oxy_core::resources::neighbors::DEFAULT_COUNT,
            thumb_size: 1,
            portrait: false,
            sort: Default::default(),
            direction: Default::default(),
            font_percent: 100,
            density: Default::default(),
            inspector: true,
            left: 240.,
            right: 266.,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Columns {
    pub left: f32,
    pub right: f32,
    pub center: f32,
}

impl Layout {
    pub fn validated(mut self) -> Self {
        self.sensitivity = ((self.sensitivity.clamp(50, 400) + 12) / 25) * 25;
        self.filmstrip_height = self.filmstrip_height.clamp(84., 300.);
        self.prefetch = self.prefetch.min(oxy_core::resources::neighbors::MAX_COUNT);
        self.thumb_size = self.thumb_size.min(3);
        self.font_percent = self.font_percent.clamp(80, 175);
        self.video_controls_opacity = self.video_controls_opacity.clamp(10, 100);
        self.left = self.left.clamp(168., 420.);
        self.right = self.right.clamp(220., 480.);
        self
    }
    // Preserve the user's preferred width when a temporary resize hides a panel.
    pub fn columns(&self, width: f32) -> Columns {
        let show_right = self.inspector && width > 900.;
        let reserve = 360. + if show_right { 220. } else { 0. };
        let max_left = if width <= 700. { width * 0.35 } else { 420. };
        let left = if self.sidebar {
            self.left.min(max_left).min((width - reserve).max(0.))
        } else {
            0.
        };
        let right = if show_right {
            self.right.min(width - left - 360.)
        } else {
            0.
        };
        Columns {
            left,
            right,
            center: width - left - right,
        }
    }

    pub fn adjust_size(&mut self, panel: Option<Panel>, key: &str) -> bool {
        let (value, min, max, default, step) = match panel {
            Some(Panel::Sidebar) => (&mut self.left, 168., 420., 240., 8.),
            Some(Panel::Inspector) => (&mut self.right, 220., 480., 266., -8.),
            None => (&mut self.filmstrip_height, 84., 300., 116., -8.),
        };
        let next = match key {
            "reset" => default,
            "home" => min,
            "end" => max,
            "left" if panel.is_some() => *value - step,
            "right" if panel.is_some() => *value + step,
            "up" if panel.is_none() => *value - step,
            "down" if panel.is_none() => *value + step,
            _ => return false,
        };
        *value = next.clamp(min, max);
        true
    }
    pub fn resize(&mut self, panel: Panel, width: f32, x: f32) {
        match panel {
            Panel::Sidebar => self.left = x.clamp(168., 420.),
            Panel::Inspector => self.right = (width - x).clamp(220., 480.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn video_controls_default_to_auto_hide_in_existing_workspaces() {
        let mut layout: Layout = serde_json::from_str("{}").unwrap();
        assert!(layout.video_controls_auto_hide);
        assert_eq!(layout.video_controls_opacity, 80);
        layout.video_controls_auto_hide = false;
        layout.video_controls_opacity = 63;
        let saved = serde_json::to_value(layout).unwrap();
        assert_eq!(saved["videoControlsAutoHide"], false);
        assert_eq!(saved["videoControlsOpacity"], 63);
        let mut restored: Layout = serde_json::from_value(saved).unwrap();
        assert!(!restored.video_controls_auto_hide);
        assert_eq!(restored.video_controls_opacity, 63);
        restored.video_controls_opacity = 0;
        assert_eq!(restored.validated().video_controls_opacity, 10);
        restored.video_controls_opacity = 110;
        assert_eq!(restored.validated().video_controls_opacity, 100);
    }

    #[test]
    fn legacy_tile_setting_does_not_override_display_preferences() {
        let layout: Layout =
            serde_json::from_str(r#"{"nativeTiles":false,"sharpen":false}"#).unwrap();
        assert!(!layout.sharpen);
        assert!(
            serde_json::to_value(layout)
                .unwrap()
                .get("nativeTiles")
                .is_none()
        );
    }

    #[test]
    fn committed_deletion_preserves_grid_and_loupe_indices_across_filters() {
        let mut s = Session::default();
        s.add(
            ["a.jpg", "b.jpg", "c.jpg", "d.jpg"]
                .map(PathBuf::from)
                .to_vec(),
        );
        s.hide_pending(&["a.jpg".into(), "c.jpg".into()]);
        s.selected = Some(1);
        let revision = s.revision;
        assert_eq!(s.retire_hidden(Path::new("a.jpg")), Some(0));
        assert_eq!(s.retire_hidden(Path::new("b.jpg")), None);
        assert_eq!(s.revision, revision);
        assert_eq!(s.position(), Some(0));
        assert_eq!(s.tiles(), [1, 3]);
        assert_eq!(s.neighbor(1), Some(3));
        assert_eq!(s.index(Path::new("a.jpg")), None);
        s.hidden.remove(Path::new("c.jpg"));
        s.filter("jpg".into());
        assert_eq!(s.visible, [1, 2, 3]);
        assert_eq!(s.current(), Some(Path::new("b.jpg")));
        s.append(vec!["a.jpg".into()]);
        assert_eq!(s.visible, [1, 2, 3, 4]);
        assert_eq!(s.index(Path::new("a.jpg")), Some(4));
    }

    #[test]
    fn undo_one_photo_respects_other_deletions_and_the_current_filter() {
        let mut s = Session::default();
        s.add(
            ["a.jpg", "b.png", "c.jpg", "d.jpg"]
                .map(PathBuf::from)
                .to_vec(),
        );
        let b = ["b.png".into()];
        let c = ["c.jpg".into()];
        s.hide_pending(&b);
        s.hide_pending(&c);
        assert_eq!(s.visible, [0, 3]);
        s.restore_pending(&c);
        assert_eq!(s.visible, [0, 2, 3]);
        s.filter("jpg".into());
        s.restore_pending(&b);
        assert_eq!(s.visible, [0, 2, 3]);
        s.filter(String::new());
        assert_eq!(s.visible, [0, 1, 2, 3]);
    }

    #[test]
    fn full_neighbors_follow_the_shared_display_traces() {
        use oxy_core::resources::neighbors::{self, Admission};
        use oxy_media::types::AssetKind;

        #[derive(serde::Deserialize)]
        struct Trace {
            name: String,
            files: Vec<Option<PathBuf>>,
            current: PathBuf,
            filter: Option<String>,
            backward: Option<bool>,
            ready: Option<bool>,
            expected: Vec<PathBuf>,
            gpui: Option<Vec<PathBuf>>,
        }
        let cases: Vec<Trace> =
            serde_json::from_str(include_str!("../../../tests/shared/full-neighbors.json"))
                .unwrap();
        for case in cases {
            let mut session = Session::default();
            // Slots store each loaded block contiguously. Place the hole
            // at the last position before the next block starts.
            let start = case
                .files
                .iter()
                .position(Option::is_none)
                .map_or(0, |gap| slots::FIRST_PAGE - gap - 1);
            session.append(
                (0..start)
                    .map(|i| format!("prefix-{i}.jpg").into())
                    .collect(),
            );
            for (i, file) in case.files.into_iter().enumerate() {
                if let Some(path) = file {
                    session.insert(start + i, path, Marks::default());
                }
            }
            if let Some(filter) = case.filter {
                session.filter(filter);
            }
            session.selected = session.index(&case.current);
            assert!(session.position().is_some());
            let paths: Vec<_> = neighbors::offsets(
                case.ready.unwrap_or(true),
                case.backward.unwrap_or(false),
                neighbors::DEFAULT_COUNT,
            )
            .map_while(|delta| session.neighbor(delta))
            .map(|i| session.path(i).to_owned())
            .filter(|path| {
                let kind = AssetKind::from_path(path).unwrap();
                neighbors::admission(kind, 0, None, usize::MAX, 0) != Admission::Skip
            })
            .collect();
            assert_eq!(paths, case.gpui.unwrap_or(case.expected), "{}", case.name);
        }
    }

    #[test]
    fn detail_preload_respects_filtered_order_direction_and_limit() {
        let mut session = Session::default();
        session.add(["a", "hidden", "b", "c", "d"].map(PathBuf::from).to_vec());
        session.hidden.insert("hidden".into());
        session.filter(String::new());
        session.selected = Some(0);
        assert_eq!(
            session.detail_neighbors(true, false, 20),
            [PathBuf::from("b"), PathBuf::from("c")]
        );
        assert!(session.detail_neighbors(true, true, 2).is_empty());
        assert!(session.detail_neighbors(false, false, 0).is_empty());
        session.selected = Some(2);
        assert_eq!(
            session.detail_neighbors(false, true, 2),
            [PathBuf::from("a")]
        );
    }

    #[test]
    fn resize_keys_respect_edge_direction_limits_and_reset() {
        let mut l = Layout::default();
        l.adjust_size(Some(Panel::Inspector), "left");
        assert_eq!(l.right, 274.);
        l.adjust_size(None, "up");
        assert_eq!(l.filmstrip_height, 124.);
        l.adjust_size(None, "end");
        l.adjust_size(None, "up");
        assert_eq!(l.filmstrip_height, 300.);
        l.adjust_size(None, "reset");
        assert_eq!(l.filmstrip_height, 116.);
    }
    #[test]
    fn panels_yield_to_canvas_then_recover() {
        let mut layout = Layout::default();
        let initial = layout.columns(1200.);
        assert_eq!((initial.left, initial.right), (240., 266.));
        layout.resize(Panel::Sidebar, 1400., 700.);
        layout.resize(Panel::Inspector, 1400., 10.);
        for width in [560., 700., 701., 899., 900., 901., 1000., 1400.] {
            let cols = layout.columns(width);
            assert!(cols.center >= 360.);
            assert_eq!(cols.right > 0., width > 900.);
            if width <= 700. {
                assert!(cols.left <= width * 0.35);
            }
        }
        let wide = layout.columns(1400.);
        assert_eq!((wide.left, wide.right), (420., 480.));
        layout.sidebar = false;
        layout.inspector = false;
        assert_eq!(layout.columns(1200.).center, 1200.);
    }
    #[test]
    fn duplicate_ready_summary_keeps_selection_revision_and_filter() {
        let mut s = Session::default();
        s.selected = s.add(vec!["a.jpg".into()]);
        s.filters.minimum = 3;
        s.filter(String::new());
        let mut ready = MetadataProjection {
            path: "a.jpg".into(),
            source_revision: "source".into(),
            state_revision: 3,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            rating: Some(5),
            color_label: Some("red".into()),
            pick_label: Some(PickLabel::Accepted),
            error: None,
        };
        s.project(&ready);
        assert_eq!(s.visible, [0]);
        let revision = s.revision;
        let duplicate = s.apply_projection(&ready);
        s.refresh_matches(duplicate);
        ready.state_revision += 1;
        s.project(&ready);
        assert_eq!(s.marks[0].revision, 4);
        assert_eq!(s.revision, revision);
        assert_eq!(s.visible, [0]);

        ready.state_revision -= 1;
        ready.rating = None;
        s.project(&ready);
        assert_eq!(s.visible, [0]);
        ready.state_revision += 1;
        ready.rating = Some(5);
        ready.pick_label = None;
        s.project(&ready);
        assert!(s.marks[0].pick.is_none());
        ready.color_label = None;
        s.project(&ready);
        assert!(s.marks[0].color.is_none());
        ready.rating = None;
        s.project(&ready);
        assert!(s.visible.is_empty());
        assert_eq!(s.selected, Some(0));
    }

    #[test]
    fn batch_matches_equal_full_filter_with_duplicate_updates_and_selection() {
        let mut s = Session::default();
        s.add((0..100).map(|i| format!("{i}.jpg").into()).collect());
        s.filters.minimum = 3;
        for i in (0..100).step_by(2) {
            s.marks[i].rating = 3;
        }
        s.filter(String::new());
        s.selected = Some(26);
        for changes in [
            vec![97, 15, 9, 12, 15, 24, 0],
            vec![26],
            vec![26, 26],
            vec![1, 3, 5],
        ] {
            for &i in &changes {
                s.marks[i].rating = 5 - s.marks[i].rating;
            }
            s.refresh_matches(changes);
            assert_eq!(s.selected, Some(26));
            let incremental = s.visible.clone();
            s.filter(String::new());
            assert_eq!(incremental, s.visible);
        }
    }

    #[test]
    fn tag_filter_matches_children_and_combines_with_filename() {
        let mut s = Session::default();
        s.add(vec!["a.jpg".into(), "aa.jpg".into(), "b.jpg".into()]);
        s.parents.insert(2, 1);
        s.parents.insert(3, 2);
        s.marks[0].tags = vec![3, 4];
        s.marks[1].tags = vec![2];
        s.marks[2].tags = vec![4];
        s.filters.tags = vec![1, 4];
        s.filter("a #海".into());
        assert_eq!(s.visible, [0]);
        s.filters.any = true;
        s.filter("a".into());
        assert_eq!(s.visible, [0, 1]);
        s.filter(String::new());
        assert_eq!(s.visible, [0, 1, 2]);
    }

    #[test]
    fn path_filters_keep_combined_mark_rules_active() {
        let mut filters = Filters {
            videos_only: true,
            ..Default::default()
        };
        assert!(!filters.depends_on_marks());
        filters.tags.push(7);
        assert!(filters.depends_on_marks());

        let mut filters = Filters {
            extension: Some("jpg".into()),
            ..Default::default()
        };
        assert!(!filters.depends_on_marks());
        filters.minimum = 3;
        assert!(filters.depends_on_marks());
    }

    #[test]
    fn video_filter_accepts_mixed_containers_and_preserves_order() {
        let mut s = Session::default();
        for file in ["a.MOV", "b.ARW", "c.webm", "d.mkv.jpg"] {
            s.push(file.into(), Marks::default());
        }
        s.filters.videos_only = true;
        s.filter(String::new());
        assert_eq!(s.visible, [0, 2]);
        s.filters.videos_only = false;
        s.filter(String::new());
        assert_eq!(s.visible, [0, 1, 2, 3]);
    }

    #[test]
    fn filtering_keeps_identity_and_navigation_never_wraps() {
        let mut session = Session::default();
        let first = session.add(vec![
            "a/海.JPG".into(),
            "b/two.arw".into(),
            "b/海.jpg".into(),
            "a/海.JPG".into(),
        ]);
        assert_eq!(first, Some(0));
        session.selected = Some(1);
        assert_eq!(session.neighbor(1), Some(2));
        session.filter("海.j".into());
        assert_eq!(session.visible, [0, 2]);
        assert_eq!(session.current().unwrap(), Path::new("b/two.arw"));
        session.selected = session.neighbor(1);
        assert_eq!(session.neighbor(-1), None);
        assert_eq!(session.neighbor(1), Some(2));
        session.filter("missing".into());
        assert_eq!(session.neighbor(1), None);
        assert_eq!(session.add(vec!["b/海.jpg".into()]), Some(2));
        assert_eq!(session.visible.len(), 3);
        session.filter("海".into());
        session.append(vec![
            "c/海.jpg".into(),
            "c/four.jpg".into(),
            "a/海.JPG".into(),
        ]);
        assert_eq!(session.visible, [0, 2, 3]);
        assert_eq!(session.current().unwrap(), Path::new("a/海.JPG"));
    }
}
