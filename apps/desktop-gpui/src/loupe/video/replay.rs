//! One standalone playback and seek between two offscreen zooms.
use super::{Command, Context, Duration, Instant, PathBuf, VideoAction, Viewer, Window};

const TARGET_MS: u64 = 2500;
const MIN_DWELL: Duration = Duration::from_millis(350);

pub(crate) struct Playback {
    start: Instant,
    clip: PathBuf,
    opened: Option<Instant>,
    first: Option<Instant>,
    sought: Option<Instant>,
    advanced: Option<(Instant, u64)>,
}

impl Playback {
    pub(crate) fn new(clip: PathBuf, start: Instant) -> Self {
        Self {
            start,
            clip,
            opened: None,
            first: None,
            sought: None,
            advanced: None,
        }
    }

    pub(crate) fn step(
        &mut self,
        view: &mut Viewer,
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) -> Result<bool, String> {
        let Some(opened) = self.opened else {
            self.opened = Some(Instant::now());
            view.open_video(std::mem::take(&mut self.clip), cx);
            if view.video.is_none() {
                return Err(view
                    .error
                    .clone()
                    .unwrap_or_else(|| "Video did not open".into()));
            }
            return Ok(false);
        };
        let player = view
            .video
            .as_ref()
            .ok_or("Player closed during zoom replay")?
            .read(cx);
        let state = player.session.state()?;
        if opened.elapsed() > Duration::from_secs(10) {
            return Err(format!(
                "Video timed out: dimensions={}x{} position_ms={} duration_ms={} paused={} sought={}",
                state.width,
                state.height,
                state.position_ms,
                state.duration_ms,
                state.paused,
                self.sought.is_some()
            ));
        }
        if state.width == 0 || state.height == 0 {
            return Ok(false);
        }
        let first = *self.first.get_or_insert_with(Instant::now);
        if state.ended {
            return Err("Video ended during zoom replay".into());
        }
        let Some(sought) = self.sought else {
            if state.duration_ms == 0 {
                return Ok(false);
            }
            if state.duration_ms < TARGET_MS + 1000 {
                return Err("Expected a seekable video of at least 3.5 seconds".into());
            }
            self.sought = Some(Instant::now());
            player.session.control(VideoAction::Seek(TARGET_MS))?;
            return Ok(false);
        };
        // The session immediately echoes an accepted target. Only a later
        // status from the new generation can move beyond that target.
        if state.position_ms > TARGET_MS && !state.paused {
            self.advanced
                .get_or_insert_with(|| (Instant::now(), state.position_ms));
        }
        let Some((advanced, position)) = self.advanced else {
            return Ok(false);
        };
        if opened.elapsed() < MIN_DWELL {
            return Ok(false);
        }
        let selected = view.session.selected;
        view.run(&Command::Escape, window, cx);
        if view.video.is_some()
            || view.session.selected != selected
            || !view.zoom
            || !view.loupe.done
        {
            return Err("Did not return to the first completed zoom".into());
        }
        let us = |time: Instant| time.duration_since(self.start).as_micros();
        println!(
            "zoom_video=1 opened_us={} first_us={} seek_us={} advanced_us={} closed_us={} position_ms={position}",
            us(opened),
            us(first),
            us(sought),
            us(advanced),
            us(Instant::now())
        );
        Ok(true)
    }
}
