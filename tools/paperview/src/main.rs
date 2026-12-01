mod app;
mod config;

use std::env;
use std::error::Error;
use std::process::ExitCode;

use app::{PreviewApp, UserEvent};
use config::ParseOutcome;
use winit::event_loop::{ControlFlow, EventLoop};

fn run() -> Result<(), Box<dyn Error>> {
    let options = match config::parse(env::args_os()) {
        Ok(ParseOutcome::Run(options)) => options,
        Ok(ParseOutcome::Help) => {
            println!("{}", config::USAGE);
            return Ok(());
        }
        Err(error) => return Err(format!("{error}\n\n{}", config::USAGE).into()),
    };
    let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let network_proxy = event_loop.create_proxy();

    let mut app = PreviewApp::new(&options, network_proxy);
    event_loop.run_app(&mut app)?;
    app.finish()
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("paperview: {error}");
            ExitCode::FAILURE
        }
    }
}
