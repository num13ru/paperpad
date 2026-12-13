use std::path::Path;
use std::time::Duration;

pub(super) trait AudioClock {
    /// Return the media position and whether the audio track has ended.
    fn sync(&mut self, play: bool) -> Result<(Duration, bool), String>;
}

#[cfg(not(target_os = "macos"))]
pub(super) fn open(_path: &Path) -> Result<Box<dyn AudioClock>, String> {
    Err("--video-audio requires macOS".into())
}

#[cfg(target_os = "macos")]
pub(super) fn open(path: &Path) -> Result<Box<dyn AudioClock>, String> {
    macos::Player::open(path).map(|player| Box::new(player) as Box<dyn AudioClock>)
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::ptr::NonNull;
    use std::time::Instant;

    use objc2::rc::{Allocated, Retained, autoreleasepool};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSError, NSURL};

    use super::{AudioClock, Duration, Path};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    pub(super) struct Player {
        inner: Retained<AnyObject>,
        duration: Duration,
        last_playing_sample: Option<(Instant, Duration)>,
    }

    impl Player {
        pub(super) fn open(path: &Path) -> Result<Self, String> {
            let path = path.canonicalize().map_err(|error| {
                format!("Cannot open video audio from {}: {error}", path.display())
            })?;
            let path = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| "Video audio path contains a null byte")?;

            autoreleasepool(|_| {
                // The URL constructor copies the NUL-terminated file path. The
                // Objective-C calls below use AVAudioPlayer's declared signatures.
                let url = unsafe {
                    NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
                        NonNull::from(path.as_c_str()).cast(),
                        false,
                        None,
                    )
                };
                let player: Allocated<AnyObject> =
                    unsafe { msg_send![class!(AVAudioPlayer), alloc] };
                let inner: Result<Retained<AnyObject>, Retained<NSError>> =
                    unsafe { msg_send![player, initWithContentsOfURL: &*url, error: _] };
                let inner = inner.map_err(|error| {
                    format!("Cannot open video audio: {}", error.localizedDescription())
                })?;
                let duration: f64 = unsafe { msg_send![&*inner, duration] };
                let duration = Duration::try_from_secs_f64(duration)
                    .ok()
                    .filter(|duration| !duration.is_zero())
                    .ok_or("Video has no playable audio duration")?;
                let ready: bool = unsafe { msg_send![&*inner, prepareToPlay] };
                if !ready {
                    return Err("Cannot prepare the macOS audio output".into());
                }
                Ok(Self {
                    inner,
                    duration,
                    last_playing_sample: None,
                })
            })
        }

        fn position(&self) -> Result<Duration, String> {
            let seconds: f64 = unsafe { msg_send![&*self.inner, currentTime] };
            Duration::try_from_secs_f64(seconds)
                .map(|position| position.min(self.duration))
                .map_err(|_| "macOS returned an invalid audio position".into())
        }

        fn ended(&self, now: Instant) -> Result<(Duration, bool), String> {
            let (last_update, position) = self.last_playing_sample.expect("audio started");
            let estimated_position = position + (now - last_update);
            if estimated_position + Duration::from_millis(100) < self.duration {
                return Err("macOS audio stopped before the end of the track".into());
            }
            Ok((self.duration, true))
        }
    }

    impl AudioClock for Player {
        fn sync(&mut self, play: bool) -> Result<(Duration, bool), String> {
            let now = Instant::now();
            if self.last_playing_sample.is_some() {
                let playing: bool = unsafe { msg_send![&*self.inner, isPlaying] };
                if !playing {
                    return self.ended(now);
                }
            }
            if play && self.last_playing_sample.is_none() {
                let playing: bool = unsafe { msg_send![&*self.inner, play] };
                if !playing {
                    return Err("Cannot start or resume playback on the macOS audio output".into());
                }
            }
            if !play && self.last_playing_sample.is_some() {
                let _: () = unsafe { msg_send![&*self.inner, pause] };
            }
            let position = self.position()?;
            self.last_playing_sample = play.then_some((now, position));
            Ok((position, false))
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            let _: () = unsafe { msg_send![&*self.inner, stop] };
        }
    }
}
