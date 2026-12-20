//! Deterministic host-side application UI components for PaperSpoon.

pub mod deck;
mod media;
pub mod operator;
pub mod operator_log;
pub mod tui;
mod ui;

pub use media::{now_playing, now_playing_provider, now_playing_renderer};
pub use ui::{
    application_input, application_renderer, application_ui, gray_renderer, mono_renderer,
    text_renderer,
};
