//! PaperSpoon's fullscreen operator console and internal Now Playing helper.

use std::env;
use std::io::{self, IsTerminal};

mod discovery;
mod dispatch;
mod frame_sender;
mod image_frame;
mod inbound;
mod latency;
mod listener;
mod live_now_playing;
mod options;
mod server;
mod terminal;

use options::parse_options;

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().collect();
    if args.get(1).map(String::as_str) == Some(paperspoon::now_playing::HELPER_ARGUMENT) {
        if args.len() != 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "internal Now Playing helper requires width and height",
            ));
        }
        let parse_dimension = |value: &str, name: &str| {
            value
                .parse::<u16>()
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("invalid internal Now Playing helper {name}"),
                    )
                })
        };
        let width = parse_dimension(&args[2], "width")?;
        let height = parse_dimension(&args[3], "height")?;
        paperspoon::now_playing::run_helper(width, height);
    }

    let opts =
        parse_options(&args).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "PaperSpoon requires a terminal on both stdin and stdout",
        ));
    }
    terminal::run(opts)
}

#[cfg(test)]
mod tests;
