//! UI-only session. No catalog scanning or persistent library changes.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use oxy_core::contracts::{MetadataProjection, PickLabel, ResourceLoadStatus};

#[derive(Default)]
pub struct Marks {
    pub rating: u8,
    pub pick: Option<PickLabel>,
    pub color: Option<String>,
    pub tags: Vec<i64>,
    pub revision: u64,
}

#[derive(Default, PartialEq)]
pub struct Filters {
    pub minimum: u8,
    pub pick: Option<PickLabel>,
    pub color: Option<&'static str>,
    pub tag: Option<i64>,
    pub extension: Option<String>,
}

impl Filters {
    fn accepts(&self, marks: &Marks, file: &str) -> bool {
        marks.rating >= self.minimum
            && self.pick.is_none_or(|p| marks.pick == Some(p))
            && self.color.is_none_or(|c| {
                marks
                    .color
                    .as_ref()
                    .is_some_and(|v| v.eq_ignore_ascii_case(c))
            })
            && self.tag.is_none_or(|id| marks.tags.contains(&id))
            && self
                .extension
                .as_ref()
                .is_none_or(|ext| file.rsplit_once('.').is_some_and(|(_, e)| e == ext))
    }
}

#[derive(Default)]
pub struct Session {
    files: Vec<Arc<Path>>,
    by_path: HashMap<Arc<Path>, usize>,
    names: Vec<String>,
    pub marks: Vec<Marks>,
    pub filters: Filters,
    needle: String,
    pub visible: Vec<usize>,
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
        self.files.len()
    }
    pub fn index(&self, path: &Path) -> Option<usize> {
        self.by_path.get(path).copied()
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

    pub fn push(&mut self, path: PathBuf, marks: Marks) {
        if self.by_path.contains_key(path.as_path()) {
            return;
        }
        let index = self.files.len();
        let path: Arc<Path> = path.into();
        self.names.push(name(&path).to_lowercase());
        self.by_path.insert(Arc::clone(&path), index);
        self.files.push(path);
        self.marks.push(marks);
        if self.matches(index) {
            self.visible.push(index);
        }
    }

    pub fn filtered(&self) -> bool {
        !self.query.is_empty() || self.filters != Filters::default()
    }

    fn matches(&self, i: usize) -> bool {
        let file = &self.names[i];
        (self.needle.is_empty() || file.contains(&self.needle))
            && self.filters.accepts(&self.marks[i], file)
    }

    pub fn filter(&mut self, query: String) {
        self.needle = query.to_lowercase();
        self.query = query;
        self.visible = (0..self.len()).filter(|&i| self.matches(i)).collect();
    }

    pub fn refresh_match(&mut self, i: usize) {
        if self.filters == Filters::default() {
            return;
        }
        match (self.visible.binary_search(&i), self.matches(i)) {
            (Ok(pos), false) => {
                self.visible.remove(pos);
            }
            (Err(pos), true) => self.visible.insert(pos, i),
            _ => {}
        }
    }

    pub fn project(&mut self, value: &MetadataProjection) {
        let Some(i) = self.index(&value.path) else {
            return;
        };
        let marks = &mut self.marks[i];
        if value.status != ResourceLoadStatus::Ready || marks.revision > value.state_revision {
            return;
        }
        marks.revision = value.state_revision;
        marks.rating = value.rating.unwrap_or_default();
        marks.pick = value.pick_label;
        marks.color.clone_from(&value.color_label);
        self.refresh_match(i);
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

    pub fn neighbor(&self, delta: isize) -> Option<usize> {
        let Some(pos) = self.position() else {
            return self.visible.first().copied();
        };
        self.visible.get(pos.checked_add_signed(delta)?).copied()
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
    pub sidebar: bool,
    pub inspector: bool,
    left: f32,
    right: f32,
    #[serde(skip)]
    pub drag: Option<Panel>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar: true,
            inspector: true,
            left: 240.,
            right: 266.,
            drag: None,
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

    pub fn resize(&mut self, width: f32, x: f32) {
        match self.drag {
            Some(Panel::Sidebar) => self.left = x.clamp(168., 420.),
            Some(Panel::Inspector) => self.right = (width - x).clamp(220., 480.),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panels_yield_to_canvas_then_recover() {
        let mut layout = Layout::default();
        let initial = layout.columns(1200.);
        assert_eq!((initial.left, initial.right), (240., 266.));
        layout.drag = Some(Panel::Sidebar);
        layout.resize(1400., 700.);
        layout.drag = Some(Panel::Inspector);
        layout.resize(1400., 10.);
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
