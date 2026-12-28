//! Exercise the real Loupe and its CPU pixel owners without a display.
//! Synthetic frame delivery must never be mixed with window budgets.
use crate::{
    Viewer,
    app::{profile::Profile, services::Services},
    loupe::probe::ZoomProbe,
};
use gpui::{HeadlessAppContext, RenderImage, prelude::*, px, size};
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

fn unique_bytes() -> impl FnMut(&RenderImage) -> usize {
    let mut seen = HashSet::new();
    move |image| {
        if seen.insert(image.id) {
            image.as_bytes(0).unwrap().len()
        } else {
            0
        }
    }
}

fn sample(view: &Viewer) {
    let mut bytes = unique_bytes();
    let photo = view.photo.as_ref().map_or(0, |p| bytes(&p.image));
    let interim = view.loupe.interim.as_deref().map_or(0, &mut bytes);
    let tiles: usize = view.loupe.tiles.iter().map(|t| bytes(&t.image)).sum();
    let grid: usize = view
        .grid
        .images
        .values()
        .flatten()
        .map(|t| bytes(&t.image))
        .sum();
    let (recent, neighbors) = view.services.warm.retained_bytes();
    println!(
        "offscreen={} recent={recent} neighbors={neighbors} grid={grid} photo={photo} tiles={tiles} interim={interim}",
        view.count
    );
}

pub(crate) fn run(paths: VecDeque<PathBuf>, rapid: bool) -> Result<(), String> {
    if paths.is_empty()
        || paths
            .iter()
            .any(|p| oxy_media::video::is_video_candidate(p))
    {
        return Err("Expected photo paths for offscreen replay".into());
    }
    let paths = paths
        .into_iter()
        .map(std::path::absolute)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let profile = Profile::new(true)?;
    let (app, events) = oxy_core::OxyApp::open(profile.paths())?;
    let app = Arc::new(app);
    let result: Result<(), String> = (|| {
        let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0)?;
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(gpui_kit::assets::AllAssets),
            gpui_platform::current_headless_renderer,
        );
        cx.update(crate::ui::theme::init);
        cx.update(crate::shell::actions::install);
        let mut model = None;
        let win = cx
            .open_window(size(px(1040.), px(640.)), |window, cx| {
                let entity = cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    let mut v = Viewer::new(services, Default::default(), focus, cx);
                    v.grid.shown = false;
                    v.paths = paths.iter().skip(1).cloned().collect();
                    v.zoom_probe = Some(ZoomProbe::new(rapid));
                    v.add(paths.clone(), cx);
                    v
                });
                model = Some(entity.clone());
                cx.new(|cx| gpui_kit::base::Root::new(entity, window, cx))
            })
            .map_err(|e| e.to_string())?;
        let model = model.unwrap();
        let period = Duration::from_secs_f64(1. / 60.);
        let mut first = true;
        loop {
            let start = Instant::now();
            if !first {
                cx.advance_clock(period);
                cx.run_until_parked();
            }
            let done = cx
                .update_window(win.into(), |_, window, cx| {
                    if !first {
                        window.draw(cx).clear(cx);
                        window.simulate_next_frame(cx);
                    }
                    model.update(cx, |v, cx| {
                        let index = v.session.selected.ok_or("Lost selection")?;
                        if v.count == 0
                            || v.count + v.paths.len() != paths.len()
                            || v.session.path(index) != paths[v.count - 1]
                        {
                            return Err("Unexpected photo in replay".to_string());
                        }
                        sample(v);
                        v.step_zoom(window, cx)
                    })
                })
                .map_err(|e| e.to_string())??;
            if done {
                break;
            }
            first = false;
            std::thread::sleep(period.saturating_sub(start.elapsed()));
        }
        Ok(())
    })();
    let joined = app.shutdown(Duration::from_secs(3));
    if let Some(trace) = app.queue_diagnostics.preview_trace() {
        eprint!("{trace}");
    }
    result?;
    if !joined {
        return Err("Offscreen replay shutdown timed out".into());
    }
    let stats = app.media_resources.stats();
    if stats.ui_leased != 0 || stats.read_leased != 0 {
        return Err(format!(
            "Unreleased UI or read leases: {}/{}",
            stats.ui_leased, stats.read_leased
        ));
    }
    println!("offscreen_finished={} leases=0 reads=0", paths.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_drawables_count_once_per_sample_even_across_owners() {
        let image = || {
            Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(3, 5),
            )]))
        };
        let photo = image();
        let grid = Arc::clone(&photo);
        let mut bytes = unique_bytes();
        assert_eq!(bytes(&photo), 60);
        assert_eq!(bytes(&grid), 0);
        assert_eq!(bytes(&image()), 60);
        assert_eq!(unique_bytes()(&grid), 60);
    }
}
