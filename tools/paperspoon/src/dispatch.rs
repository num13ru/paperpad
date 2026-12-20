//! Shared operator command dispatch.

use std::io;
use std::sync::{Arc, mpsc};

use paper_protocol::PixelFormat;
use paperspoon::application_ui::ApplicationUi;
use paperspoon::operator_log;

use crate::live_now_playing::LiveNowPlaying;
use crate::session::frame_sender::{ApplicationSend, FrameSender};
use crate::session::server::FrameTarget;
use crate::video::Video;
use paperspoon::operator::{LiveCommand, OperatorCommand, VideoCommand};
use paperspoon::operator_log::append_host_log_record;

/// Forward one action line to Hammerspoon via `open -g hammerspoon://`.
/// The action id is passed as a query parameter (`?action=<id>`); Hammerspoon's
/// urlevent handler receives it in the params table. No sockets, no ports,
/// no file polling.
pub(crate) fn forward_url(
    action_id: &str,
    trace: Option<paper_protocol::V2PointerTrace>,
) -> io::Result<()> {
    let trace_query = trace
        .map(|trace| {
            format!(
                "&session={}&trace={}&origin_mono_us={}",
                trace.session_id(),
                trace.trace_id(),
                trace.origin_mono_us()
            )
        })
        .unwrap_or_default();
    let mut launch = std::process::Command::new("open");
    launch.arg("-g").arg(format!(
        "hammerspoon://paperpad?action={action_id}{trace_query}"
    ));
    let output = launch
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("could not spawn open: {e}")))?;
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        operator_log::info!("{line}");
    }
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        operator_log::error!("{line}");
    }
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "open exited with {}",
            output.status
        )));
    }
    Ok(())
}

pub(crate) struct Operator {
    pub(crate) frame_sender: FrameSender,
    pub(crate) live: Arc<LiveNowPlaying>,
    pub(crate) video: Video,
    pub(crate) application_ui: ApplicationUi,
    pub(crate) application_viewport_tx: mpsc::Sender<Option<(u16, u16)>>,
    pub(crate) log_path: String,
}

impl Operator {
    pub(crate) fn dispatch(
        &mut self,
        command: OperatorCommand,
        target: Option<&FrameTarget>,
    ) -> Result<String, String> {
        let result = self.execute(command, target);
        if let Err(error) = &result {
            operator_log::error!("{error}");
        }
        result
    }

    pub(crate) fn poll_video(&mut self) {
        if let Some(target) = self.video.reap_finished()
            && let Err(error) = self.restore_after_video(&target)
        {
            operator_log::error!("{error}");
        }
    }

    fn restore_after_video(&self, target: &FrameTarget) -> Result<(), String> {
        if self
            .frame_sender
            .frame_target(PixelFormat::Mono1)
            .is_ok_and(|current| target.is_same(&current))
        {
            let viewport = target.viewport();
            if matches!(
                self.frame_sender.send_application_to(
                    &self.application_ui,
                    viewport,
                    Some(target)
                )?,
                ApplicationSend::Sent(_) | ApplicationSend::Unchanged
            ) {
                let _ = self.application_viewport_tx.send(Some(viewport));
            }
        }
        Ok(())
    }

    fn video_command(
        &mut self,
        command: VideoCommand,
        expected: Option<&FrameTarget>,
    ) -> Result<String, String> {
        match command {
            VideoCommand::Play(mode) => {
                let target = expected.ok_or("No negotiated PaperPad connection")?;
                if !self
                    .frame_sender
                    .frame_target(PixelFormat::Mono1)
                    .is_ok_and(|current| target.is_same(&current))
                {
                    return Err("Video requires the current Mono1 viewport".into());
                }
                let stopped_video = self.video.stop().is_some();
                let stopped_live = self.live.stop();
                let started = self.video.start(
                    self.frame_sender.clone(),
                    target.clone(),
                    mode,
                    self.log_path.clone(),
                );
                if started.is_ok() {
                    let _ = self.application_viewport_tx.send(None);
                } else if stopped_video || stopped_live {
                    self.restore_after_video(target)?;
                }
                started
            }
            VideoCommand::PauseResume => self.video.pause_resume(),
            VideoCommand::Stop => {
                if let Some(target) = self.video.stop() {
                    self.restore_after_video(&target)?;
                }
                Ok(self.video.status())
            }
            VideoCommand::Status => Ok(self.video.status()),
        }
    }

    fn execute(
        &mut self,
        command: OperatorCommand,
        expected: Option<&FrameTarget>,
    ) -> Result<String, String> {
        if let OperatorCommand::Video(command) = command {
            return self.video_command(command, expected);
        }
        self.prepare_command(&command, expected)?;
        let starting_live = matches!(command, OperatorCommand::LiveNowPlaying(LiveCommand::Start));
        let stopped_video =
            if starting_live || !matches!(command, OperatorCommand::LiveNowPlaying(_)) {
                self.video.stop()
            } else {
                None
            };
        let outcome = self.send_command(command, expected);
        if (outcome.is_err()
            || (starting_live && self.frame_sender.frame_target(PixelFormat::Gray8).is_err()))
            && let Some(target) = stopped_video
        {
            self.restore_after_video(&target)?;
        }
        outcome
    }

    fn prepare_command(
        &self,
        command: &OperatorCommand,
        expected: Option<&FrameTarget>,
    ) -> Result<(), String> {
        let format = match command {
            OperatorCommand::Frame(frame) => Some(frame.pixel_format()),
            OperatorCommand::Jpeg(_) | OperatorCommand::NowPlaying => Some(PixelFormat::Gray8),
            OperatorCommand::ApplicationFrame { .. } => Some(PixelFormat::Mono1),
            OperatorCommand::LiveNowPlaying(_) => None,
            OperatorCommand::Video(_) => unreachable!("video command handled above"),
        };
        if let Some(format) = format {
            let expected = expected.ok_or("No negotiated PaperPad connection")?;
            if !self
                .frame_sender
                .frame_target(format)
                .is_ok_and(|target| expected.is_same(&target))
            {
                return Err(
                    "PaperPad connection or viewport changed before the command could run".into(),
                );
            }
            self.live.stop();
        }
        Ok(())
    }

    fn send_command(
        &self,
        command: OperatorCommand,
        expected: Option<&FrameTarget>,
    ) -> Result<String, String> {
        match command {
            OperatorCommand::Video(_) => unreachable!("video command handled above"),
            OperatorCommand::LiveNowPlaying(command) => self.dispatch_live(expected, command),
            OperatorCommand::Frame(frame) => self.send_diagnostic(frame, expected),
            OperatorCommand::Jpeg(path) => self.send_jpeg(&path, expected),
            OperatorCommand::NowPlaying => self.send_now_playing(expected),
            OperatorCommand::ApplicationFrame { width, height } => {
                self.send_application(expected, width, height)
            }
        }
    }

    fn log_frame(&self, record: &str) {
        if self.application_viewport_tx.send(None).is_err() {
            operator_log::error!("application viewport tracker stopped");
        }
        operator_log::info!("{record}");
        append_host_log_record(&self.log_path, record);
    }

    fn send_diagnostic(
        &self,
        frame: paperspoon::operator::DiagnosticFrame,
        expected: Option<&FrameTarget>,
    ) -> Result<String, String> {
        match self.frame_sender.send_diagnostic_to(frame, expected) {
            Ok(Some(sent)) => {
                let (width, height) = frame.dimensions();
                let record = format!(
                    "sent diagnostic frame id={} pattern={} width={width} height={height} \
                         bytes={} encode_us={} socket_write_us={} source=tui",
                    sent.frame_id,
                    frame.pattern_name(),
                    sent.encoded_len,
                    sent.encode_elapsed.as_micros(),
                    sent.socket_write_elapsed.as_micros()
                );
                self.log_frame(&record);
                Ok(format!("Sent diagnostic frame {}", sent.frame_id))
            }
            Ok(None) => Err("frame not sent: no PaperPad connected".into()),
            Err(error) => Err(format!("frame command error: {error}")),
        }
    }

    fn send_jpeg(
        &self,
        path: &std::path::Path,
        expected: Option<&FrameTarget>,
    ) -> Result<String, String> {
        match self.frame_sender.send_jpeg_to(path, expected) {
            Ok(Some(jpeg)) => {
                let sent = jpeg.sent;
                let record = format!(
                    "sent JPEG frame id={} path={} width={} height={} \
                         bytes={} encode_us={} socket_write_us={} source=tui",
                    sent.frame_id,
                    path.display(),
                    jpeg.viewport.0,
                    jpeg.viewport.1,
                    sent.encoded_len,
                    sent.encode_elapsed.as_micros(),
                    sent.socket_write_elapsed.as_micros()
                );
                self.log_frame(&record);
                Ok(format!("Sent JPEG frame {}", sent.frame_id))
            }
            Ok(None) => Err("JPEG frame not sent: no PaperPad connected".into()),
            Err(error) => Err(format!("JPEG frame command error: {error}")),
        }
    }

    fn send_now_playing(&self, expected: Option<&FrameTarget>) -> Result<String, String> {
        match self.frame_sender.send_now_playing(expected) {
            Ok(Some(now_playing)) => {
                let sent = now_playing.sent;
                let record = format!(
                    "sent Now Playing frame id={} width={} height={} \
                         bytes={} encode_us={} socket_write_us={} source=tui",
                    sent.frame_id,
                    now_playing.viewport.0,
                    now_playing.viewport.1,
                    sent.encoded_len,
                    sent.encode_elapsed.as_micros(),
                    sent.socket_write_elapsed.as_micros()
                );
                self.log_frame(&record);
                Ok(format!("Sent Now Playing frame {}", sent.frame_id))
            }
            Ok(None) => Err("Now Playing frame not sent: no PaperPad connected".into()),
            Err(error) => Err(format!("Now Playing frame error: {error}")),
        }
    }

    fn dispatch_live(
        &self,
        expected: Option<&FrameTarget>,
        command: LiveCommand,
    ) -> Result<String, String> {
        let Self {
            live,
            frame_sender,
            application_ui,
            application_viewport_tx,
            ..
        } = self;
        let command_error = |error| format!("Now Playing command: {error}");
        match command {
            LiveCommand::Start => live
                .start()
                .map(|()| {
                    if live.connection_changed() {
                        let _ = application_viewport_tx.send(None);
                    }
                    let status = live.status();
                    operator_log::info!("{status}");
                    status
                })
                .map_err(command_error),
            LiveCommand::Stop => {
                let mut restore_error = None;
                if live.stop()
                    && let Some(target) = expected
                    && frame_sender
                        .frame_target(PixelFormat::Mono1)
                        .is_ok_and(|current| target.is_same(&current))
                {
                    let viewport = target.viewport();
                    match frame_sender.send_application_to(application_ui, viewport, expected) {
                        Ok(ApplicationSend::Sent(_) | ApplicationSend::Unchanged) => {
                            let _ = application_viewport_tx.send(Some(viewport));
                        }
                        Ok(ApplicationSend::NoConnection) => {}
                        Err(error) => {
                            restore_error =
                                Some(format!("applying grid after Now Playing stop: {error}"));
                        }
                    }
                }
                let status = live.status();
                operator_log::info!("{status}");
                restore_error.map_or(Ok(status), Err)
            }
            LiveCommand::Status => {
                let status = live.status();
                operator_log::info!("{status}");
                Ok(status)
            }
            LiveCommand::Refresh => live
                .refresh()
                .map(|()| "Now Playing refresh queued".into())
                .map_err(command_error),
            LiveCommand::Fake(change) => live
                .fake(change)
                .map(|()| "Test provider change queued".into())
                .map_err(command_error),
        }
    }

    fn send_application(
        &self,
        expected: Option<&FrameTarget>,
        width: u16,
        height: u16,
    ) -> Result<String, String> {
        let Self {
            frame_sender,
            application_ui,
            application_viewport_tx,
            log_path,
            ..
        } = self;
        match frame_sender.send_application_to(application_ui, (width, height), expected) {
            Ok(ApplicationSend::Sent(sent)) => {
                if application_viewport_tx.send(Some((width, height))).is_err() {
                    operator_log::error!("application viewport tracker stopped");
                }
                let record = format!(
                    "sent application frame id={} width={width} height={height} \
                             bytes={} encode_us={} socket_write_us={} source=tui",
                    sent.frame_id,
                    sent.encoded_len,
                    sent.encode_elapsed.as_micros(),
                    sent.socket_write_elapsed.as_micros()
                );
                operator_log::info!("{record}");
                append_host_log_record(log_path, &record);
                Ok(format!("Sent application frame {}", sent.frame_id))
            }
            Ok(ApplicationSend::Unchanged) => {
                let record = format!(
                    "application frame skipped unchanged width={width} height={height} source=tui"
                );
                operator_log::info!("{record}");
                append_host_log_record(log_path, &record);
                Ok("Application frame unchanged".into())
            }
            Ok(ApplicationSend::NoConnection) => {
                Err("application frame not sent: no PaperPad connected".into())
            }
            Err(error) => Err(format!("ui command error: {error}")),
        }
    }
}
