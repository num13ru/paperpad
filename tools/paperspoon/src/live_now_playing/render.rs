//! Frame pacing, change detection, and presentation for live Now Playing.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use paper_protocol::Gray8Frame;
use paperspoon::now_playing_provider::Playback;
use paperspoon::now_playing_renderer::LiveNowPlayingRenderer;
use paperspoon::operator_log;

use crate::session::frame_sender::FrameSender;

use super::Shared;

pub(super) fn render_loop(shared: &Shared, frames: &FrameSender, interval: Duration) {
    let mut renderer = match LiveNowPlayingRenderer::new() {
        Ok(renderer) => renderer,
        Err(error) => {
            operator_log::error!("Now Playing renderer: {error}");
            return;
        }
    };
    let mut rendered_revision = None;
    let mut next_progress = None;
    let mut output = LiveOutput::default();
    loop {
        let (state, target) = match wait_for_render(shared, rendered_revision, next_progress) {
            Some(value) => value,
            None => return,
        };
        let revision = state.revision;
        let target_revision = state.target_revision;
        let artwork = state.artwork.clone();
        let artwork_revision = state.artwork_revision;
        let pressed = state.contact.pressed_control();
        let playback = state.playback.clone();
        drop(state);
        let started = Instant::now();
        let result = renderer.render(
            target.viewport(),
            &playback,
            artwork.as_deref(),
            artwork_revision,
            pressed,
            started,
        );
        let render_time = started.elapsed();
        rendered_revision = Some(revision);
        next_progress = playback
            .progress_active(started)
            .then(|| started + interval);
        let frame = match result {
            Ok(frame) => frame,
            Err(error) => {
                operator_log::error!("Now Playing frame: {error}");
                continue;
            }
        };
        if shared.cancel.load(Ordering::Relaxed) {
            return;
        }
        if shared.state.lock().expect("Now Playing state").revision != revision {
            output.coalesced += 1;
            continue;
        }
        output.present(
            shared,
            frames,
            (target_revision, &target),
            &playback,
            frame,
            render_time,
        );
    }
}

#[derive(Default)]
struct LiveOutput {
    last_sent: Option<(u64, Gray8Frame)>,
    coalesced: u64,
    unchanged: u64,
}

impl LiveOutput {
    fn present(
        &mut self,
        shared: &Shared,
        frames: &FrameSender,
        (target_revision, target): (u64, &crate::session::server::FrameTarget),
        playback: &Playback,
        frame: Gray8Frame,
        render_time: Duration,
    ) {
        let previous = self
            .last_sent
            .as_ref()
            .filter(|(last_target, _)| *last_target == target_revision);
        if previous.is_some_and(|(_, previous)| previous == &frame) {
            mark_visible(shared, target_revision, playback);
            self.unchanged += 1;
            return;
        }
        let (changed, dirty_area) = previous.map_or(
            (frame.pixels().len(), frame.pixels().len()),
            |(_, previous)| pixel_changes(previous, &frame),
        );
        match frames.send_live_frame(&frame, target, &shared.cancel) {
            Ok(Some(sent)) => {
                mark_visible(shared, target_revision, playback);
                self.last_sent = Some((target_revision, frame));
                shared.log(&format!(
                    "sent live nowplaying frame id={} width={} height={} bytes={} \
                     changed_pixels={} dirty_area={} coalesced={} unchanged={} \
                     render_us={} encode_us={} socket_write_us={}",
                    sent.frame_id,
                    target.viewport().0,
                    target.viewport().1,
                    sent.encoded_len,
                    changed,
                    dirty_area,
                    self.coalesced,
                    self.unchanged,
                    render_time.as_micros(),
                    sent.encode_elapsed.as_micros(),
                    sent.socket_write_elapsed.as_micros(),
                ));
                self.coalesced = 0;
                self.unchanged = 0;
            }
            Ok(None) => {}
            Err(error) => operator_log::error!("Now Playing frame: {error}"),
        }
    }
}

fn wait_for_render(
    shared: &Shared,
    rendered_revision: Option<u64>,
    next_progress: Option<Instant>,
) -> Option<(
    std::sync::MutexGuard<'_, super::State>,
    crate::session::server::FrameTarget,
)> {
    let mut state = shared.state.lock().expect("Now Playing state");
    let target = loop {
        if shared.cancel.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(target) = &state.target {
            if rendered_revision != Some(state.revision) {
                break target.clone();
            }
            if let Some(deadline) = next_progress {
                let now = Instant::now();
                if now >= deadline {
                    break target.clone();
                }
                (state, _) = shared
                    .changed
                    .wait_timeout(state, deadline - now)
                    .expect("Now Playing state");
                continue;
            }
        }
        state = shared.changed.wait(state).expect("Now Playing state");
    };
    Some((state, target))
}

fn pixel_changes(previous: &Gray8Frame, frame: &Gray8Frame) -> (usize, usize) {
    let width = usize::from(frame.width());
    let mut left = width;
    let mut right = 0;
    let mut top = usize::from(frame.height());
    let mut bottom = 0;
    let mut count = 0;
    for (y, (before, after)) in previous
        .pixels()
        .chunks_exact(width)
        .zip(frame.pixels().chunks_exact(width))
        .enumerate()
    {
        if before == after {
            continue;
        }
        top = top.min(y);
        bottom = y + 1;
        for (x, (a, b)) in before.iter().zip(after).enumerate() {
            if a != b {
                count += 1;
                left = left.min(x);
                right = right.max(x + 1);
            }
        }
    }
    (
        count,
        right.saturating_sub(left) * bottom.saturating_sub(top),
    )
}

fn mark_visible(shared: &Shared, target_revision: u64, playback: &Playback) {
    let mut state = shared.state.lock().expect("Now Playing state");
    if state.target_revision == target_revision {
        state.visible_track = playback
            .controllable_track()
            .and_then(|track| track.id.clone());
    }
}
