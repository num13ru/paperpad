//! Pure Linux evdev Type-B multitouch decoding.
//!
//! Descriptor I/O and capability discovery remain separate so recorded and
//! synthetic event sequences exercise the same state machine.

#![cfg_attr(not(test), allow(dead_code))]

use crate::ui::button::{PRIMARY_BUTTON_DETAIL, PointerEvent, PointerEventKind};
use crate::ui::screen::PhysicalPoint;
#[cfg(target_os = "linux")]
use anyhow::Context;
use anyhow::{Result, ensure};
#[cfg(target_os = "linux")]
use std::fs::{File, OpenOptions};
use std::io;
#[cfg(target_os = "linux")]
use std::io::Read;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, RawFd};
#[cfg(target_os = "linux")]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(target_os = "linux")]
use std::path::PathBuf;

#[cfg(target_os = "linux")]
use super::device::select_touch_device;

pub(crate) const EV_SYN: u16 = 0x00;
pub(crate) const EV_ABS: u16 = 0x03;
pub(crate) const SYN_REPORT: u16 = 0x00;
pub(crate) const SYN_DROPPED: u16 = 0x03;
pub(crate) const ABS_MT_SLOT: u16 = 0x2f;
pub(crate) const ABS_MT_POSITION_X: u16 = 0x35;
pub(crate) const ABS_MT_POSITION_Y: u16 = 0x36;
pub(crate) const ABS_MT_TRACKING_ID: u16 = 0x39;

#[cfg(target_os = "linux")]
const EVENTS_PER_READ: usize = 64;
#[cfg(target_os = "linux")]
const MAX_EVENTS_PER_DRAIN: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AxisRange {
    minimum: i32,
    maximum: i32,
}

impl AxisRange {
    pub(crate) fn new(minimum: i32, maximum: i32) -> Result<Self> {
        ensure!(
            minimum < maximum,
            "evdev axis range must increase: minimum={minimum} maximum={maximum}"
        );
        Ok(Self { minimum, maximum })
    }

    fn normalize(self, value: i32, extent: u16) -> i16 {
        let clamped = value.clamp(self.minimum, self.maximum);
        let offset = i64::from(clamped) - i64::from(self.minimum);
        let span = i64::from(self.maximum) - i64::from(self.minimum);
        let target_max = i64::from(extent - 1);
        let scaled = (offset * target_max + span / 2) / span;
        i16::try_from(scaled).expect("validated physical coordinate extent")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TouchGeometry {
    x: AxisRange,
    y: AxisRange,
    width: u16,
    height: u16,
}

impl TouchGeometry {
    pub(crate) fn new(x: AxisRange, y: AxisRange, width: u16, height: u16) -> Result<Self> {
        ensure!(
            width != 0 && height != 0,
            "touchscreen extent must be nonzero"
        );
        ensure!(
            u32::from(width - 1) <= i16::MAX as u32 && u32::from(height - 1) <= i16::MAX as u32,
            "touchscreen extent exceeds signed physical-coordinate range: {width}x{height}"
        );
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }

    fn normalize(self, raw_x: i32, raw_y: i32) -> PhysicalPoint {
        PhysicalPoint {
            x: self.x.normalize(raw_x, self.width),
            y: self.y.normalize(raw_y, self.height),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DecodedInput {
    Pointer(PointerEvent),
    CancelContact,
}

/// Decoder for the observed PW6 Type-B protocol.
///
/// Slot zero is the primary contact. Other slots are ignored rather than
/// promoted, which keeps one physical contact paired with one PaperPad contact.
pub(crate) struct TypeBDecoder {
    geometry: TouchGeometry,
    current_slot: Option<u16>,
    tracking_id: Option<i32>,
    raw_x: Option<i32>,
    raw_y: Option<i32>,
    last_point: Option<PhysicalPoint>,
    press_emitted: bool,
    release_pending: bool,
    discard_until_report: bool,
}

impl TypeBDecoder {
    pub(crate) fn new(geometry: TouchGeometry) -> Self {
        Self {
            geometry,
            current_slot: Some(0),
            tracking_id: None,
            raw_x: None,
            raw_y: None,
            last_point: None,
            press_emitted: false,
            release_pending: false,
            discard_until_report: false,
        }
    }

    pub(crate) fn feed(&mut self, event_type: u16, code: u16, value: i32) -> Option<DecodedInput> {
        if self.discard_until_report {
            if event_type == EV_SYN && code == SYN_REPORT {
                self.discard_until_report = false;
            }
            return None;
        }

        if event_type == EV_SYN && code == SYN_DROPPED {
            return self.lose_sync();
        }

        self.decode_event(event_type, code, value)
    }

    fn decode_event(&mut self, event_type: u16, code: u16, value: i32) -> Option<DecodedInput> {
        match (event_type, code) {
            (EV_SYN, SYN_REPORT) => self.finish_report(),
            (EV_ABS, ABS_MT_SLOT) => self.select_slot(value),
            (EV_ABS, ABS_MT_TRACKING_ID) if self.current_slot == Some(0) => {
                self.update_tracking(value)
            }
            (EV_ABS, ABS_MT_POSITION_X) if self.current_slot == Some(0) => {
                self.raw_x = Some(value);
                None
            }
            (EV_ABS, ABS_MT_POSITION_Y) if self.current_slot == Some(0) => {
                self.raw_y = Some(value);
                None
            }
            _ => None,
        }
    }

    /// Clear a contact after EOF, read failure, or descriptor disappearance.
    pub(crate) fn disconnect(&mut self) -> Option<DecodedInput> {
        let cancel = self.press_emitted;
        self.reset();
        cancel.then_some(DecodedInput::CancelContact)
    }

    fn select_slot(&mut self, value: i32) -> Option<DecodedInput> {
        match u16::try_from(value) {
            Ok(slot) => {
                self.current_slot = Some(slot);
                None
            }
            Err(_) => self.lose_sync(),
        }
    }

    fn update_tracking(&mut self, value: i32) -> Option<DecodedInput> {
        match value {
            -1 => {
                if self.tracking_id.take().is_some() {
                    self.release_pending = true;
                }
                None
            }
            0.. => {
                if self.tracking_id == Some(value) {
                    return None;
                }
                let cancel = self.press_emitted;
                self.tracking_id = Some(value);
                self.raw_x = None;
                self.raw_y = None;
                self.last_point = None;
                self.press_emitted = false;
                self.release_pending = false;
                cancel.then_some(DecodedInput::CancelContact)
            }
            _ => self.lose_sync(),
        }
    }

    fn finish_report(&mut self) -> Option<DecodedInput> {
        if self.release_pending {
            let release = if self.press_emitted {
                self.current_point()
                    .or(self.last_point)
                    .map(|point| DecodedInput::Pointer(pointer(PointerEventKind::Release, point)))
                    .or(Some(DecodedInput::CancelContact))
            } else {
                None
            };
            self.clear_primary_contact();
            return release;
        }

        self.tracking_id?;

        let point = self.current_point()?;
        self.last_point = Some(point);
        if self.press_emitted {
            return None;
        }
        self.press_emitted = true;
        Some(DecodedInput::Pointer(pointer(
            PointerEventKind::Press,
            point,
        )))
    }

    fn current_point(&self) -> Option<PhysicalPoint> {
        Some(self.geometry.normalize(self.raw_x?, self.raw_y?))
    }

    fn lose_sync(&mut self) -> Option<DecodedInput> {
        let cancel = self.press_emitted;
        self.reset();
        self.discard_until_report = true;
        cancel.then_some(DecodedInput::CancelContact)
    }

    fn clear_primary_contact(&mut self) {
        self.tracking_id = None;
        self.raw_x = None;
        self.raw_y = None;
        self.last_point = None;
        self.press_emitted = false;
        self.release_pending = false;
    }

    fn reset(&mut self) {
        self.current_slot = Some(0);
        self.clear_primary_contact();
        self.discard_until_report = false;
    }
}

/// Nonblocking owner of the capability-selected Type-B touchscreen.
///
/// Benchmark readers remain nonexclusive. The normal runtime requests
/// `EVIOCGRAB`; its caller must release the grab during orderly cleanup.
/// Closing the descriptor remains the kernel fallback.
/// Callers must process every returned decoder outcome in order and honor
/// `EvdevReadError::cancel_contact` before handling or reporting a terminal
/// read failure.
#[cfg(target_os = "linux")]
pub(crate) struct EvdevReader {
    file: File,
    path: PathBuf,
    decoder: TypeBDecoder,
    bytes: Vec<u8>,
    grabbed: bool,
}

#[cfg(target_os = "linux")]
impl EvdevReader {
    pub(crate) fn open_exclusive(screen_size: (u16, u16)) -> Result<Self> {
        let selected = select_touch_device()?;
        let (x, y) = selected.multitouch_axes.with_context(|| {
            format!(
                "selected direct touchscreen {} does not expose Type-B multitouch axes",
                selected.path.display()
            )
        })?;
        let geometry = TouchGeometry::new(
            AxisRange::new(x.minimum, x.maximum)?,
            AxisRange::new(y.minimum, y.maximum)?,
            screen_size.0,
            screen_size.1,
        )?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&selected.path)
            .with_context(|| {
                format!(
                    "open selected touchscreen {} nonblocking",
                    selected.path.display()
                )
            })?;
        set_exclusive_grab(&file, true).with_context(|| {
            format!(
                "request EVIOCGRAB for selected touchscreen {}",
                selected.path.display()
            )
        })?;

        let event_size = std::mem::size_of::<libc::input_event>();
        eprintln!(
            "input reader: opened path={} name={:?} axes_x={}..{} axes_y={}..{} screen={}x{} eviocgrab=true",
            selected.path.display(),
            selected.name,
            x.minimum,
            x.maximum,
            y.minimum,
            y.maximum,
            screen_size.0,
            screen_size.1
        );
        Ok(Self {
            file,
            path: selected.path,
            decoder: TypeBDecoder::new(geometry),
            bytes: vec![0; event_size * EVENTS_PER_READ],
            grabbed: true,
        })
    }

    /// Borrow the touchscreen descriptor for readiness polling.
    ///
    /// The descriptor remains valid only while this reader is alive. The
    /// caller must not close it or transfer ownership from the returned value.
    pub(crate) fn raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Drain at most `MAX_EVENTS_PER_DRAIN` currently available records.
    pub(crate) fn drain(&mut self) -> Result<Vec<DecodedInput>, EvdevReadError> {
        let mut decoded = Vec::new();
        let mut event_count = 0usize;

        while event_count < MAX_EVENTS_PER_DRAIN {
            let read = match self.file.read(&mut self.bytes) {
                Ok(0) => {
                    return Err(self.fail(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "event device reached EOF or disappeared",
                    )));
                }
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(self.fail(error)),
            };

            let record_count =
                match complete_record_count(read, std::mem::size_of::<libc::input_event>()) {
                    Ok(record_count) => record_count,
                    Err(error) => return Err(self.fail(error)),
                };
            for chunk in self.bytes[..read].chunks_exact(std::mem::size_of::<libc::input_event>()) {
                // SAFETY: divisibility was checked above, each chunk contains
                // exactly one input_event, and unaligned reads accept byte buffers.
                let event: libc::input_event =
                    unsafe { std::ptr::read_unaligned(chunk.as_ptr().cast()) };
                if let Some(input) = self.decoder.feed(event.type_, event.code, event.value) {
                    decoded.push(input);
                }
            }
            event_count += record_count;
        }

        Ok(decoded)
    }

    /// Cancel decoder state before normal reader shutdown.
    pub(crate) fn shutdown(&mut self) -> Option<DecodedInput> {
        self.decoder.disconnect()
    }

    pub(crate) fn release_exclusive_grab(&mut self) -> Result<()> {
        if !self.grabbed {
            return Ok(());
        }
        set_exclusive_grab(&self.file, false)
            .with_context(|| format!("release EVIOCGRAB for {}", self.path.display()))?;
        self.grabbed = false;
        eprintln!(
            "input reader: EVIOCGRAB released path={}",
            self.path.display()
        );
        Ok(())
    }

    fn fail(&mut self, source: io::Error) -> EvdevReadError {
        // A terminal failure discards this drain's decoded batch. Even if the
        // decoder just observed a release, its caller has not received that
        // release, so cancellation must be unconditional and idempotent.
        let _ = self.decoder.disconnect();
        EvdevReadError {
            path: self.path.clone(),
            source,
            cancel_contact: true,
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for EvdevReader {
    fn drop(&mut self) {
        if self.grabbed {
            if let Err(error) = set_exclusive_grab(&self.file, false) {
                eprintln!(
                    "input reader: EVIOCGRAB release failed path={} error={error}; descriptor close is fallback",
                    self.path.display()
                );
            } else {
                eprintln!(
                    "input reader: EVIOCGRAB released during drop path={}",
                    self.path.display()
                );
            }
            self.grabbed = false;
        }
    }
}

#[cfg(target_os = "linux")]
#[cfg(target_env = "musl")]
type EvdevIoctlRequest = libc::c_int;

#[cfg(target_os = "linux")]
#[cfg(not(target_env = "musl"))]
type EvdevIoctlRequest = libc::c_ulong;

#[cfg(target_os = "linux")]
fn set_exclusive_grab(file: &File, enabled: bool) -> io::Result<()> {
    const EVIOCGRAB: EvdevIoctlRequest = 0x4004_4590_u32 as EvdevIoctlRequest;
    let value: libc::c_int = if enabled { 1 } else { 0 };
    // SAFETY: `file` is an open evdev descriptor selected by capability
    // inspection. EVIOCGRAB takes an integer boolean and does not retain a
    // userspace pointer. The descriptor is closed if this call fails.
    let result = unsafe { libc::ioctl(file.as_raw_fd(), EVIOCGRAB, value) };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug)]
pub(crate) struct EvdevReadError {
    path: PathBuf,
    source: io::Error,
    cancel_contact: bool,
}

#[cfg(target_os = "linux")]
impl EvdevReadError {
    pub(crate) fn cancel_contact(&self) -> bool {
        self.cancel_contact
    }
}

#[cfg(target_os = "linux")]
impl std::fmt::Display for EvdevReadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "read touchscreen {}: {}",
            self.path.display(),
            self.source
        )
    }
}

#[cfg(target_os = "linux")]
impl std::error::Error for EvdevReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

fn complete_record_count(byte_count: usize, record_size: usize) -> io::Result<usize> {
    if byte_count.checked_rem(record_size) != Some(0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("read {byte_count} bytes not divisible by input_event size {record_size}"),
        ));
    }
    Ok(byte_count / record_size)
}

fn pointer(kind: PointerEventKind, point: PhysicalPoint) -> PointerEvent {
    PointerEvent {
        kind,
        detail: PRIMARY_BUTTON_DETAIL,
        point,
    }
}

#[cfg(test)]
mod tests;
