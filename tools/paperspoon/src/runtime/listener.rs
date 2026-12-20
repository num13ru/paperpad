//! The accept loop. One foreground owner for each PaperPad connection:
//! hello negotiation, retained-frame resend, pointer/action dispatch, and
//! per-connection log records.

use std::fs::OpenOptions;
use std::io::BufReader;
use std::net::SocketAddr;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::mpsc;

use paper_protocol::{V2PointerPhase, v3};

use paperspoon::application_input::ApplicationInput;
use paperspoon::application_ui::ApplicationUi;
use paperspoon::operator_log;
use paperspoon::operator_log::write_log_record;

use crate::dispatch::forward_url;
use crate::live_now_playing::LiveNowPlaying;
use crate::options::Options;
use crate::session::frame_sender::{
    ApplicationSend, AuthoritativeFrame, FrameSender, matching_application_viewport,
    replace_application_frame, replace_hello_frame,
};
use crate::session::inbound::{SessionMessage, read_session_message, read_v3_session_message};
use crate::session::latency;
use crate::session::server::{ConnectionToken, CurrentConnection, SharedStatus, TrackedStream};

struct Session<'a> {
    frame_sender: &'a FrameSender,
    live: &'a LiveNowPlaying,
    options: &'a Options,
    peer: SocketAddr,
    file: std::fs::File,
    ui: ApplicationUi,
    input: ApplicationInput,
    viewport: (u16, u16),
    rendered: Option<(u16, u16)>,
}

pub(crate) fn run_listener(
    listener: TcpListener,
    options: &Options,
    current: CurrentConnection,
    frame_sender: FrameSender,
    live: Arc<LiveNowPlaying>,
    application_viewport_rx: mpsc::Receiver<Option<(u16, u16)>>,
    status: SharedStatus,
) {
    let log_path = &options.log_path;
    let compression = options.compression;
    while !status.stopping() {
        let Some(mut stream) = handshake::accept(&listener) else {
            continue;
        };
        let tracked = match status.track(&stream) {
            Ok(tracked) => tracked,
            Err(error) => {
                if !status.stopping() {
                    operator_log::error!("cannot track connection for shutdown: {error}");
                }
                continue;
            }
        };
        let peer = stream
            .peer_addr()
            .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
        operator_log::info!("connected: {peer}");

        // A new connection has not received any application frame yet.
        while application_viewport_rx.try_recv().is_ok() {}

        let mut file = match OpenOptions::new().create(true).append(true).open(log_path) {
            Ok(f) => f,
            Err(e) => {
                operator_log::error!("log open error for {peer}: {e}");
                continue;
            }
        };
        let mut reader = BufReader::new(&mut stream);
        let (hello, encodings, connection_token) = match handshake::negotiate_connection(
            &current,
            compression,
            &tracked,
            peer,
            &mut file,
            &mut reader,
        ) {
            Some(value) => value,
            None => continue,
        };
        let mut session = Session {
            frame_sender: &frame_sender,
            live: &live,
            options,
            peer,
            file,
            ui: ApplicationUi::new(options.deck.clone()),
            input: ApplicationInput::default(),
            viewport: (hello.viewport_width(), hello.viewport_height()),
            rendered: None,
        };
        options
            .tasks
            .connect(Some(connection_token.at_viewport(session.viewport)));
        session.render_hello(hello);
        session.receive(
            reader,
            encodings,
            &application_viewport_rx,
            &current,
            &connection_token,
            &tracked,
        );
        options.tasks.connect(None);
        current.clear_if_current(&connection_token);
        live.connection_changed();
        operator_log::info!("disconnected: {peer}");
    }
}

impl Session<'_> {
    fn receive(
        &mut self,
        mut reader: BufReader<&mut std::net::TcpStream>,
        encodings: Option<v3::Encodings>,
        application_viewport_rx: &mpsc::Receiver<Option<(u16, u16)>>,
        current: &CurrentConnection,
        connection_token: &ConnectionToken,
        tracked: &TrackedStream<'_>,
    ) {
        let peer = self.peer;
        loop {
            let read = if encodings.is_some() {
                read_v3_session_message(&mut reader)
            } else {
                read_session_message(&mut reader)
            };
            let message = match read {
                Ok(Some(message)) => message,
                Ok(None) => break,
                Err(error) => {
                    operator_log::error!("TCP read error from {peer}: {error}");
                    break;
                }
            };
            let mut rendered_viewport_changed = false;
            for viewport in application_viewport_rx.try_iter() {
                self.rendered = viewport;
                rendered_viewport_changed = true;
            }
            let pointer = match message {
                SessionMessage::ViewportChanged(viewport) => {
                    self.viewport = (viewport.width(), viewport.height());
                    if current.update_viewport_if_current(connection_token, self.viewport) {
                        tracked.resized(connection_token.at_viewport(self.viewport));
                    }
                    let record = format!(
                        "viewport changed width={} height={}",
                        viewport.width(),
                        viewport.height()
                    );
                    operator_log::info!("received from {peer}: {record}");
                    if let Err(error) = write_log_record(&mut self.file, &peer.to_string(), &record)
                    {
                        operator_log::error!("log write error: {error}");
                    }
                    if self.live.connection_changed() {
                        self.rendered = None;
                        self.input.set_viewport(&mut self.ui, None);
                        continue;
                    }
                    self.render_viewport();
                    continue;
                }
                SessionMessage::Pointer(pointer) => pointer,
            };
            if rendered_viewport_changed {
                self.input.set_viewport(
                    &mut self.ui,
                    matching_application_viewport(self.viewport, self.rendered),
                );
            }
            self.pointer(pointer);
        }
    }

    fn pointer(&mut self, pointer: paper_protocol::V2Pointer) {
        let peer = self.peer;
        let (phase, trace, correlation, record) = record_pointer(pointer);
        if self.live.pointer(pointer) {
            if let Err(error) = write_log_record(&mut self.file, &peer.to_string(), &record) {
                operator_log::error!("log write error: {error}");
            }
            return;
        }
        let Some(presented) = self.frame_sender.presented(self.viewport) else {
            self.input.set_viewport(&mut self.ui, None);
            return;
        };
        self.ui = presented;
        if !self.input.is_active() {
            self.input.set_viewport(&mut self.ui, Some(self.viewport));
        }
        let input_result = self.input.handle_pointer(&mut self.ui, pointer);
        latency::record(
            "input_processed",
            trace,
            &format!(
                ",\"phase\":\"{phase}\",\"visual_changed\":{},\"activation\":{}",
                input_result.visual_changed,
                input_result.activation.is_some()
            ),
        );
        if input_result.visual_changed && self.input.is_active() {
            self.send_feedback(trace, &correlation, &input_result);
        }
        operator_log::info!("received from {peer}: {record}");

        // Never let a log write or flush failure tear down the connection.
        if let Err(error) = write_log_record(&mut self.file, &peer.to_string(), &record) {
            operator_log::error!("log write error: {error}");
        }

        if let Some(activation) = input_result.activation {
            dispatch_action(
                self.live,
                self.options,
                peer,
                &mut self.file,
                trace,
                correlation,
                activation,
            );
        }
    }
}

mod handshake;

impl Session<'_> {
    fn render_hello(&mut self, hello: paper_protocol::V2Hello) {
        let peer = self.peer;
        if !self.live.connection_changed() {
            match replace_hello_frame(
                self.frame_sender,
                &mut self.ui,
                &mut self.input,
                &mut self.rendered,
                self.viewport,
                hello.pixel_formats(),
            ) {
                Ok(Some(hello_frame)) => {
                    let sent = hello_frame.sent;
                    let (kind, pattern) = match hello_frame.frame {
                        AuthoritativeFrame::Application { .. } => ("application", String::new()),
                        AuthoritativeFrame::Diagnostic(frame) => {
                            ("diagnostic", format!(" pattern={}", frame.pattern_name()))
                        }
                        AuthoritativeFrame::Jpeg(_) => ("jpeg", String::new()),
                        AuthoritativeFrame::NowPlaying(_) => ("nowplaying", String::new()),
                    };
                    let record = format!(
                        "sent {kind} frame id={}{pattern} width={} height={} bytes={} \
                         encode_us={} socket_write_us={} source=hello retained={}",
                        sent.frame_id,
                        self.viewport.0,
                        self.viewport.1,
                        sent.encoded_len,
                        sent.encode_elapsed.as_micros(),
                        sent.socket_write_elapsed.as_micros(),
                        hello_frame.retained
                    );
                    operator_log::info!("{record}");
                    if let Err(error) = write_log_record(&mut self.file, &peer.to_string(), &record)
                    {
                        operator_log::error!("frame log error: {error}");
                    }
                }
                Ok(None) => {
                    operator_log::error!("automatic hello frame not sent: no PaperPad connected");
                }
                Err(error) => {
                    operator_log::error!("automatic hello frame error: {error}");
                }
            }
        }
    }

    fn render_viewport(&mut self) {
        let peer = self.peer;
        let reported_viewport = self.viewport;
        match replace_application_frame(
            self.frame_sender,
            &mut self.ui,
            &mut self.input,
            &mut self.rendered,
            reported_viewport,
        ) {
            Ok(Some(sent)) => {
                let record = format!(
                    "sent application frame id={} width={} height={} bytes={} \
                                 encode_us={} socket_write_us={} source=viewport_changed",
                    sent.frame_id,
                    reported_viewport.0,
                    reported_viewport.1,
                    sent.encoded_len,
                    sent.encode_elapsed.as_micros(),
                    sent.socket_write_elapsed.as_micros()
                );
                operator_log::info!("{record}");
                if let Err(error) = write_log_record(&mut self.file, &peer.to_string(), &record) {
                    operator_log::error!("frame log error: {error}");
                }
            }
            Ok(None) => {
                operator_log::error!("viewport replacement frame not sent: no PaperPad connected");
            }
            Err(error) => {
                operator_log::error!("viewport replacement frame error: {error}");
            }
        }
    }
}

fn record_pointer(
    pointer: paper_protocol::V2Pointer,
) -> (
    &'static str,
    Option<paper_protocol::V2PointerTrace>,
    String,
    String,
) {
    let phase = match pointer.phase() {
        V2PointerPhase::Down => "down",
        V2PointerPhase::Up => "up",
    };
    let trace = pointer.trace();
    let correlation = trace
        .map(|trace| format!("session={} trace={}", trace.session_id(), trace.trace_id()))
        .unwrap_or_else(|| "session=legacy trace=legacy".to_string());
    latency::record(
        "pointer_received",
        trace,
        &format!(
            ",\"phase\":\"{phase}\",\"x\":{},\"y\":{}",
            pointer.x(),
            pointer.y()
        ),
    );
    let record = format!(
        "pointer {correlation} phase={phase} x={} y={}",
        pointer.x(),
        pointer.y()
    );
    (phase, trace, correlation, record)
}

impl Session<'_> {
    fn send_feedback(
        &mut self,
        trace: Option<paper_protocol::V2PointerTrace>,
        correlation: &str,
        input_result: &paperspoon::application_input::ApplicationInputResult,
    ) {
        let peer = self.peer;
        let file = &mut self.file;
        let reported_viewport = self.viewport;
        let visual_state = input_result
            .pressed_button
            .map(|button_id| format!("pressed button={button_id}"))
            .unwrap_or_else(|| "released".to_string());
        match self.frame_sender.feedback(&self.ui, reported_viewport) {
            Ok(ApplicationSend::Sent(sent)) => {
                latency::record(
                    "feedback_frame_sent",
                    trace,
                    &format!(
                        ",\"frame_id\":{},\"encode_us\":{},\"socket_write_us\":{}",
                        sent.frame_id,
                        sent.encode_elapsed.as_micros(),
                        sent.socket_write_elapsed.as_micros()
                    ),
                );
                let feedback_record = format!(
                    "sent application frame id={} width={} height={} bytes={} \
                             encode_us={} socket_write_us={} \
                             source=pointer {correlation} state={visual_state}",
                    sent.frame_id,
                    reported_viewport.0,
                    reported_viewport.1,
                    sent.encoded_len,
                    sent.encode_elapsed.as_micros(),
                    sent.socket_write_elapsed.as_micros()
                );
                operator_log::info!("{feedback_record}");
                if let Err(error) = write_log_record(file, &peer.to_string(), &feedback_record) {
                    operator_log::error!("frame log error: {error}");
                }
            }
            Ok(ApplicationSend::Unchanged) => {
                operator_log::error!("pointer feedback frame unchanged after {visual_state}");
            }
            Ok(ApplicationSend::NoConnection) => {
                operator_log::error!("pointer feedback frame not sent: no PaperPad connected");
            }
            Err(error) => operator_log::error!("pointer feedback frame error: {error}"),
        }
    }
}

fn dispatch_action(
    live: &LiveNowPlaying,
    options: &Options,
    peer: SocketAddr,
    file: &mut std::fs::File,
    trace: Option<paper_protocol::V2PointerTrace>,
    correlation: String,
    activation: paperspoon::application_input::ApplicationActivation,
) {
    latency::record(
        "action_resolved",
        trace,
        &format!(
            ",\"button\":{},\"action\":\"{}\"",
            activation.button_id, activation.action_id
        ),
    );
    use crate::options::DeckProvider;
    use paperspoon::deck::Target;
    let revision = activation.intent.revision;
    let dispatch = if revision != options.deck.revision() {
        "stale"
    } else if activation.intent.target == Target::Player {
        activation
            .intent
            .media
            .map_or("unavailable", |tap| live.widget(revision, tap))
    } else if let Target::Page(id) = &activation.intent.target {
        options.deck.navigate(revision, Some(id));
        "page"
    } else if let Target::Follow = &activation.intent.target {
        options.deck.navigate(revision, None);
        "follow"
    } else if let Target::Task(id) = &activation.intent.target {
        options.tasks.reserve(id, revision)
    } else if !options.forward_url && options.provider != DeckProvider::Fake {
        "disabled"
    } else if options.provider != DeckProvider::Url {
        options.deck.enqueue(activation.intent)
    } else {
        let invoke_started = latency::stamp();
        latency::record_at(
            invoke_started,
            "action_invoke_start",
            trace,
            &format!(",\"action\":\"{}\"", activation.action_id),
        );
        match forward_url(&activation.action_id, trace) {
            Ok(()) => {
                let invoke_finished = latency::stamp();
                latency::record_at(
                    invoke_finished,
                    "action_invoke_return",
                    trace,
                    &format!(
                        ",\"action\":\"{}\",\"ok\":true,\"duration_us\":{}",
                        activation.action_id,
                        invoke_finished
                            .mono_us
                            .saturating_sub(invoke_started.mono_us)
                    ),
                );
                "URL handed to open"
            }
            Err(error) => {
                let invoke_finished = latency::stamp();
                latency::record_at(
                    invoke_finished,
                    "action_invoke_return",
                    trace,
                    &format!(
                        ",\"action\":\"{}\",\"ok\":false,\"duration_us\":{}",
                        activation.action_id,
                        invoke_finished
                            .mono_us
                            .saturating_sub(invoke_started.mono_us)
                    ),
                );
                operator_log::error!("forward error to Hammerspoon: {error}");
                "failed"
            }
        }
    };
    let host_record = format!(
        "host action {correlation} button={} semantic={} dispatch={dispatch}",
        activation.button_id, activation.action_id
    );
    operator_log::info!("resolved for {peer}: {host_record}");
    if let Err(error) = write_log_record(file, &peer.to_string(), &host_record) {
        operator_log::error!("log write error: {error}");
    }
}
