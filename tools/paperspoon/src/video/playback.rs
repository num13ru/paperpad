use std::path::Path;
use std::sync::{Arc, Mutex, mpsc::RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};
use std::{fmt, io};

use paper_protocol::PixelFormat;

use crate::session::frame_sender::{FrameSender, SentFrame};
use crate::session::server::FrameTarget;

use super::audio::{self, AudioClock};
use super::decoder::Decoder;
use super::picture::{Conversion, Picture};

const TICK: Duration = Duration::from_millis(25);
const SUMMARY_INTERVAL: Duration = Duration::from_secs(30);
const NANOS_PER_SECOND: u64 = 1_000_000_000;

#[derive(Default)]
struct Timeline {
    origin: Option<Instant>,
    elapsed: Duration,
    started: bool,
    paused: bool,
    stopped: bool,
}

impl Timeline {
    fn start(&mut self, now: Instant) {
        self.started = true;
        if !self.paused && !self.stopped {
            self.origin = Some(now);
        }
    }

    fn stop(&mut self, now: Instant) {
        self.elapsed = self.position(now);
        self.origin = None;
        self.stopped = true;
    }

    fn position(&self, now: Instant) -> Duration {
        self.elapsed + self.origin.map_or(Duration::ZERO, |start| now - start)
    }

    fn follow_audio(&mut self, position: Duration, finished: bool, now: Instant) {
        self.elapsed = position;
        self.origin = (finished && !self.paused).then_some(now);
    }

    fn toggle_pause(&mut self, now: Instant) {
        if self.paused {
            self.origin = self.started.then_some(now);
        } else {
            self.elapsed = self.position(now);
            self.origin = None;
        }
        self.paused = !self.paused;
    }

    fn sample(&self, now: Instant) -> Time {
        let elapsed = self.position(now);
        if self.stopped {
            Time::Stopped(elapsed)
        } else if self.paused {
            Time::Paused(elapsed)
        } else if self.started {
            Time::Playing(elapsed)
        } else {
            Time::Loading
        }
    }
}

enum Time {
    Loading,
    Playing(Duration),
    Paused(Duration),
    Stopped(Duration),
}

impl Time {
    fn elapsed(&self) -> Duration {
        match *self {
            Self::Loading => Duration::ZERO,
            Self::Playing(elapsed) | Self::Paused(elapsed) | Self::Stopped(elapsed) => elapsed,
        }
    }
}

#[derive(Default)]
pub(super) struct Clock(Mutex<Timeline>);

impl Clock {
    fn start(&self) {
        self.0.lock().unwrap().start(Instant::now());
    }

    fn sample(&self) -> Time {
        self.0.lock().unwrap().sample(Instant::now())
    }

    fn sample_with_audio(&self, audio: &mut Option<Box<dyn AudioClock>>) -> Result<Time, String> {
        let mut timeline = self.0.lock().unwrap();
        let now = Instant::now();
        let sample = timeline.sample(now);
        let Some(player) = audio else {
            return Ok(sample);
        };
        let play = match sample {
            Time::Playing(_) => true,
            Time::Paused(_) => false,
            Time::Loading | Time::Stopped(_) => return Ok(sample),
        };
        let (position, finished) = player.sync(play)?;
        if finished {
            audio.take();
        }
        timeline.follow_audio(position, finished, now);
        Ok(timeline.sample(now))
    }

    pub(super) fn toggle_pause(&self) {
        self.0.lock().unwrap().toggle_pause(Instant::now());
    }

    pub(super) fn stop(&self) {
        self.0.lock().unwrap().stop(Instant::now());
    }

    pub(super) fn status(&self) -> String {
        let sample = self.sample();
        let label = match sample {
            Time::Loading => "loading",
            Time::Playing(_) => "playing",
            Time::Paused(_) => "paused",
            Time::Stopped(_) => "stopped",
        };
        format!("{label} at {:.1}s", sample.elapsed().as_secs_f64())
    }
}

struct Frame {
    index: u64,
    pixels: Vec<u8>,
}

struct Frames {
    decoder: Option<Decoder>,
    count: u64,
}

impl Frames {
    fn wait_for_end(&self, elapsed: Duration, fps: u8) -> bool {
        if self.decoder.is_some() {
            return false;
        }
        let deadline = frame_deadline(self.count, fps);
        if elapsed >= deadline {
            return true;
        }
        thread::sleep(TICK.min(deadline - elapsed));
        false
    }

    fn read(&mut self, timeout: Duration) -> Result<Option<Frame>, String> {
        let Some(decoder) = &self.decoder else {
            return Ok(None);
        };
        match decoder.recv_timeout(timeout) {
            Ok(Ok(pixels)) => {
                let index = self.count;
                self.count += 1;
                Ok(Some(Frame { index, pixels }))
            }
            Ok(Err(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                let result = self.decoder.take().unwrap().finish();
                Err(match result {
                    Ok(()) => error.to_string(),
                    Err(diagnostic) => format!("{error}. {diagnostic}"),
                })
            }
            Ok(Err(error)) => Err(format!("Cannot read FFmpeg frame: {error}")),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                self.decoder.take().unwrap().finish()?;
                if self.count == 0 {
                    return Err("FFmpeg produced no video frames".into());
                }
                Ok(None)
            }
        }
    }
}

#[derive(Default)]
struct Stats {
    published: u64,
    payload_bytes: u64,
    encode_us: u128,
    write_us: u128,
}

impl Stats {
    fn sent(&mut self, sent: SentFrame) {
        self.published += 1;
        self.payload_bytes += (sent.encoded_len - paper_protocol::V2_HEADER_LEN) as u64;
        self.encode_us += sent.encode_elapsed.as_micros();
        self.write_us += sent.socket_write_elapsed.as_micros();
    }

    fn summary(&self, elapsed: Duration, fps: u8, decoded: u64, pending: bool) -> String {
        let seconds = elapsed.as_secs_f64().max(0.001);
        let published = self.published.max(1);
        format!(
            "video elapsed={seconds:.2}s target_fps={fps} decoded={decoded} decoded_fps={:.2} \
             published={} published_fps={:.2} dropped_frames={} mean_payload_bytes={} \
             mean_encode_us={} mean_write_us={}",
            decoded as f64 / seconds,
            self.published,
            self.published as f64 / seconds,
            decoded.saturating_sub(self.published + u64::from(pending)),
            self.payload_bytes / published,
            self.encode_us / u128::from(published),
            self.write_us / u128::from(published),
        )
    }
}

pub(super) struct Report {
    outcome: Result<&'static str, String>,
    elapsed: Duration,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let elapsed = self.elapsed.as_secs_f64();
        match &self.outcome {
            Ok(reason) => write!(f, "{reason} at {elapsed:.2}s"),
            Err(error) => write!(f, "failed at {elapsed:.2}s: {error}"),
        }
    }
}

pub(super) struct Playback {
    sender: FrameSender,
    target: FrameTarget,
    picture: Picture,
    conversion: Conversion,
    fps: u8,
    clock: Arc<Clock>,
}

impl Playback {
    pub(super) fn new(
        sender: FrameSender,
        target: FrameTarget,
        picture: Picture,
        conversion: Conversion,
        fps: u8,
        clock: Arc<Clock>,
    ) -> Self {
        Self {
            sender,
            target,
            picture,
            conversion,
            fps,
            clock,
        }
    }

    pub(super) fn run(
        self,
        decoder: Decoder,
        audio_path: Option<&Path>,
        record: impl Fn(&str),
    ) -> Report {
        let mut frames = Frames {
            decoder: Some(decoder),
            count: 0,
        };
        let mut stats = Stats::default();
        let outcome = audio_path
            .map(audio::open)
            .transpose()
            .and_then(|mut audio| self.present(&mut frames, &mut stats, &mut audio, &record));
        let elapsed = self.clock.sample().elapsed();
        drop(frames.decoder.take());
        let report = Report { outcome, elapsed };
        record(&format!("Video {report}"));
        record(&stats.summary(elapsed, self.fps, frames.count, false));
        report
    }

    fn next_tick(
        &self,
        frames: &mut Frames,
        pending: &mut Option<Frame>,
        audio: &mut Option<Box<dyn AudioClock>>,
    ) -> Result<Tick, String> {
        loop {
            let sample = self.clock.sample_with_audio(audio)?;
            if matches!(sample, Time::Stopped(_)) {
                return Ok(Tick::End("stopped"));
            }
            if !self
                .sender
                .frame_target(PixelFormat::Mono1)
                .is_ok_and(|current| self.target.is_same(&current))
            {
                return Ok(Tick::End("ended after connection or viewport changed"));
            }
            if matches!(sample, Time::Paused(_)) {
                thread::sleep(TICK);
                continue;
            }
            if pending.is_none() && frames.decoder.is_some() {
                *pending = frames.read(TICK)?;
                if pending.is_some() {
                    if frames.count == 1 {
                        self.clock.start();
                    }
                    continue;
                }
            }
            return Ok(Tick::Present(sample.elapsed()));
        }
    }

    fn present(
        &self,
        frames: &mut Frames,
        stats: &mut Stats,
        audio: &mut Option<Box<dyn AudioClock>>,
        record: &impl Fn(&str),
    ) -> Result<&'static str, String> {
        let mut pending = None;
        let mut next_summary = SUMMARY_INTERVAL;
        loop {
            let elapsed = match self.next_tick(frames, &mut pending, audio)? {
                Tick::End(reason) => return Ok(reason),
                Tick::Present(elapsed) => elapsed,
            };
            if elapsed >= next_summary {
                record(&stats.summary(elapsed, self.fps, frames.count, pending.is_some()));
                next_summary = elapsed + SUMMARY_INTERVAL;
            }
            let Some(frame) = pending.take() else {
                if frames.wait_for_end(elapsed, self.fps) {
                    return Ok("finished");
                }
                continue;
            };
            match self.present_frame(frame, elapsed, audio)? {
                Presentation::Sent(sent) => stats.sent(sent),
                Presentation::Deferred(frame) => pending = Some(frame),
                Presentation::Skipped => {}
                Presentation::Disconnected => return Ok("ended after disconnect"),
            }
        }
    }
    fn present_frame(
        &self,
        frame: Frame,
        elapsed: Duration,
        audio: &mut Option<Box<dyn AudioClock>>,
    ) -> Result<Presentation, String> {
        // Drop obsolete frames without shifting subsequent deadlines.
        let slot = frame_slot(elapsed, self.fps);
        if frame.index < slot {
            return Ok(Presentation::Skipped);
        }
        if frame.index > slot {
            thread::sleep(TICK.min(frame_deadline(slot + 1, self.fps) - elapsed));
            return Ok(Presentation::Deferred(frame));
        }
        let picture = self.picture.compose(&frame.pixels, self.conversion)?;
        match self.clock.sample_with_audio(audio)? {
            Time::Playing(now) if frame_slot(now, self.fps) == slot => {}
            Time::Playing(_) => return Ok(Presentation::Skipped),
            _ => return Ok(Presentation::Deferred(frame)),
        }
        Ok(
            match self.sender.send_video_frame(&picture, &self.target)? {
                Some(sent) => Presentation::Sent(sent),
                None => Presentation::Disconnected,
            },
        )
    }
}

enum Presentation {
    Sent(SentFrame),
    Deferred(Frame),
    Skipped,
    Disconnected,
}

enum Tick {
    End(&'static str),
    Present(Duration),
}

fn frame_slot(position: Duration, fps: u8) -> u64 {
    (position.as_nanos() * u128::from(fps) / u128::from(NANOS_PER_SECOND)) as u64
}

fn frame_deadline(index: u64, fps: u8) -> Duration {
    Duration::from_nanos((index * NANOS_PER_SECOND).div_ceil(u64::from(fps)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_eof_keeps_last_frame_until_its_deadline() {
        let frames = Frames {
            decoder: None,
            count: 3,
        };
        let deadline = frame_deadline(3, 30);
        assert!(!frames.wait_for_end(deadline - Duration::from_nanos(1), 30));
        assert!(frames.wait_for_end(deadline, 30));
        assert!(frames.wait_for_end(deadline + Duration::from_secs(1), 30));
    }

    #[test]
    fn audio_drives_video_slots_through_pause_and_audio_end() {
        struct TestAudio(Duration);

        impl AudioClock for TestAudio {
            fn sync(&mut self, play: bool) -> Result<(Duration, bool), String> {
                if play {
                    self.0 += Duration::from_millis(250);
                }
                Ok((self.0, self.0 == Duration::from_secs(1)))
            }
        }

        let clock = Clock::default();
        let mut audio: Option<Box<dyn AudioClock>> = Some(Box::new(TestAudio(Duration::ZERO)));
        assert!(matches!(
            clock.sample_with_audio(&mut audio).unwrap(),
            Time::Loading
        ));
        clock.start();
        assert_eq!(
            frame_slot(clock.sample_with_audio(&mut audio).unwrap().elapsed(), 8),
            2
        );

        clock.toggle_pause();
        let paused = clock.sample_with_audio(&mut audio).unwrap();
        assert!(matches!(paused, Time::Paused(elapsed) if elapsed == Duration::from_millis(250)));
        clock.toggle_pause();
        assert_eq!(
            frame_slot(clock.sample_with_audio(&mut audio).unwrap().elapsed(), 8),
            4
        );
        assert_eq!(
            frame_slot(clock.sample_with_audio(&mut audio).unwrap().elapsed(), 8),
            6
        );
        assert_eq!(
            frame_slot(clock.sample_with_audio(&mut audio).unwrap().elapsed(), 8),
            8
        );
        assert!(audio.is_none());
        assert!(
            matches!(clock.sample(), Time::Playing(elapsed) if elapsed >= Duration::from_secs(1))
        );
    }

    #[test]
    fn loading_pause_and_stop_leave_the_clock_frozen() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        timeline.toggle_pause(start);
        timeline.start(start + Duration::from_secs(2));
        assert!(matches!(
            timeline.sample(start + Duration::from_secs(4)),
            Time::Paused(Duration::ZERO)
        ));
        timeline.toggle_pause(start + Duration::from_secs(4));
        timeline.stop(start + Duration::from_secs(5));
        let stopped = timeline.sample(start + Duration::from_secs(9));
        assert!(matches!(stopped, Time::Stopped(elapsed) if elapsed == Duration::from_secs(1)));
    }

    #[test]
    fn clock_pauses_and_keeps_absolute_frame_deadlines() {
        let start = Instant::now();
        let mut timeline = Timeline::default();
        timeline.start(start);
        let paused_at = start + Duration::from_millis(125);
        timeline.toggle_pause(paused_at);
        let resumed_at = start + Duration::from_secs(10);
        assert_eq!(frame_slot(timeline.position(resumed_at), 8), 1);
        timeline.toggle_pause(resumed_at);
        assert_eq!(
            frame_slot(timeline.position(resumed_at + Duration::from_secs(1)), 8),
            9
        );
        for fps in [4, 8, 10, 15, 24] {
            for index in 1..220 * u64::from(fps) {
                let when = frame_deadline(index, fps);
                assert_eq!(frame_slot(when - Duration::from_nanos(1), fps), index - 1);
                assert_eq!(frame_slot(when, fps), index);
            }
        }
    }
}
