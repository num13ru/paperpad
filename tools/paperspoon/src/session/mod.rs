//! PaperPad discovery, connections, and frame delivery.

pub(crate) mod discovery;
pub(crate) mod frame_sender;
mod image_frame;
pub(crate) mod inbound;
pub(crate) mod latency;
pub(crate) mod server;
pub(crate) mod tasks;
