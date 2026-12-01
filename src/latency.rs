//! Low-overhead JSONL latency tracing kept off the input and transport paths.

use std::env;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

pub(crate) use paper_latency::Stamp;
use paper_latency::{encode_record, start_writer};
use paper_protocol::V2PointerTrace;

const LATENCY_LOG_ENV: &str = "PAPERPAD_LATENCY_LOG";

static STARTED: OnceLock<Instant> = OnceLock::new();
static SESSION_ID: OnceLock<u64> = OnceLock::new();
static NEXT_TRACE_ID: AtomicU64 = AtomicU64::new(1);
static LOGGER: OnceLock<Option<Sender<String>>> = OnceLock::new();

pub(crate) fn init_from_env() {
    let _ = STARTED.set(Instant::now());
    let _ = session_id();
    let _ = LOGGER.set(match env::var(LATENCY_LOG_ENV) {
        Ok(path) if !path.trim().is_empty() => {
            start_writer(&path, "paperpad-latency-log", |message| {
                eprintln!("{message}")
            })
        }
        _ => None,
    });
}

pub(crate) fn stamp() -> Stamp {
    paper_latency::stamp(&STARTED)
}

fn session_id() -> u64 {
    *SESSION_ID.get_or_init(|| {
        let wall = stamp().wall_us;
        let pid = u64::from(std::process::id());
        let candidate = wall.rotate_left(17) ^ pid;
        candidate.max(1)
    })
}

pub(crate) fn new_trace(origin: Stamp) -> V2PointerTrace {
    let trace_id = NEXT_TRACE_ID.fetch_add(1, Ordering::Relaxed);
    V2PointerTrace::new(session_id(), trace_id, origin.mono_us)
}

pub(crate) fn record_at(stamp: Stamp, stage: &str, trace: Option<V2PointerTrace>, fields: &str) {
    let Some(Some(logger)) = LOGGER.get() else {
        return;
    };
    let default_session = trace.is_none().then(session_id);
    let line = encode_record(stamp, "paperpad", stage, trace, default_session, fields);
    let _ = logger.send(line);
}

pub(crate) fn record(stage: &str, trace: Option<V2PointerTrace>, fields: &str) {
    record_at(stamp(), stage, trace, fields);
}
