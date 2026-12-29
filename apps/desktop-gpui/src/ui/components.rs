//! Shared presentation for Kit controls and composed Base primitives.
mod button;
mod field;
mod menu;
mod navigation;
mod panel;
mod typography;

pub use button::*;
pub use field::*;
pub use menu::*;
pub use navigation::*;
pub use panel::*;
pub use typography::*;

use crate::ui::theme::*;
use gpui::{Div, ElementId, div, prelude::*, px};
use gpui_kit::component::{Sizable, Theme, scroll::ScrollableElement};

pub use gpui_kit::assets::IconName::{
    Ellipsis as MORE, FolderOpen as FOLDER, FolderPlus as ADD_FOLDER, Grid3x2 as GRID,
    Image as PHOTO, Keyboard as KEYS, Maximize as EXPAND, Plus as PLUS, Search as FIND,
    Settings as SETTINGS, X as CLEAR,
};

pub fn icon(name: gpui_kit::assets::IconName, edge: f32) -> gpui_kit::component::Icon {
    gpui_kit::component::Icon::new(name)
        .with_size(px(edge))
        .flex_none()
}

pub fn row() -> Div {
    div().flex().items_center().gap(ROW_GAP).min_w_0()
}

/// Match the Kit focus line on Base controls without changing their layout.
pub fn control_focus<S: Styled>(control: S, theme: &Theme) -> S {
    control
        .border_color(theme.ring)
        .shadow(vec![gpui::BoxShadow {
            color: theme.ring.opacity(0.24),
            spread_radius: px(2.),
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(0.),
            inset: false,
        }])
}

/// UniformList owns the viewport. Bind Kit's overlay to the same handle so
/// dragging the thumb and revealing a selection update the same visible rows.
#[track_caller]
pub fn scrollable_list<R: IntoElement>(
    id: impl Into<ElementId>,
    scroll: &gpui::UniformListScrollHandle,
    count: usize,
    render: impl Fn(std::ops::Range<usize>, &mut gpui::Window, &mut gpui::App) -> Vec<R> + 'static,
) -> Div {
    div()
        .relative()
        .child(
            gpui::uniform_list(id, count, render)
                .track_scroll(scroll)
                .size_full(),
        )
        .vertical_scrollbar(scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_focus_keeps_fixed_geometry_across_text_scales() {
        let mut theme = Theme::default();
        for size in [12.8, 16., 28.] {
            theme.font_size = px(size);
            for (editing, focused) in [(false, false), (true, true), (true, false)] {
                let mut field = search_field(&theme, editing, focused);
                let style = field.style();
                assert_eq!(style.size.height, Some(px(30.).into()));
                assert_eq!(style.padding.left, Some(px(10.).into()));
                assert_eq!(style.padding.right, Some(px(7.).into()));
                assert_eq!(style.gap.width, Some(px(7.).into()));
                assert_eq!(
                    style.border_color,
                    Some(if focused { theme.ring } else { theme.border })
                );
                assert_eq!(style.box_shadow.is_some(), focused);
            }
        }
    }

    #[test]
    fn tree_selection_keeps_the_same_hit_target_in_each_density() {
        let theme = Theme::default();
        for (density, height) in [
            (Density::Compact, 26.),
            (Density::Standard, 30.),
            (Density::Comfortable, 34.),
        ] {
            for (selected, enabled) in [(false, true), (true, true), (true, false), (false, false)]
            {
                let mut entry = tree_row(density, 2, selected, enabled, &theme);
                let style = entry.style();
                assert_eq!(style.size.height, Some(px(height).into()));
                assert_eq!(
                    style.background,
                    selected.then(|| theme.sidebar_accent.into())
                );
            }
        }
    }
}
