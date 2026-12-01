//! Host-side decoding and composition of the Bad Apple proof of concept.

mod decoder;
mod picture;
mod playback;

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use paperspoon::operator_log::{self, append_host_log_record};

use crate::session::frame_sender::FrameSender;
use crate::session::server::FrameTarget;

use self::decoder::Decoder;
use self::picture::{Conversion, Picture};
use self::playback::{Clock, Playback, Report};

#[derive(Clone, Debug)]
pub(crate) struct VideoSettings {
    path: PathBuf,
    fps: u8,
    threshold: u8,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            path: "assets/badapple360p.mp4".into(),
            fps: 8,
            threshold: 128,
        }
    }
}

impl VideoSettings {
    pub(crate) fn set_option(&mut self, argument: &str) -> Result<(), String> {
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
        bayer: bool,
        log_path: String,
    ) -> Result<String, String> {
        let VideoSettings {
            path,
            fps,
            threshold,
        } = &self.settings;
        let picture = Picture::new(target.viewport());
        let decoder = Decoder::start(path, *fps, picture.size())?;
        let (conversion, mode) = if bayer {
            (Conversion::Bayer4, "Bayer 4×4".to_owned())
        } else {
            (
                Conversion::Threshold(*threshold),
                format!("threshold {threshold}"),
            )
        };
        let label = format!("{fps} FPS · {mode}");
        let clock = Arc::new(Clock::default());
        let playback = Playback::new(
            sender,
            target.clone(),
            picture,
            conversion,
            *fps,
            Arc::clone(&clock),
        );
        let report_label = label.clone();
        let worker = thread::Builder::new()
            .name("video-playback".into())
            .spawn(move || {
                let record = |message: &str| {
                    operator_log::info!("{message}");
                    append_host_log_record(&log_path, message);
                };
                record(&format!("Video started · {report_label}"));
                playback.run(decoder, record)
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
