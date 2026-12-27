//! Terminal lifecycle, event loop, and worker wiring for the operator console.

use std::io;
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use paperspoon::operator::OperatorCommand;
use paperspoon::operator_log;
use paperspoon::tui::app::{AppContext, Effect as TuiEffect, TuiApp};
use paperspoon::tui::view;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor;
use ratatui::crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, MouseButton, MouseEventKind},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};

use super::listener::{Listeners, run_listener};
use crate::dispatch::Operator;
use crate::live_now_playing::{LiveNowPlaying, ProviderKind};
use crate::options::Options;
use crate::session::frame_sender::FrameSender;
use crate::session::server::{CurrentConnection, FrameTarget, SharedStatus};
use crate::session::{discovery, latency};
use crate::video::Video;

/// Bounded operator command queue between the UI and the command worker.
pub(crate) const COMMAND_QUEUE_CAPACITY: usize = 8;

struct QueuedCommand {
    command: OperatorCommand,
    target: Option<FrameTarget>,
}

/// Restores the terminal on drop, even on early returns or panics inside the
/// event loop.
struct TuiTerminalGuard;

impl TuiTerminalGuard {
    fn enter() -> io::Result<(Terminal<CrosstermBackend<io::Stdout>>, Self)> {
        let mut stdout = io::stdout();
        terminal::enable_raw_mode()?;
        let guard = Self;
        execute!(
            stdout,
            EnterAlternateScreen,
            cursor::Hide,
            EnableMouseCapture
        )?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok((terminal, guard))
    }
}

impl Drop for TuiTerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            DisableMouseCapture,
            cursor::Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

/// Translate a crossterm key event into a TUI key, or None to ignore.
mod keys;

#[cfg(target_os = "macos")]
fn copy_to_clipboard(text: &str) -> io::Result<&'static str> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("pbcopy")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .expect("piped pbcopy stdin")
        .write_all(text.as_bytes());
    let status = child.wait()?;
    written?;
    if !status.success() {
        return Err(io::Error::other(format!("pbcopy exited with {status}")));
    }
    Ok("Copied log selection")
}

#[cfg(not(target_os = "macos"))]
fn copy_to_clipboard(text: &str) -> io::Result<&'static str> {
    use ratatui::crossterm::clipboard::CopyToClipboard;

    execute!(io::stdout(), CopyToClipboard::to_clipboard_from(text))?;
    Ok("Sent log selection to the terminal clipboard")
}

/// The main event loop. Returns on quit; the guard restores the terminal.
fn run_tui_event_loop(
    provider: &super::provider::Worker,
    app: &mut TuiApp,
    status: &SharedStatus,
    command_tx: &mpsc::SyncSender<QueuedCommand>,
    outcome_rx: &mpsc::Receiver<Result<String, String>>,
    live: &LiveNowPlaying,
    header: &str,
) -> io::Result<()> {
    let (mut terminal, _guard) = TuiTerminalGuard::enter()?;
    let buffer = operator_log::history();

    let mut last_render = Instant::now() - Duration::from_secs(1);
    let mut last_status_poll = Instant::now() - Duration::from_secs(1);
    let mut hits = view::HitAreas::default();
    let mut pending = 0usize;
    let mut display = ConsoleDisplay::default();
    let mut dirty = true;
    let mut last_log = (0, 0);

    loop {
        // Signal-based shutdown (SIGINT/SIGTERM).
        if status.stopping() {
            return Ok(());
        }
        dirty |= drain_outcomes(app, outcome_rx, &mut pending);

        if event::poll(Duration::from_millis(50))? {
            dirty = true;
            if let Some(effect) = read_input(app, &mut hits, provider, display.target.as_ref())?
                && apply_effect(
                    app,
                    command_tx,
                    buffer,
                    &mut pending,
                    display.target.as_ref(),
                    effect,
                )
            {
                return Ok(());
            }
        }

        let now = Instant::now();
        if now.duration_since(last_status_poll) >= Duration::from_millis(100) {
            last_status_poll = now;
            dirty |= display.poll(app, status, live, header, &provider.summary());
        }

        if now.duration_since(last_render) >= Duration::from_millis(50) {
            let counts = buffer.window(operator_log::LogPosition::Follow, 0);
            if !dirty && last_log == (counts.next_id, counts.dropped) {
                continue;
            }
            last_render = now;
            dirty = false;
            terminal.draw(|frame| {
                app.resize_log(frame.area());
                let window = app.log_window(buffer);
                last_log = (window.next_id, window.dropped);
                app.observe_log(&window);
                hits = view::render(&app.view(window), frame);
            })?;
        }
    }
}

fn drain_outcomes(
    app: &mut TuiApp,
    outcome_rx: &mpsc::Receiver<Result<String, String>>,
    pending: &mut usize,
) -> bool {
    let mut dirty = false;
    for outcome in outcome_rx.try_iter().take(COMMAND_QUEUE_CAPACITY + 1) {
        dirty = true;
        *pending = pending.saturating_sub(1);
        if *pending == 0 {
            app.set_status(outcome.unwrap_or_else(|error| error));
        } else {
            app.set_status(format!("{pending} commands pending"));
        }
    }
    dirty
}

fn read_input(
    app: &mut TuiApp,
    hits: &mut view::HitAreas,
    provider: &super::provider::Worker,
    visible: Option<&FrameTarget>,
) -> Result<Option<TuiEffect>, io::Error> {
    let effect = match event::read()? {
        Event::Key(key) => {
            if key.kind == event::KeyEventKind::Press
                && key.modifiers.contains(event::KeyModifiers::CONTROL)
                && let event::KeyCode::Char(c @ ('t' | 'g' | 'o' | 'b' | 'y' | 'r')) = key.code
            {
                provider.local(c, visible);
                return Ok(None);
            }
            if key.kind != event::KeyEventKind::Release && keys::is_ctrl_c(key) {
                return Ok(Some(TuiEffect::Quit));
            }
            if key.kind != event::KeyEventKind::Release
                && let event::KeyCode::F(n @ 1..=12) = key.code
                && provider.control(n)
            {
                return Ok(None);
            }
            keys::translate_key(key, app.is_editing()).and_then(|key| app.handle_key(key))
        }
        Event::Mouse(mouse) => handle_mouse(app, hits, mouse),
        Event::Resize(_, _) => {
            *hits = view::HitAreas::default();
            None
        }
        _ => None,
    };
    Ok(effect)
}

fn handle_mouse(
    app: &mut TuiApp,
    hits: &view::HitAreas,
    mouse: event::MouseEvent,
) -> Option<TuiEffect> {
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) if hits.log_contains(mouse.column, mouse.row) => {
            if let Some(point) = hits.log_point(mouse.column, mouse.row) {
                app.begin_log_selection(point, hits.log_start());
            }
            None
        }
        MouseEventKind::Down(MouseButton::Left) => hits
            .button_at(mouse.column, mouse.row)
            .and_then(|(group, button)| app.click_button(group, button)),
        MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left) => {
            if let Some(point) = hits.log_point(mouse.column, mouse.row) {
                app.extend_log_selection(point);
            }
            if mouse.kind == MouseEventKind::Up(MouseButton::Left) {
                app.finish_log_selection();
            }
            None
        }
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            if hits.log_contains(mouse.column, mouse.row) =>
        {
            app.scroll_log_by(if mouse.kind == MouseEventKind::ScrollUp {
                -3
            } else {
                3
            });
            None
        }
        _ => None,
    }
}

fn apply_effect(
    app: &mut TuiApp,
    command_tx: &mpsc::SyncSender<QueuedCommand>,
    buffer: &operator_log::LogBuffer,
    pending: &mut usize,
    visible_target: Option<&FrameTarget>,
    effect: TuiEffect,
) -> bool {
    let error = match effect {
        TuiEffect::Quit => return true,
        TuiEffect::CopyLog(selection) => match selection.text(buffer) {
            Ok(text) => match copy_to_clipboard(&text) {
                Ok(message) => {
                    app.set_status(message);
                    None
                }
                Err(error) => Some(format!("Clipboard copy failed: {error}")),
            },
            Err(message) => {
                app.set_status(message);
                None
            }
        },
        TuiEffect::Command(command) => {
            queue_command(app, command_tx, pending, visible_target, command)
        }
        TuiEffect::Error(message) => Some(message),
        TuiEffect::Status(message) => {
            app.set_status(message);
            None
        }
    };
    if let Some(message) = error {
        operator_log::error!("{message}");
        app.set_status(message);
    }
    false
}

fn queue_command(
    app: &mut TuiApp,
    command_tx: &mpsc::SyncSender<QueuedCommand>,
    pending: &mut usize,
    visible_target: Option<&FrameTarget>,
    command: OperatorCommand,
) -> Option<String> {
    if command.requires_target() && visible_target.is_none() {
        return Some("No negotiated PaperPad connection".into());
    }
    match command_tx.try_send(QueuedCommand {
        command,
        target: visible_target.cloned(),
    }) {
        Ok(()) => {
            *pending += 1;
            app.set_status(format!("{pending} pending"));
            None
        }
        Err(mpsc::TrySendError::Full(_)) => Some("Command queue is full".to_owned()),
        Err(mpsc::TrySendError::Disconnected(_)) => {
            Some("Command worker is unavailable".to_owned())
        }
    }
}

#[derive(Default)]
struct ConsoleDisplay {
    target: Option<FrameTarget>,
    live_status: String,
    last_header: (&'static str, String),
}

impl ConsoleDisplay {
    fn poll(
        &mut self,
        app: &mut TuiApp,
        status: &SharedStatus,
        live: &LiveNowPlaying,
        header: &str,
        tasks: &str,
    ) -> bool {
        let Self {
            target: visible_target,
            live_status,
            last_header,
        } = self;
        if let Some(status) = live.try_status() {
            *live_status = status;
        }
        let display = status.snapshot();
        app.set_display(
            display
                .as_ref()
                .map(|display| (display.target.viewport(), display.formats)),
        );
        let (connection, details) = if let Some(display) = &display {
            let (width, height) = display.target.viewport();
            let details = format!(
                "Peer: {} | Viewport: {width}x{height} | {live_status}",
                display.peer
            );
            let connection = if display.encodings.is_some() {
                "Connected · PPFB v3"
            } else {
                "Connected · PPFB v2"
            };
            (connection, details)
        } else {
            ("Disconnected", live_status.clone())
        };
        let details = format!("{tasks}{details}");
        *visible_target = display.map(|display| display.target);
        if *last_header != (connection, details.clone()) {
            app.set_header(header, connection);
            app.set_subtitle(&details);
            *last_header = (connection, details);
            return true;
        }
        false
    }
}

/// Start the console and its workers, and shut them down when the console exits.
pub(crate) fn run(opts: Options) -> io::Result<()> {
    let status = SharedStatus::default();
    #[cfg(unix)]
    let _signals = StopSignals::register(&status.stop_flag())?;
    latency::init(&opts.latency_log_path);

    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let live = Arc::new(
        LiveNowPlaying::new(
            frame_sender.clone(),
            opts.live_provider,
            opts.progress_interval,
            opts.log_path.clone(),
        )
        .forwarding(opts.forward_url),
    );
    let deck_worker = super::provider::Worker::start(&opts, frame_sender.clone(), live.clone())?;
    let (listener, tcp_port, discovery_worker) = bind_servers(&opts, &status)?;

    let (application_viewport_tx, application_viewport_rx) = mpsc::channel();
    let operator = Operator {
        frame_sender: frame_sender.clone(),
        live: Arc::clone(&live),
        video: Video::new(opts.video.clone()),
        application_ui: paperspoon::application_ui::ApplicationUi::new(opts.deck.clone()),
        application_viewport_tx,
        log_path: opts.log_path.clone(),
    };
    let CommandWorker {
        command_tx,
        outcome_rx,
        command_worker,
    } = start_commands(&status, operator)?;

    let status_for_thread = status.clone();
    let listener_live = Arc::clone(&live);
    let fake_provider_enabled = opts.live_provider == ProviderKind::Fake;
    let provider = match opts.live_provider {
        ProviderKind::Fake => "Fake",
        ProviderKind::AppleMusic if !opts.media_enabled() => "Music unavailable",
        ProviderKind::AppleMusic => "Apple Music",
    };
    let header = format!(
        "PaperSpoon TCP :{tcp_port} UDP :{} · {:?} · {provider}",
        paper_protocol::DISCOVERY_PORT,
        opts.compression
    );
    let session_worker = std::thread::Builder::new()
        .name("paperspoon-accept".to_string())
        .spawn(move || {
            run_listener(
                listener,
                &opts,
                current,
                frame_sender,
                listener_live,
                application_viewport_rx,
                status_for_thread,
            );
        })?;

    let mut app = TuiApp::new(AppContext {
        viewport: None,
        fake_provider_enabled,
    });
    app.set_header(&header, "Disconnected");

    let result = if status.stopping() {
        Ok(())
    } else {
        run_tui_event_loop(
            &deck_worker,
            &mut app,
            &status,
            &command_tx,
            &outcome_rx,
            &live,
            &header,
        )
    };

    status.stop();
    drop(command_tx);
    live.shutdown();
    let shutdown = join_workers([session_worker, command_worker, discovery_worker]);
    result.and(shutdown)
}

fn join_workers(workers: [std::thread::JoinHandle<()>; 3]) -> io::Result<()> {
    let mut result = Ok(());
    for worker in workers {
        if worker.join().is_err() {
            result = Err(io::Error::other("PaperSpoon worker panicked"));
        }
    }
    result
}

fn bind_servers(
    opts: &Options,
    status: &SharedStatus,
) -> Result<(Listeners, u16, std::thread::JoinHandle<()>), io::Error> {
    let listener = TcpListener::bind(("0.0.0.0", opts.port))?;
    listener.set_nonblocking(true)?;
    let tcp_port = listener.local_addr()?.port();
    let listener = Listeners::bind(listener)?;
    let discovery_socket = discovery::bind_discovery_socket()?;
    discovery_socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    let discovery_status = status.clone();
    let discovery_worker = std::thread::Builder::new()
        .name("paperspoon-discovery".to_string())
        .spawn(move || {
            if let Err(error) =
                discovery::run_discovery_listener(discovery_socket, tcp_port, || {
                    discovery_status.stopping()
                })
            {
                operator_log::error!("discovery listener error: {error}");
            }
        })?;
    operator_log::info!(
        "listening on 0.0.0.0:{}, logging to {}",
        tcp_port,
        opts.log_path
    );
    operator_log::info!(
        "discovery listening address=0.0.0.0:{}",
        paper_protocol::DISCOVERY_PORT
    );
    Ok((listener, tcp_port, discovery_worker))
}

struct CommandWorker {
    command_tx: mpsc::SyncSender<QueuedCommand>,
    outcome_rx: mpsc::Receiver<Result<String, String>>,
    command_worker: std::thread::JoinHandle<()>,
}

fn start_commands(status: &SharedStatus, mut operator: Operator) -> io::Result<CommandWorker> {
    let (command_tx, command_rx) = mpsc::sync_channel::<QueuedCommand>(COMMAND_QUEUE_CAPACITY);
    let (outcome_tx, outcome_rx) = mpsc::channel();
    let command_status = status.clone();
    let command_worker = std::thread::Builder::new()
        .name("paperspoon-commands".to_string())
        .spawn(move || {
            while !command_status.stopping() {
                operator.poll_video();
                let QueuedCommand { command, target } =
                    match command_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(command) if !command_status.stopping() => command,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                let outcome = operator.dispatch(command, target.as_ref());
                if outcome_tx.send(outcome).is_err() {
                    break;
                }
            }
        })?;
    Ok(CommandWorker {
        command_tx,
        outcome_rx,
        command_worker,
    })
}

#[cfg(unix)]
#[derive(Default)]
struct StopSignals(Vec<signal_hook::SigId>);

#[cfg(unix)]
impl StopSignals {
    fn register(stop: &Arc<AtomicBool>) -> io::Result<Self> {
        use signal_hook::consts::{SIGINT, SIGTERM};

        let mut signals = Self::default();
        for signal in [SIGINT, SIGTERM] {
            signals
                .0
                .push(signal_hook::flag::register(signal, Arc::clone(stop))?);
        }
        Ok(signals)
    }
}

#[cfg(unix)]
impl Drop for StopSignals {
    fn drop(&mut self) {
        for id in self.0.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}
