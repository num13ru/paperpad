//! Host-side decoding and composition of the Bad Apple proof of concept.

mod audio;
mod decoder;
mod picture;
mod playback;

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use paperspoon::operator::VideoMode;
use paperspoon::operator_log::{self, append_host_log_record};

use crate::session::frame_sender::FrameSender;
use crate::session::server::FrameTarget;

use self::decoder::Decoder;
use self::picture::{Conversion, Picture};
use self::playback::{Clock, Playback, Report};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Rotation {
    #[default]
    None,
    Clockwise90,
    HalfTurn,
    Clockwise270,
}

impl Rotation {
    fn parse(value: &str) -> Result<Self, String> {
        match value.parse::<i32>().map(|degrees| degrees.rem_euclid(360)) {
            Ok(0) => Ok(Self::None),
            Ok(90) => Ok(Self::Clockwise90),
            Ok(180) => Ok(Self::HalfTurn),
            Ok(270) => Ok(Self::Clockwise270),
            _ => Err("--video-rotate requires an integer multiple of 90 degrees".into()),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VideoSettings {
    path: PathBuf,
    fps: u8,
    threshold: u8,
    audio: bool,
    full_width: bool,
    rotation: Rotation,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            path: "assets/badapple360p.mp4".into(),
            fps: 8,
            threshold: 128,
            audio: false,
            full_width: false,
            rotation: Rotation::None,
        }
    }
}

impl VideoSettings {
    pub(crate) fn set_option(&mut self, argument: &str) -> Result<(), String> {
        if argument == "--video-audio" {
            self.audio = true;
            return Ok(());
        }
        if argument == "--video-full-width" {
            self.full_width = true;
            return Ok(());
        }
        match argument.split_once('=') {
            Some(("--video-path", path)) if !path.is_empty() => self.path = path.into(),
            Some(("--video-fps", fps)) => {
                self.fps = fps
                    .parse()
                    .ok()
                    .filter(|fps| (1..=30).contains(fps))
                    .ok_or("--video-fps requires an integer from 1 to 30")?;
            }
            Some(("--video-threshold", threshold)) => {
                self.threshold = threshold
                    .parse()
                    .map_err(|_| "--video-threshold requires an integer from 0 to 255")?;
            }
            Some(("--video-rotate", degrees)) => self.rotation = Rotation::parse(degrees)?,
            _ => return Err(format!("Invalid video option: {argument}")),
        }
        Ok(())
    }
}

struct Job {
    target: FrameTarget,
    clock: Arc<Clock>,
    worker: JoinHandle<Report>,
    label: String,
}

pub(crate) struct Video {
    settings: VideoSettings,
    job: Option<Job>,
    last_status: String,
}

impl Video {
    pub(crate) fn new(settings: VideoSettings) -> Self {
        Self {
            settings,
            job: None,
            last_status: "Video idle".into(),
        }
    }

    pub(crate) fn start(
        &mut self,
        sender: FrameSender,
        target: FrameTarget,
        mode: VideoMode,
        log_path: String,
    ) -> Result<String, String> {
        let VideoSettings {
            path,
            fps,
            threshold,
            audio,
            full_width,
            rotation,
        } = &self.settings;
        let picture = Picture::new(target.viewport(), *full_width, *rotation);
        let decoder = Decoder::start(path, *fps, picture.size(), *rotation)?;
        let conversion = Conversion::new(mode, *threshold, picture.size());
        let sound = if *audio { " · Mac audio" } else { "" };
        let label = format!("{fps} FPS · {}{sound}", conversion.label());
        let clock = Arc::new(Clock::default());
        let playback = Playback::new(
            sender,
            target.clone(),
            picture,
            conversion,
            *fps,
            Arc::clone(&clock),
        );
        let audio_path = audio.then(|| path.clone());
        let report_label = label.clone();
        let worker = thread::Builder::new()
            .name("video-playback".into())
            .spawn(move || {
                let record = |message: &str| {
                    operator_log::info!("{message}");
                    append_host_log_record(&log_path, message);
                };
                record(&format!("Video started · {report_label}"));
                playback.run(decoder, audio_path.as_deref(), record)
            })
            .map_err(|error| format!("Cannot start video playback worker: {error}"))?;
        self.job = Some(Job {
            target,
            clock,
            worker,
            label,
        });
        Ok(self.status())
    }

    pub(crate) fn pause_resume(&self) -> Result<String, String> {
        let job = self.job.as_ref().ok_or("No video is playing")?;
        job.clock.toggle_pause();
        Ok(self.status())
    }

    pub(crate) fn status(&self) -> String {
        self.job.as_ref().map_or_else(
            || self.last_status.clone(),
            |job| format!("Video {} · {}", job.clock.status(), job.label),
        )
    }

    pub(crate) fn reap_finished(&mut self) -> Option<FrameTarget> {
        if self
            .job
            .as_ref()
            .is_some_and(|job| job.worker.is_finished())
        {
            self.join()
        } else {
            None
        }
    }

    pub(crate) fn stop(&mut self) -> Option<FrameTarget> {
        self.job.as_ref()?.clock.stop();
        self.join()
    }

    fn join(&mut self) -> Option<FrameTarget> {
        let job = self.job.take()?;
        self.last_status = job.worker.join().map_or_else(
            |_| "Video playback worker failed".into(),
            |report| format!("Video {report} · {}", job.label),
        );
        Some(job.target)
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_width_and_clockwise_rotation() {
        let mut settings = VideoSettings::default();
        assert!(!settings.full_width);
        assert_eq!(settings.rotation, Rotation::None);
        settings.set_option("--video-full-width").unwrap();
        assert!(settings.full_width);

        for (argument, expected) in [
            ("--video-rotate=90", Rotation::Clockwise90),
            ("--video-rotate=180", Rotation::HalfTurn),
            ("--video-rotate=270", Rotation::Clockwise270),
            ("--video-rotate=-90", Rotation::Clockwise270),
            ("--video-rotate=360", Rotation::None),
        ] {
            settings.set_option(argument).unwrap();
            assert_eq!(settings.rotation, expected);
        }
        assert!(settings.set_option("--video-rotate=45").is_err());
        assert!(settings.set_option("--video-rotate=").is_err());
        assert!(settings.set_option("--video-full-width=false").is_err());
    }
}
