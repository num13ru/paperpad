//! Operator console lifecycle and dispatch of incoming PaperPad events.

mod listener;
mod terminal;

pub(crate) use terminal::run;
