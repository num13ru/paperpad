//! Asynchronous JSONL latency tracing for PaperSpoon's pointer/action path.

use std::sync::OnceLock;
use std::sync::mpsc::Sender;
use std::time::Instant;

use paper_latency::{Stamp, encode_record, start_writer};
use paper_protocol::V2PointerTrace;
use paperspoon::operator_log;

static STARTED: OnceLock<Instant> = OnceLock::new();
static LOGGER: OnceLock<Option<Sender<String>>> = OnceLock::new();

pub(crate) fn init(path: &str) {
    let _ = STARTED.set(Instant::now());
    let _ = LOGGER.set(start_writer(path, "paperspoon-latency-log", |message| {
        operator_log::error!("{message}");
    }));
}

pub(crate) fn stamp() -> Stamp {
    paper_latency::stamp(&STARTED)
}

pub(crate) fn record_at(stamp: Stamp, stage: &str, trace: Option<V2PointerTrace>, fields: &str) {
    let Some(Some(logger)) = LOGGER.get() else {
        return;
    };
    let line = encode_record(stamp, "paperspoon", stage, trace, None, fields);
    let _ = logger.send(line);
}

pub(crate) fn record(stage: &str, trace: Option<V2PointerTrace>, fields: &str) {
    record_at(stamp(), stage, trace, fields);
}
