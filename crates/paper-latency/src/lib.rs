//! Shared timestamps and asynchronous JSONL output for latency tracing.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use paper_protocol::V2PointerTrace;

#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub wall_us: u64,
    pub mono_us: u64,
}

/// Sample wall and monotonic clocks using this process's tracing start time.
pub fn stamp(started: &OnceLock<Instant>) -> Stamp {
    let wall_us = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    let mono_us = started
        .get_or_init(Instant::now)
        .elapsed()
        .as_micros()
        .min(u128::from(u64::MAX)) as u64;
    Stamp { wall_us, mono_us }
}

/// Open a fresh log and flush each queued line from a background thread.
pub fn start_writer(path: &str, thread_name: &str, report: fn(&str)) -> Option<Sender<String>> {
    let file = match File::create(path) {
        Ok(file) => file,
        Err(error) => {
            report(&format!(
                "latency log disabled: failed to create {path}: {error}"
            ));
            return None;
        }
    };
    let (tx, rx) = mpsc::channel::<String>();
    let path_owned = path.to_string();
    match std::thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || {
            let mut writer = BufWriter::new(file);
            while let Ok(line) = rx.recv() {
                if writeln!(writer, "{line}")
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    report(&format!("latency log write failed: {path_owned}"));
                    break;
                }
            }
        }) {
        Ok(_) => {
            report(&format!("latency log path={path}"));
            Some(tx)
        }
        Err(error) => {
            report(&format!(
                "latency log disabled: failed to start writer: {error}"
            ));
            None
        }
    }
}

/// Encode a log entry. Additional JSON fields include their leading commas.
pub fn encode_record(
    stamp: Stamp,
    component: &str,
    stage: &str,
    trace: Option<V2PointerTrace>,
    default_session: Option<u64>,
    fields: &str,
) -> String {
    let correlation = match (trace, default_session) {
        (Some(trace), _) => format!(
            ",\"session\":{},\"trace\":{},\"origin_mono_us\":{}",
            trace.session_id(),
            trace.trace_id(),
            trace.origin_mono_us()
        ),
        (None, Some(session)) => format!(",\"session\":{session}"),
        (None, None) => String::new(),
    };
    format!(
        "{{\"wall_us\":{},\"mono_us\":{},\"component\":\"{component}\",\"stage\":\"{stage}\"{correlation}{fields}}}",
        stamp.wall_us, stamp.mono_us,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_record_preserves_trace_and_session_fields() {
        let stamp = Stamp {
            wall_us: 10,
            mono_us: 2,
        };
        let trace = V2PointerTrace::new(17, 23, 42);
        for (component, trace, session, expected) in [
            (
                "paperpad",
                None,
                Some(5),
                concat!(
                    r#"{"wall_us":10,"mono_us":2,"component":"paperpad","stage":"test""#,
                    r#","session":5,"frame_id":7}"#,
                ),
            ),
            (
                "paperspoon",
                None,
                None,
                concat!(
                    r#"{"wall_us":10,"mono_us":2,"component":"paperspoon","stage":"test""#,
                    r#","frame_id":7}"#,
                ),
            ),
            (
                "paperpad",
                Some(trace),
                Some(5),
                concat!(
                    r#"{"wall_us":10,"mono_us":2,"component":"paperpad","stage":"test""#,
                    r#","session":17,"trace":23,"origin_mono_us":42,"frame_id":7}"#,
                ),
            ),
        ] {
            let record = encode_record(stamp, component, "test", trace, session, ",\"frame_id\":7");
            assert_eq!(record, expected);
        }
    }
}
