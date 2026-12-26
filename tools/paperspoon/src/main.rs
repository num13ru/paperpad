//! PaperSpoon's operator console.

use std::env;
use std::io::{self, IsTerminal};

mod dispatch;
mod live_now_playing;
mod options;
mod runtime;
mod session;
mod video;

use options::parse_options;

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().collect();

    let opts =
        parse_options(&args).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "PaperSpoon requires a terminal on both stdin and stdout",
        ));
    }
    runtime::run(opts)
}

#[cfg(test)]
mod tests;
