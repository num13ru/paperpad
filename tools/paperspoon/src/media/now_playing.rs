//! One-shot macOS Now Playing acquisition isolated from PaperSpoon state.
//!
//! `NowPlayingPerl` does not synchronously join or kill its stream child on
//! `Drop`. PaperSpoon therefore runs each acquisition in a short-lived process
//! group and terminates that whole group after receiving one rendered frame.

use paper_protocol::Gray8Frame;

pub use crate::now_playing_renderer::NowPlayingSnapshot;

pub const HELPER_ARGUMENT: &str = "--now-playing-helper";

#[cfg(target_os = "macos")]
const MAX_METADATA_CHARS: usize = 512;
#[cfg(target_os = "macos")]
const MAX_ARTWORK_BYTES: usize = 256 * 1024 * 1024;
#[cfg(target_os = "macos")]
const INITIAL_SNAPSHOT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
#[cfg(target_os = "macos")]
const ARTWORK_GRACE_PERIOD: std::time::Duration = std::time::Duration::from_millis(400);
#[cfg(target_os = "macos")]
const HELPER_RESPONSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);
const HELPER_MAGIC: [u8; 4] = *b"PNP1";
const HELPER_HEADER_LEN: usize = 9;
const HELPER_ERROR_LIMIT: usize = 64 * 1024;
const HELPER_TIMING_ENV: &str = "PAPERSPOON_NOW_PLAYING_TIMING";

/// Acquire and render through an isolated helper whose process group includes
/// the Perl adapter. This function returns only after that group is gone.
#[cfg(target_os = "macos")]
pub fn load_now_playing_frame(width: u16, height: u16) -> Result<Gray8Frame, String> {
    use std::sync::mpsc;

    // Validate protocol dimensions and payload cap before launching MediaRemote.
    let expected_pixels = crate::gray_renderer::GrayCanvas::new(width, height)?
        .pixels()
        .len();

    let (mut child, diagnostics) = spawn_snapshot_helper(width, height)?;
    let (response_tx, response_rx) = mpsc::sync_channel(1);
    let reader_result = child
        .stdout
        .take()
        .ok_or_else(|| "Now Playing helper stdout was not captured".to_string())
        .and_then(|stdout| {
            std::thread::Builder::new()
                .name("paperspoon-now-playing-response".to_string())
                .spawn(move || {
                    let _ = response_tx.send(read_helper_response(stdout, expected_pixels));
                })
                .map_err(|error| format!("failed to start Now Playing response reader: {error}"))
        });
    let reader = match reader_result {
        Ok(reader) => reader,
        Err(error) => {
            terminate_process_group(&mut child)?;
            return Err(error);
        }
    };

    let response = response_rx
        .recv_timeout(HELPER_RESPONSE_TIMEOUT)
        .map_err(response_error);
    let cleanup = terminate_process_group(&mut child);
    if let Some(file) = diagnostics {
        log_helper_diagnostics(file);
    }
    let reader_result = reader.join();
    cleanup?;
    if reader_result.is_err() && response.is_ok() {
        return Err("Now Playing response reader panicked".to_string());
    }
    let pixels = response??;
    Gray8Frame::new(width, height, pixels)
        .map_err(|error| format!("failed to build Now Playing Gray8 frame: {error}"))
}

#[cfg(not(target_os = "macos"))]
pub fn load_now_playing_frame(_width: u16, _height: u16) -> Result<Gray8Frame, String> {
    Err("Now Playing snapshots are supported only on macOS".to_string())
}

#[cfg(target_os = "macos")]
fn spawn_snapshot_helper(
    width: u16,
    height: u16,
) -> Result<(std::process::Child, Option<std::fs::File>), String> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let executable = std::env::current_exe()
        .map_err(|error| format!("failed to locate PaperSpoon executable: {error}"))?;
    let (diagnostics, stderr) = if std::env::var_os(HELPER_TIMING_ENV).is_some() {
        let file = tempfile::tempfile()
            .map_err(|error| format!("capture Now Playing diagnostics: {error}"))?;
        let stderr = file
            .try_clone()
            .map_err(|error| format!("clone Now Playing diagnostics: {error}"))?;
        (Some(file), Stdio::from(stderr))
    } else {
        (None, Stdio::null())
    };
    let child = Command::new(executable)
        .arg(HELPER_ARGUMENT)
        .arg(width.to_string())
        .arg(height.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .process_group(0)
        .spawn()
        .map_err(|error| format!("failed to start Now Playing helper: {error}"))?;
    Ok((child, diagnostics))
}

#[cfg(any(target_os = "macos", test))]
fn read_helper_response(
    mut reader: impl std::io::Read,
    expected_pixels: usize,
) -> Result<Vec<u8>, String> {
    let mut header = [0_u8; HELPER_HEADER_LEN];
    reader
        .read_exact(&mut header)
        .map_err(|error| format!("failed to read Now Playing helper header: {error}"))?;
    let (status, length) = decode_helper_header(header, expected_pixels)?;

    let mut payload = Vec::new();
    payload
        .try_reserve_exact(length)
        .map_err(|error| format!("failed to allocate Now Playing helper response: {error}"))?;
    payload.resize(length, 0);
    reader
        .read_exact(&mut payload)
        .map_err(|error| format!("failed to read Now Playing helper payload: {error}"))?;
    decode_helper_payload(status, payload)
}

#[cfg(target_os = "macos")]
fn log_helper_diagnostics(mut file: std::fs::File) {
    use std::io::{Read, Seek};

    let mut bytes = Vec::new();
    match file
        .rewind()
        .and_then(|()| file.take(16 * 1024).read_to_end(&mut bytes))
    {
        Ok(_) => {
            for line in String::from_utf8_lossy(&bytes).lines() {
                crate::operator_log::error!("{line}");
            }
        }
        Err(error) => crate::operator_log::error!("reading Now Playing diagnostics: {error}"),
    }
}

/// Internal helper entry point. The parent intentionally terminates this
/// process group after reading the response, which also stops the Perl child.
pub fn run_helper(width: u16, height: u16) -> ! {
    run_helper_response(acquire_snapshot(), width, height)
}

/// Deterministic snapshot entry point used only by the host preview example.
#[doc(hidden)]
pub fn run_preview_helper(width: u16, height: u16) -> ! {
    run_helper_response(
        Ok(NowPlayingSnapshot {
            title: "Café Музыка e\u{301}".to_string(),
            artist: Some("Pinned Inter preview".to_string()),
            album: Some("PaperSpoon typography".to_string()),
            is_playing: Some(true),
            elapsed_time: Some(83.0),
            duration: Some(257.0),
            bundle_id: Some("org.paperspoon.preview".to_string()),
            bundle_name: Some("PaperSpoon Preview".to_string()),
            artwork: None,
        }),
        width,
        height,
    )
}

fn run_helper_response(snapshot: Result<NowPlayingSnapshot, String>, width: u16, height: u16) -> ! {
    use std::io::Write;

    let response = snapshot.and_then(|snapshot| {
        let initialization_started = std::time::Instant::now();
        let mut renderer = crate::now_playing_renderer::NowPlayingRenderer::new()?;
        let initialization_elapsed = initialization_started.elapsed();
        let rendering_started = std::time::Instant::now();
        let frame = renderer.render(&snapshot, width, height)?;
        if std::env::var_os(HELPER_TIMING_ENV).is_some() {
            eprintln!(
                "paperspoon Now Playing typography: init_us={} render_us={}",
                initialization_elapsed.as_micros(),
                rendering_started.elapsed().as_micros()
            );
        }
        Ok(frame)
    });
    let (status, payload) = match response {
        Ok(frame) => (0_u8, frame.pixels().to_vec()),
        Err(error) => (1_u8, bounded_error_bytes(&error)),
    };
    let length = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(&HELPER_MAGIC);
    let _ = stdout.write_all(&[status]);
    let _ = stdout.write_all(&length.to_be_bytes());
    let _ = stdout.write_all(&payload);
    let _ = stdout.flush();

    // Keep the group alive until the parent has consumed the complete response
    // and can terminate both this process and the adapter deterministically.
    loop {
        std::thread::park();
    }
}

#[cfg(target_os = "macos")]
fn acquire_snapshot() -> Result<NowPlayingSnapshot, String> {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::time::{Duration, Instant};

    use media_remote::NowPlayingPerl;

    let provider = catch_unwind(AssertUnwindSafe(NowPlayingPerl::new))
        .map_err(|_| "MediaRemote adapter failed to initialize".to_string())?;
    let started = Instant::now();
    let initial_deadline = started + INITIAL_SNAPSHOT_TIMEOUT;
    let overall_deadline = initial_deadline + ARTWORK_GRACE_PERIOD;
    let mut artwork_deadline = None;
    let mut best = None;

    loop {
        let candidate = {
            let info = provider.get_info();
            info.as_ref().and_then(snapshot_from_info)
        };
        if let Some(candidate) = candidate {
            if candidate.artwork.is_some() {
                return Ok(candidate);
            }
            best = Some(candidate);
            artwork_deadline.get_or_insert_with(|| {
                (Instant::now() + ARTWORK_GRACE_PERIOD).min(overall_deadline)
            });
        }

        let now = Instant::now();
        if artwork_deadline.is_some_and(|deadline| now >= deadline) {
            return best.ok_or_else(|| "no usable Now Playing metadata arrived".to_string());
        }
        if now >= initial_deadline && best.is_none() {
            return Err("no usable Now Playing state arrived before the 2s deadline".to_string());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(not(target_os = "macos"))]
fn acquire_snapshot() -> Result<NowPlayingSnapshot, String> {
    Err("frame nowplaying is supported only on macOS".to_string())
}

#[cfg(target_os = "macos")]
fn snapshot_from_info(info: &media_remote::NowPlayingInfo) -> Option<NowPlayingSnapshot> {
    let title = bounded_required(info.title.as_deref())?;
    let artwork = info.album_cover.as_ref().and_then(|artwork| {
        (artwork.as_bytes().len() <= MAX_ARTWORK_BYTES).then(|| artwork.clone())
    });
    Some(NowPlayingSnapshot {
        title,
        artist: bounded_optional(info.artist.as_deref()),
        album: bounded_optional(info.album.as_deref()),
        is_playing: info.is_playing,
        elapsed_time: info.elapsed_time,
        duration: info.duration,
        bundle_id: bounded_optional(info.bundle_id.as_deref()),
        bundle_name: bounded_optional(info.bundle_name.as_deref()),
        artwork,
    })
}

#[cfg(target_os = "macos")]
fn bounded_required(value: Option<&str>) -> Option<String> {
    bounded_optional(value).filter(|value| !value.is_empty())
}

#[cfg(target_os = "macos")]
fn bounded_optional(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(MAX_METADATA_CHARS).collect())
}

fn decode_helper_header(
    header: [u8; HELPER_HEADER_LEN],
    expected_pixels: usize,
) -> Result<(u8, usize), String> {
    if header[..4] != HELPER_MAGIC {
        return Err("Now Playing helper returned an invalid response magic".to_string());
    }
    let status = header[4];
    let length = u32::from_be_bytes(header[5..9].try_into().expect("four length bytes")) as usize;
    match status {
        0 if length == expected_pixels => Ok((status, length)),
        0 => Err(format!(
            "Now Playing helper returned {length} pixels; expected {expected_pixels}"
        )),
        1 if length <= HELPER_ERROR_LIMIT => Ok((status, length)),
        1 => Err("Now Playing helper error response exceeds size limit".to_string()),
        _ => Err(format!(
            "Now Playing helper returned invalid status {status}"
        )),
    }
}

fn decode_helper_payload(status: u8, payload: Vec<u8>) -> Result<Vec<u8>, String> {
    if status == 0 {
        return Ok(payload);
    }
    let message = String::from_utf8(payload)
        .map_err(|_| "Now Playing helper returned a non-UTF-8 error".to_string())?;
    Err(message)
}

fn bounded_error_bytes(error: &str) -> Vec<u8> {
    let mut output = String::new();
    for character in error.chars() {
        if output.len() + character.len_utf8() > HELPER_ERROR_LIMIT {
            break;
        }
        output.push(character);
    }
    output.into_bytes()
}

#[cfg(target_os = "macos")]
fn response_error(error: std::sync::mpsc::RecvTimeoutError) -> String {
    use std::sync::mpsc::RecvTimeoutError::*;
    match error {
        Timeout => "Now Playing acquisition timed out before a usable snapshot arrived".to_string(),
        Disconnected => "Now Playing helper response reader stopped unexpectedly".to_string(),
    }
}

#[cfg(target_os = "macos")]
fn terminate_process_group(child: &mut std::process::Child) -> Result<(), String> {
    use std::time::{Duration, Instant};

    let process_group = i32::try_from(child.id())
        .map_err(|_| "Now Playing helper process id does not fit i32".to_string())?;
    signal_process_group(process_group, "TERM")?;
    let deadline = Instant::now() + Duration::from_millis(250);
    let mut child_reaped = false;
    while Instant::now() < deadline {
        if child
            .try_wait()
            .map_err(|error| format!("failed to inspect Now Playing helper: {error}"))?
            .is_some()
        {
            child_reaped = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !child_reaped {
        signal_process_group(process_group, "KILL")?;
        child
            .wait()
            .map_err(|error| format!("failed to reap Now Playing helper: {error}"))?;
    }

    // Once the group leader is reaped, any remaining group member is the Perl
    // adapter (or one of its descendants), not a zombie helper.
    if process_group_exists(process_group)? {
        signal_process_group(process_group, "KILL")?;
    }

    wait_for_group_exit(process_group)
}

#[cfg(target_os = "macos")]
fn wait_for_group_exit(process_group: i32) -> Result<(), String> {
    use std::time::{Duration, Instant};
    let gone_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < gone_deadline && process_group_exists(process_group)? {
        std::thread::sleep(Duration::from_millis(10));
    }
    if process_group_exists(process_group)? {
        return Err("Now Playing helper process group did not terminate".to_string());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn signal_process_group(process_group: i32, signal: &str) -> Result<(), String> {
    // Separate argv entries avoid a shell; the validated negative id targets
    // only the dedicated group created for this helper.
    let output = std::process::Command::new("/bin/kill")
        .arg(format!("-{signal}"))
        .arg("--")
        .arg(format!("-{process_group}"))
        .output()
        .map_err(|error| format!("failed to launch /bin/kill for helper group: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !process_group_exists(process_group)? {
        Ok(())
    } else {
        Err(format!(
            "failed to signal Now Playing helper group with {signal}: {}",
            stderr.trim()
        ))
    }
}

#[cfg(target_os = "macos")]
fn process_group_exists(process_group: i32) -> Result<bool, String> {
    use std::io;
    // SAFETY: Signal 0 performs an existence/permission check only.
    let result = unsafe { libc::kill(-process_group, 0) };
    if result == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ESRCH) => Ok(false),
        Some(libc::EPERM) => Ok(true),
        _ => Err(format!(
            "failed to inspect Now Playing helper group: {error}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_protocol_requires_exact_bounded_payloads() {
        let mut header = [0_u8; HELPER_HEADER_LEN];
        header[..4].copy_from_slice(&HELPER_MAGIC);
        header[4] = 0;
        header[5..].copy_from_slice(&8_u32.to_be_bytes());
        assert_eq!(decode_helper_header(header, 8), Ok((0, 8)));
        assert!(decode_helper_header(header, 7).is_err());

        header[4] = 1;
        header[5..].copy_from_slice(&12_u32.to_be_bytes());
        assert_eq!(decode_helper_header(header, 8), Ok((1, 12)));
        assert_eq!(
            decode_helper_payload(1, b"adapter error".to_vec()),
            Err("adapter error".to_string())
        );
    }

    #[test]
    fn helper_response_requires_complete_header_and_payload() {
        let mut header = [0_u8; HELPER_HEADER_LEN];
        header[..4].copy_from_slice(&HELPER_MAGIC);
        header[5..].copy_from_slice(&4_u32.to_be_bytes());
        assert!(
            read_helper_response(&header[..HELPER_HEADER_LEN - 1], 4)
                .unwrap_err()
                .starts_with("failed to read Now Playing helper header")
        );

        let mut response = header.to_vec();
        response.extend_from_slice(&[1, 2, 3]);
        assert!(
            read_helper_response(response.as_slice(), 4)
                .unwrap_err()
                .starts_with("failed to read Now Playing helper payload")
        );
        response.push(4);
        assert_eq!(
            read_helper_response(response.as_slice(), 4),
            Ok(vec![1, 2, 3, 4])
        );
    }

    #[test]
    fn helper_errors_are_utf8_and_bounded() {
        let error = "x".repeat(HELPER_ERROR_LIMIT + 100);
        let bytes = bounded_error_bytes(&error);
        assert_eq!(bytes.len(), HELPER_ERROR_LIMIT);
        assert!(String::from_utf8(bytes).is_ok());
    }
}
