use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use paper_protocol::V2_MAX_PAYLOAD_LEN;

use super::Rotation;

const STDERR_LIMIT: u64 = 8192;

pub(super) struct Decoder {
    child: Child,
    frames: Option<Receiver<io::Result<Vec<u8>>>>,
    reader: Option<JoinHandle<()>>,
    stderr: Option<JoinHandle<io::Result<Vec<u8>>>>,
}

impl Decoder {
    pub(super) fn start(
        path: &Path,
        fps: u8,
        size: (u16, u16),
        rotation: Rotation,
    ) -> Result<Self, String> {
        Self::spawn(Path::new("ffmpeg"), path, fps, size, rotation)
    }

    fn spawn(
        executable: &Path,
        path: &Path,
        fps: u8,
        (w, h): (u16, u16),
        rotation: Rotation,
    ) -> Result<Self, String> {
        let frame_len = usize::from(w) * usize::from(h);
        // Full-width Gray8 decoding uses the existing framebuffer byte limit
        // so a large negotiated viewport cannot inflate the decode queue.
        if !(1..=V2_MAX_PAYLOAD_LEN).contains(&frame_len) {
            return Err(format!(
                "Video size {w}x{h} exceeds the decoded frame limit"
            ));
        }
        let metadata = path
            .metadata()
            .map_err(|error| format!("Cannot open video {}: {error}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!("Video path is not a file: {}", path.display()));
        }
        let mut child = spawn_ffmpeg(executable, path, fps, w, h, rotation)?;

        let mut stdout = child.stdout.take().expect("piped FFmpeg stdout");
        let mut stderr = child.stderr.take().expect("piped FFmpeg stderr");
        let (tx, frames) = mpsc::sync_channel(1);
        let mut decoder = Self {
            child,
            frames: Some(frames),
            reader: None,
            stderr: None,
        };
        decoder.stderr = Some(
            thread::Builder::new()
                .name("video-stderr".into())
                .spawn(move || {
                    let mut diagnostic = Vec::new();
                    (&mut stderr)
                        .take(STDERR_LIMIT)
                        .read_to_end(&mut diagnostic)?;
                    io::copy(&mut stderr, &mut io::sink())?;
                    Ok(diagnostic)
                })
                .map_err(|error| format!("Cannot drain FFmpeg diagnostics: {error}"))?,
        );
        decoder.reader = Some(
            thread::Builder::new()
                .name("video-frames".into())
                .spawn(move || {
                    loop {
                        match read_frame(&mut stdout, frame_len) {
                            Ok(Some(frame)) => {
                                if tx.send(Ok(frame)).is_err() {
                                    break;
                                }
                            }
                            Ok(None) => break,
                            Err(error) => {
                                let _ = tx.send(Err(error));
                                break;
                            }
                        }
                    }
                })
                .map_err(|error| format!("Cannot read FFmpeg frames: {error}"))?,
        );
        Ok(decoder)
    }

    pub(super) fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<io::Result<Vec<u8>>, mpsc::RecvTimeoutError> {
        self.frames
            .as_ref()
            .expect("running decoder")
            .recv_timeout(timeout)
    }

    pub(super) fn finish(mut self) -> Result<(), String> {
        let status = self
            .child
            .wait()
            .map_err(|error| format!("Cannot wait for FFmpeg: {error}"))?;
        let stderr = self
            .stderr
            .take()
            .expect("running diagnostic reader")
            .join()
            .map_err(|_| "FFmpeg diagnostic reader failed".to_string())?
            .map_err(|error| format!("Cannot read FFmpeg diagnostics: {error}"))?;
        if status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&stderr);
        Err(format!("FFmpeg exited with {status}: {}", stderr.trim()))
    }
}

fn spawn_ffmpeg(
    executable: &Path,
    path: &Path,
    fps: u8,
    w: u16,
    h: u16,
    rotation: Rotation,
) -> Result<Child, String> {
    let transform = match rotation {
        Rotation::None => "",
        Rotation::Clockwise90 => "transpose=clock,",
        Rotation::HalfTurn => "hflip,vflip,",
        Rotation::Clockwise270 => "transpose=cclock,",
    };
    Command::new(executable)
        .args(["-nostdin", "-loglevel", "error", "-xerror", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf"])
        .arg(format!("fps={fps},{transform}scale={w}:{h},format=gray"))
        .args([
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "gray",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!("Cannot start FFmpeg (install ffmpeg and put it on PATH): {error}")
        })
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // Close the bounded queue before joining its producer. Kill FFmpeg to
        // release readers that are blocked in a pipe read.
        self.frames.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(stderr) = self.stderr.take() {
            let _ = stderr.join();
        }
    }
}

fn read_frame(reader: &mut impl Read, len: usize) -> io::Result<Option<Vec<u8>>> {
    let mut pixels = vec![0; len];
    let mut filled = 0;
    while filled < len {
        match reader.read(&mut pixels[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("Truncated FFmpeg frame: read {filled} of {len} bytes"),
                ));
            }
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Some(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ShortReads<'a>(&'a [u8]);

    impl Read for ShortReads<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let len = buf.len().min(2);
            self.0.read(&mut buf[..len])
        }
    }

    #[test]
    fn reads_complete_frames_through_short_reads() {
        let mut bytes = ShortReads(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(read_frame(&mut bytes, 3).unwrap(), Some(vec![1, 2, 3]));
        assert_eq!(read_frame(&mut bytes, 3).unwrap(), Some(vec![4, 5, 6]));
        assert_eq!(read_frame(&mut bytes, 3).unwrap(), None);
    }

    #[test]
    fn partial_final_frame_is_an_error() {
        let error = read_frame(&mut &[1, 2][..], 3).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(error.to_string().contains("2 of 3"));
    }

    #[test]
    fn missing_path_and_executable_have_actionable_errors() {
        let executable = Path::new("./missing-test-ffmpeg");
        let missing = Decoder::spawn(
            executable,
            Path::new("./missing-test-video"),
            8,
            (4, 3),
            Rotation::None,
        );
        assert!(missing.err().unwrap().contains("missing-test-video"));
        let existing = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let missing = Decoder::spawn(executable, &existing, 8, (4, 3), Rotation::None);
        assert!(missing.err().unwrap().contains("put it on PATH"));
    }

    #[test]
    fn rejects_oversized_raw_frames_before_spawning() {
        let result = Decoder::start(Path::new("unused.mp4"), 8, (8192, 6144), Rotation::None);
        assert!(result.err().unwrap().contains("decoded frame limit"));
    }
}
