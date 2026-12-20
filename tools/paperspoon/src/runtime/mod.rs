//! Operator console lifecycle and dispatch of incoming PaperPad events.

mod listener;
mod provider;
mod terminal;

pub(crate) use terminal::run;
