//! Shared ownership of the current PaperPad TCP connection.

use std::io::{self, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use paper_protocol::v3;
use paper_protocol::{V2PixelFormat, V2PixelFormats};

/// Published connection details and the socket needed to interrupt a blocked session.
#[derive(Clone, Default)]
pub(crate) struct SharedStatus {
    display: Arc<Mutex<Option<DisplayStatus>>>,
    stop: Arc<AtomicBool>,
    stream: Arc<Mutex<Option<TcpStream>>>,
}

#[derive(Clone)]
pub(crate) struct DisplayStatus {
    pub(crate) peer: SocketAddr,
    pub(crate) encodings: Option<v3::Encodings>,
    pub(crate) formats: V2PixelFormats,
    pub(crate) target: FrameTarget,
}

impl SharedStatus {
    #[cfg(unix)]
    pub(crate) fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub(crate) fn track(&self, stream: &TcpStream) -> io::Result<TrackedStream<'_>> {
        let mut active = self.stream.lock().expect("session stream lock");
        if self.stopping() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "PaperSpoon is stopping",
            ));
        }
        *active = Some(stream.try_clone()?);
        Ok(TrackedStream(self))
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(stream) = self.stream.lock().expect("session stream lock").as_ref() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub(crate) fn snapshot(&self) -> Option<DisplayStatus> {
        self.display.lock().expect("display status lock").clone()
    }
}

pub(crate) struct TrackedStream<'a>(&'a SharedStatus);

impl TrackedStream<'_> {
    pub(crate) fn negotiated(
        &self,
        peer: SocketAddr,
        target: FrameTarget,
        encodings: Option<v3::Encodings>,
        formats: V2PixelFormats,
    ) {
        *self.0.display.lock().expect("display status lock") = Some(DisplayStatus {
            peer,
            encodings,
            formats,
            target,
        });
    }

    pub(crate) fn resized(&self, target: FrameTarget) {
        if let Some(display) = self.0.display.lock().expect("display status lock").as_mut() {
            display.target = target;
        }
    }
}

impl Drop for TrackedStream<'_> {
    fn drop(&mut self) {
        self.0.display.lock().expect("display status lock").take();
        self.0.stream.lock().expect("session stream lock").take();
    }
}

#[derive(Clone, Default)]
pub(crate) struct CurrentConnection {
    inner: Arc<Mutex<Option<ActiveConnection>>>,
}

struct ActiveConnection {
    token: Arc<()>,
    stream: TcpStream,
    pixel_formats: V2PixelFormats,
    viewport: Option<(u16, u16)>,
    encodings: Option<v3::Encodings>,
}

#[derive(Clone)]
pub(crate) struct ConnectionToken(Arc<()>);

impl ConnectionToken {
    pub(crate) fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn at_viewport(&self, viewport: (u16, u16)) -> FrameTarget {
        FrameTarget {
            token: self.clone(),
            viewport,
        }
    }
}

#[derive(Clone)]
pub(crate) struct FrameTarget {
    token: ConnectionToken,
    viewport: (u16, u16),
}

impl FrameTarget {
    pub(crate) fn same_connection(&self, other: &Self) -> bool {
        self.token.matches(&other.token)
    }
    pub(crate) fn viewport(&self) -> (u16, u16) {
        self.viewport
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.token.0, &other.token.0) && self.viewport == other.viewport
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FrameTargetError {
    NoConnection,
    UnsupportedPixelFormat,
    ViewportUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FrameForward {
    Sent,
    NoConnection,
    UnsupportedPixelFormat,
    ConnectionChanged,
    ViewportChanged,
}

impl CurrentConnection {
    pub(crate) fn is_active(&self) -> bool {
        self.inner
            .lock()
            .expect("current connection lock")
            .is_some()
    }

    #[cfg(test)]
    pub(crate) fn install(&self, stream: &TcpStream) -> io::Result<ConnectionToken> {
        self.install_inner(stream, V2PixelFormats::MONO1, None, None)
    }

    #[cfg(test)]
    pub(crate) fn install_with_pixel_formats(
        &self,
        stream: &TcpStream,
        pixel_formats: V2PixelFormats,
    ) -> io::Result<ConnectionToken> {
        self.install_inner(stream, pixel_formats, None, None)
    }

    #[cfg(test)]
    pub(crate) fn install_for_hello(
        &self,
        stream: &TcpStream,
        pixel_formats: V2PixelFormats,
        viewport: (u16, u16),
    ) -> io::Result<ConnectionToken> {
        self.install_negotiated(stream, pixel_formats, viewport, None)
    }

    pub(crate) fn install_negotiated(
        &self,
        stream: &TcpStream,
        pixel_formats: V2PixelFormats,
        viewport: (u16, u16),
        encodings: Option<v3::Encodings>,
    ) -> io::Result<ConnectionToken> {
        self.install_inner(stream, pixel_formats, Some(viewport), encodings)
    }

    fn install_inner(
        &self,
        stream: &TcpStream,
        pixel_formats: V2PixelFormats,
        viewport: Option<(u16, u16)>,
        encodings: Option<v3::Encodings>,
    ) -> io::Result<ConnectionToken> {
        let token = Arc::new(());
        let active = ActiveConnection {
            token: Arc::clone(&token),
            stream: stream.try_clone()?,
            pixel_formats,
            viewport,
            encodings,
        };
        *self.inner.lock().expect("current connection lock") = Some(active);
        Ok(ConnectionToken(token))
    }

    pub(crate) fn transport(&self) -> Option<(ConnectionToken, Option<v3::Encodings>)> {
        let guard = self.inner.lock().expect("current connection lock");
        guard
            .as_ref()
            .map(|active| (ConnectionToken(Arc::clone(&active.token)), active.encodings))
    }

    pub(crate) fn frame_target(
        &self,
        pixel_format: V2PixelFormat,
    ) -> Result<FrameTarget, FrameTargetError> {
        let guard = self.inner.lock().expect("current connection lock");
        let Some(active) = guard.as_ref() else {
            return Err(FrameTargetError::NoConnection);
        };
        if !active.pixel_formats.supports(pixel_format) {
            return Err(FrameTargetError::UnsupportedPixelFormat);
        }
        let viewport = active
            .viewport
            .ok_or(FrameTargetError::ViewportUnavailable)?;
        Ok(FrameTarget {
            token: ConnectionToken(Arc::clone(&active.token)),
            viewport,
        })
    }

    /// Write a framebuffer only when the active peer advertised its format.
    #[cfg(test)]
    pub(crate) fn forward_frame(
        &self,
        bytes: &[u8],
        pixel_format: V2PixelFormat,
    ) -> io::Result<FrameForward> {
        self.forward_frame_inner(bytes, pixel_format, None, None, None)
    }

    #[cfg(test)]
    pub(crate) fn forward_frame_to(
        &self,
        bytes: &[u8],
        pixel_format: V2PixelFormat,
        target: &FrameTarget,
    ) -> io::Result<FrameForward> {
        self.forward_frame_inner(bytes, pixel_format, Some(target), None, None)
    }

    pub(crate) fn forward_negotiated(
        &self,
        bytes: &[u8],
        pixel_format: V2PixelFormat,
        target: Option<&FrameTarget>,
        connection: &ConnectionToken,
        dimensions: Option<(u16, u16)>,
    ) -> io::Result<FrameForward> {
        self.forward_frame_inner(bytes, pixel_format, target, Some(connection), dimensions)
    }

    fn forward_frame_inner(
        &self,
        bytes: &[u8],
        pixel_format: V2PixelFormat,
        target: Option<&FrameTarget>,
        connection: Option<&ConnectionToken>,
        dimensions: Option<(u16, u16)>,
    ) -> io::Result<FrameForward> {
        let mut guard = self.inner.lock().expect("current connection lock");
        let Some(active) = guard.as_mut() else {
            return Ok(FrameForward::NoConnection);
        };
        if connection.is_some_and(|candidate| !Arc::ptr_eq(&active.token, &candidate.0)) {
            return Ok(FrameForward::ConnectionChanged);
        }
        if let Some(target) = target {
            if !Arc::ptr_eq(&active.token, &target.token.0) {
                return Ok(FrameForward::ConnectionChanged);
            }
            if active.viewport != Some(target.viewport) {
                return Ok(FrameForward::ViewportChanged);
            }
        }
        if active.encodings.is_some() && dimensions.is_some() && dimensions != active.viewport {
            return Ok(FrameForward::ViewportChanged);
        }
        if !active.pixel_formats.supports(pixel_format) {
            return Ok(FrameForward::UnsupportedPixelFormat);
        }
        let write_result = if target.is_some() {
            write_targeted_frame(&mut active.stream, bytes)
        } else {
            active.stream.write_all(bytes)
        };
        if let Err(error) = write_result {
            let _ = active.stream.shutdown(Shutdown::Both);
            guard.take();
            return Err(error);
        }
        Ok(FrameForward::Sent)
    }

    pub(crate) fn update_viewport_if_current(
        &self,
        candidate: &ConnectionToken,
        viewport: (u16, u16),
    ) -> bool {
        let mut guard = self.inner.lock().expect("current connection lock");
        let Some(active) = guard.as_mut() else {
            return false;
        };
        if !Arc::ptr_eq(&active.token, &candidate.0) {
            return false;
        }
        active.viewport = Some(viewport);
        true
    }

    pub(crate) fn clear_if_current(&self, candidate: &ConnectionToken) -> bool {
        let mut guard = self.inner.lock().expect("current connection lock");
        let Some(active) = guard.as_ref() else {
            return false;
        };
        if !Arc::ptr_eq(&active.token, &candidate.0) {
            return false;
        }
        guard.take();
        true
    }

    /// Write exact binary bytes to the current connection.
    ///
    /// Returns `Ok(false)` when no PaperPad is connected. A failed write
    /// closes and clears the connection generation used for the write.
    /// Holding the connection lock across `write_all` prevents concurrent
    /// frame producers from interleaving protocol bytes on cloned sockets.
    #[cfg(test)]
    pub(crate) fn forward_bytes(&self, bytes: &[u8]) -> io::Result<bool> {
        let mut guard = self.inner.lock().expect("current connection lock");
        let Some(active) = guard.as_mut() else {
            return Ok(false);
        };

        if let Err(error) = active.stream.write_all(bytes) {
            let _ = active.stream.shutdown(Shutdown::Both);
            guard.take();
            return Err(error);
        }
        Ok(true)
    }
}

// A client that keeps reading small amounts still has a finite frame deadline.
fn write_targeted_frame(stream: &mut TcpStream, mut bytes: &[u8]) -> io::Result<()> {
    let original = stream.write_timeout()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while !bytes.is_empty() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "frame write deadline",
            ));
        }
        stream.set_write_timeout(Some(remaining.max(Duration::from_millis(1))))?;
        match stream.write(bytes) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "writing frame")),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    stream.set_write_timeout(original)
}

#[cfg(test)]
mod tests;
