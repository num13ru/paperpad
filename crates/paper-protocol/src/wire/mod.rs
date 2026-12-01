//! Versioned PPFB message framing, typed payloads, and negotiation.

pub(super) mod v2;
pub(super) mod v2_frame;
pub(super) mod v2_payload;

#[cfg(feature = "compression")]
pub mod v3;
