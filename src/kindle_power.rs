//! Kindle idle timer renewal and power transitions that end a PaperPad session.

use anyhow::{Context, Result, ensure};
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const RENEW_INTERVAL: Duration = Duration::from_secs(60);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

/// Reset only powerd's idle timer. No persistent inhibition to undo on a crash.
pub(crate) struct KeepAwake {
    command: Command,
    pending: Option<Child>,
    renew_at: Instant,
    check_at: Instant,
}

impl KeepAwake {
    pub(crate) fn new() -> Self {
        let mut command = Command::new("lipc-set-prop");
        command
            .args(["-i", "com.lab126.powerd", "touchScreenSaverTimeout", "1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        let now = Instant::now();
        Self {
            command,
            pending: None,
            renew_at: now,
            check_at: now,
        }
    }

    pub(crate) fn deadline(&self, maintenance: Option<Instant>) -> Instant {
        maintenance.map_or(self.check_at, |time| time.min(self.check_at))
    }

    // Let evdev, power events and Exit stay responsive even if LIPC hangs.
    pub(crate) fn service(&mut self, now: Instant) {
        if now < self.check_at {
            return;
        }
        if let Some(child) = self.pending.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => eprintln!("powerd idle timer reset"),
                Ok(Some(status)) => eprintln!("powerd idle timer reset failed: {status}"),
                Ok(None) => eprintln!("powerd idle timer reset timed out"),
                Err(error) => eprintln!("powerd idle timer wait failed: {error}"),
            }
            self.stop_command();
        }
        if now >= self.renew_at {
            self.renew_at = now + RENEW_INTERVAL;
            match self.command.spawn() {
                Ok(child) => self.pending = Some(child),
                Err(error) => eprintln!("powerd idle timer reset unavailable: {error}"),
            }
        }
        self.check_at = if self.pending.is_some() {
            now + COMMAND_TIMEOUT
        } else {
            self.renew_at
        };
    }

    fn stop_command(&mut self) {
        if let Some(mut child) = self.pending.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.stop_command();
    }
}

const EVENTS: &str =
    "goingToScreenSaver,readyToSuspend,wakeupFromSuspend,exitingScreenSaver,outOfScreenSaver";

pub(crate) struct KindlePowerMonitor {
    child: Child,
    output: ChildStdout,
}

impl KindlePowerMonitor {
    pub(crate) fn start() -> Result<Self> {
        let mut child = Command::new("lipc-wait-event")
            .args(["-s", "0", "com.lab126.powerd", EVENTS])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("start Kindle power listener (lipc-wait-event)")?;
        let output = child.stdout.take().expect("piped Kindle power output");
        Ok(Self { child, output })
    }

    pub(crate) fn fd(&self) -> BorrowedFd<'_> {
        self.output.as_fd()
    }

    /// Read a record only after poll reported data or a closed pipe.
    pub(crate) fn report_transition(&mut self) -> Result<()> {
        let mut buffer = [0; 128];
        let count = self
            .output
            .read(&mut buffer)
            .context("read Kindle power event")?;
        let record = String::from_utf8_lossy(&buffer[..count]);
        let name = record.split_whitespace().next().unwrap_or_default();
        ensure!(
            EVENTS.split(',').any(|event| event == name),
            "Kindle power listener ended without a subscribed event: {:?}",
            record.trim()
        );
        eprintln!("PaperPad native runtime stopped reason=kindle_power event={name}");
        Ok(())
    }
}

impl Drop for KindlePowerMonitor {
    fn drop(&mut self) {
        // On ordinary Exit the one-shot listener may still be waiting.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_renewal_shares_deadlines_and_skips_missed_ticks() {
        let mut awake = KeepAwake::new();
        awake.command = Command::new("true");
        let start = Instant::now();
        awake.service(start);
        assert_eq!(awake.deadline(Some(start)), start);
        assert_eq!(awake.deadline(None), start + COMMAND_TIMEOUT);
        assert!(awake.pending.as_mut().unwrap().wait().unwrap().success());
        awake.service(start + COMMAND_TIMEOUT);
        assert!(awake.pending.is_none());
        assert_eq!(awake.deadline(None), start + RENEW_INTERVAL);
        let late = start + RENEW_INTERVAL * 3;
        awake.service(late);
        assert_eq!(awake.renew_at, late + RENEW_INTERVAL);
        assert!(awake.pending.is_some());
    }

    #[test]
    fn missing_or_stalled_command_does_not_block_the_next_renewal() {
        let mut awake = KeepAwake::new();
        awake.command = Command::new("/nonexistent/paperpad-lipc");
        let start = Instant::now();
        awake.service(start);
        assert_eq!(awake.deadline(None), start + RENEW_INTERVAL);
        awake.command = Command::new("sleep");
        awake.command.arg("30");
        let retry = start + RENEW_INTERVAL;
        awake.service(retry);
        assert!(awake.pending.is_some());
        awake.service(retry + COMMAND_TIMEOUT);
        assert!(awake.pending.is_none());
        assert_eq!(awake.deadline(None), retry + RENEW_INTERVAL);
    }
}
