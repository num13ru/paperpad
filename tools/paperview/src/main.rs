mod config;
mod network_state;

use std::env;
use std::error::Error;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use config::{Options, ParseOutcome};
use network_state::NetworkState;
use paper_protocol::V2PointerPhase;
use paperview::input::PointerContact;
use paperview::viewport::{
    PAN_STEP_SOURCE_PIXELS, SourcePoint, ViewMode, ViewportState, ZoomLevel, map_target_to_source,
};
use paperview::worker::{ConnectionStatus, WorkerConfig, WorkerHandle, start_worker};
use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

type PreviewSurface = Surface<Rc<Window>, Rc<Window>>;

#[derive(Clone, Copy, Debug)]
enum UserEvent {
    NetworkWake,
}

struct PreviewApp {
    network_config: WorkerConfig,
    network_proxy: EventLoopProxy<UserEvent>,
    network_worker: Option<WorkerHandle>,
    network_state: NetworkState,
    viewport: ViewportState,
    save_dir: Option<PathBuf>,
    interactive: bool,
    cursor_position: Option<PhysicalPosition<f64>>,
    pointer_contact: PointerContact,
    last_logged_connection_error: Option<String>,
    window: Option<Rc<Window>>,
    surface: Option<PreviewSurface>,
    fatal_error: Option<String>,
}

impl PreviewApp {
    fn new(options: &Options, network_proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            network_config: WorkerConfig::new(
                options.host.clone(),
                options.port,
                options.viewport_width,
                options.viewport_height,
            ),
            network_proxy,
            network_worker: None,
            network_state: NetworkState::new(options.target_label()),
            viewport: ViewportState::default(),
            save_dir: options.save_dir.clone(),
            interactive: options.interactive,
            cursor_position: None,
            pointer_contact: PointerContact::default(),
            last_logged_connection_error: None,
            window: None,
            surface: None,
            fatal_error: None,
        }
    }

    fn view_label(&self) -> String {
        let mut label = self.viewport.label();
        if self.interactive {
            label.push_str(" — input interactive");
        }
        label
    }

    fn update_window_title(&self) {
        if let Some(window) = self.window.as_ref() {
            window.set_title(&self.network_state.title(&self.view_label()));
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, message: impl Into<String>) {
        let message = message.into();
        self.fatal_error = Some(message);
        event_loop.exit();
    }

    fn create_surface(&mut self, event_loop: &ActiveEventLoop) {
        let window = match self.window.as_ref() {
            Some(window) => Rc::clone(window),
            None => {
                let attributes = Window::default_attributes()
                    .with_title(self.network_state.title(&self.view_label()))
                    .with_inner_size(LogicalSize::new(640.0, 480.0));
                match event_loop.create_window(attributes) {
                    Ok(window) => {
                        let window = Rc::new(window);
                        self.window = Some(Rc::clone(&window));
                        window
                    }
                    Err(error) => {
                        self.fail(event_loop, format!("could not create window: {error}"));
                        return;
                    }
                }
            }
        };

        let context = match Context::new(Rc::clone(&window)) {
            Ok(context) => context,
            Err(error) => {
                self.fail(
                    event_loop,
                    format!("could not create software display context: {error}"),
                );
                return;
            }
        };
        self.surface = match Surface::new(&context, Rc::clone(&window)) {
            Ok(surface) => Some(surface),
            Err(error) => {
                self.fail(
                    event_loop,
                    format!("could not create software window surface: {error}"),
                );
                return;
            }
        };
        window.focus_window();
        window.request_redraw();
    }

    fn start_network(&mut self, event_loop: &ActiveEventLoop) {
        let proxy = self.network_proxy.clone();
        match start_worker(self.network_config.clone(), move || {
            proxy.send_event(UserEvent::NetworkWake).is_ok()
        }) {
            Ok(worker) => self.network_worker = Some(worker),
            Err(error) => self.fail(
                event_loop,
                format!("could not start network worker: {error}"),
            ),
        }
    }

    fn apply_network_updates(&mut self) {
        let Some(worker) = self.network_worker.as_ref() else {
            return;
        };
        let updates = worker.take_updates();
        if matches!(
            updates.status.as_ref(),
            Some(
                ConnectionStatus::Connecting
                    | ConnectionStatus::Disconnected
                    | ConnectionStatus::Error(_)
                    | ConnectionStatus::Stopped
            )
        ) {
            self.pointer_contact.clear();
        }
        let previous_dimensions = self.network_state.frame_dimensions();
        match updates.status.as_ref() {
            Some(ConnectionStatus::Connected) => self.last_logged_connection_error = None,
            Some(ConnectionStatus::Error(error))
                if self.last_logged_connection_error.as_deref() != Some(error) =>
            {
                eprintln!("paperview: connection error: {error}");
                self.last_logged_connection_error = Some(error.clone());
            }
            _ => {}
        }
        let frame_changed = match self.network_state.apply(updates) {
            Ok(frame_changed) => frame_changed,
            Err(error) => {
                eprintln!("paperview: could not convert received frame: {error}");
                false
            }
        };
        if frame_changed {
            let (source_width, source_height, target_width, target_height) = self.view_geometry();
            if previous_dimensions != self.network_state.frame_dimensions() {
                self.cancel_pointer();
                self.viewport
                    .center(source_width, source_height, target_width, target_height);
            } else {
                self.viewport
                    .clamp(source_width, source_height, target_width, target_height);
            }
        }
        if let Some(window) = self.window.as_ref() {
            self.update_window_title();
            if frame_changed {
                window.request_redraw();
            }
        }
    }

    fn view_geometry(&self) -> (u32, u32, u32, u32) {
        let (source_width, source_height) =
            self.network_state.frame_dimensions().unwrap_or_default();
        let (target_width, target_height) = self.window.as_ref().map_or((0, 0), |window| {
            let size = window.inner_size();
            (size.width, size.height)
        });
        (
            source_width.into(),
            source_height.into(),
            target_width,
            target_height,
        )
    }

    fn pointer_point(&self) -> Option<SourcePoint> {
        if !self.interactive || !self.network_state.is_connected() {
            return None;
        }
        let (source_width, source_height) = self.network_state.frame_dimensions()?;
        let position = self.cursor_position?;
        let size = self.window.as_ref()?.inner_size();
        map_target_to_source(
            self.viewport,
            source_width,
            source_height,
            size.width,
            size.height,
            position.x,
            position.y,
        )
    }

    fn send_pointer(&self, phase: V2PointerPhase, point: SourcePoint) -> bool {
        let Some(worker) = self.network_worker.as_ref() else {
            return false;
        };
        match worker.send_pointer(phase, point.x, point.y) {
            Ok(()) => true,
            Err(error) => {
                eprintln!(
                    "paperview: could not queue {:?} pointer at {},{}: {error}",
                    phase, point.x, point.y
                );
                false
            }
        }
    }

    fn handle_cursor_moved(&mut self, position: PhysicalPosition<f64>) {
        self.cursor_position = Some(position);
        let point = self.pointer_point();
        self.pointer_contact.update(point);
    }

    fn handle_mouse_input(&mut self, state: ElementState, button: MouseButton) {
        if !self.interactive || button != MouseButton::Left {
            return;
        }
        match state {
            ElementState::Pressed => {
                if self.pointer_contact.is_active() {
                    return;
                }
                let Some(point) = self.pointer_point() else {
                    return;
                };
                if self.send_pointer(V2PointerPhase::Down, point) {
                    let began = self.pointer_contact.begin(point);
                    debug_assert!(began, "inactive contact must accept Down");
                }
            }
            ElementState::Released => {
                let point = self.pointer_point();
                if let Some(point) = self.pointer_contact.end(point) {
                    self.send_pointer(V2PointerPhase::Up, point);
                }
            }
        }
    }

    fn cancel_pointer(&mut self) {
        if let Some(point) = self.pointer_contact.cancel() {
            self.send_pointer(V2PointerPhase::Up, point);
        }
    }

    fn handle_key(&mut self, event: &KeyEvent) {
        if event.state != ElementState::Pressed {
            return;
        }
        let PhysicalKey::Code(key) = event.physical_key else {
            return;
        };
        if key == KeyCode::KeyS {
            if !event.repeat {
                self.save_source_frame();
            }
            return;
        }
        let (source_width, source_height, target_width, target_height) = self.view_geometry();
        let changed = match key {
            KeyCode::KeyF => self.viewport.select(
                ViewMode::Fit,
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            KeyCode::Digit1 => self.viewport.select(
                ViewMode::Zoom(ZoomLevel::X1),
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            KeyCode::Digit2 => self.viewport.select(
                ViewMode::Zoom(ZoomLevel::X2),
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            KeyCode::Digit4 => self.viewport.select(
                ViewMode::Zoom(ZoomLevel::X4),
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            KeyCode::Home => {
                self.viewport
                    .center(source_width, source_height, target_width, target_height)
            }
            KeyCode::ArrowLeft => self.viewport.pan_by(
                -PAN_STEP_SOURCE_PIXELS,
                0,
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            KeyCode::ArrowRight => self.viewport.pan_by(
                PAN_STEP_SOURCE_PIXELS,
                0,
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            KeyCode::ArrowUp => self.viewport.pan_by(
                0,
                -PAN_STEP_SOURCE_PIXELS,
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            KeyCode::ArrowDown => self.viewport.pan_by(
                0,
                PAN_STEP_SOURCE_PIXELS,
                source_width,
                source_height,
                target_width,
                target_height,
            ),
            _ => false,
        };
        if changed {
            self.cancel_pointer();
            if let Some(window) = self.window.as_ref() {
                self.update_window_title();
                window.request_redraw();
            }
        }
    }

    fn save_source_frame(&self) {
        let Some(directory) = self.save_dir.as_ref() else {
            eprintln!("paperview: source PNG export is disabled; restart with --save-dir DIR");
            return;
        };
        self.network_state.save_source_frame(directory);
    }

    fn handle_view_resize(&mut self, target_width: u32, target_height: u32) {
        self.cancel_pointer();
        let (source_width, source_height) =
            self.network_state.frame_dimensions().unwrap_or_default();
        if target_width != 0 && target_height != 0 {
            self.viewport.clamp(
                source_width.into(),
                source_height.into(),
                target_width,
                target_height,
            );
        }
        if let Some(window) = self.window.as_ref() {
            self.update_window_title();
            window.request_redraw();
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(window), Some(surface)) = (self.window.as_ref(), self.surface.as_mut()) else {
            return;
        };
        let size = window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return;
        };

        if let Err(error) = surface.resize(width, height) {
            self.fail(event_loop, format!("could not resize surface: {error}"));
            return;
        }
        let mut buffer = match surface.buffer_mut() {
            Ok(buffer) => buffer,
            Err(error) => {
                self.fail(
                    event_loop,
                    format!("could not access surface buffer: {error}"),
                );
                return;
            }
        };
        if let Err(error) =
            self.network_state
                .draw(self.viewport, width.get(), height.get(), &mut buffer)
        {
            self.fail(event_loop, format!("could not render frame: {error}"));
            return;
        }
        if let Err(error) = buffer.present() {
            self.fail(
                event_loop,
                format!("could not present surface buffer: {error}"),
            );
        }
    }
}

impl ApplicationHandler<UserEvent> for PreviewApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.surface.is_none() {
            self.create_surface(event_loop);
        }
        if self.surface.is_some() && self.network_worker.is_none() {
            self.start_network(event_loop);
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::NetworkWake => self.apply_network_updates(),
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        self.cancel_pointer();
        self.surface = None;
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self
            .window
            .as_ref()
            .is_none_or(|window| window.id() != window_id)
        {
            return;
        }

        match event {
            WindowEvent::CloseRequested => {
                self.cancel_pointer();
                event_loop.exit();
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            WindowEvent::Resized(size) => self.handle_view_resize(size.width, size.height),
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = self
                    .window
                    .as_ref()
                    .map(|window| window.inner_size())
                    .unwrap_or_default();
                self.handle_view_resize(size.width, size.height);
            }
            WindowEvent::KeyboardInput { event, .. } => self.handle_key(&event),
            WindowEvent::CursorMoved { position, .. } => self.handle_cursor_moved(position),
            WindowEvent::CursorLeft { .. } => self.cursor_position = None,
            WindowEvent::MouseInput { state, button, .. } => {
                self.handle_mouse_input(state, button);
            }
            WindowEvent::Focused(false) => self.cancel_pointer(),
            _ => {}
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(worker) = self.network_worker.take() {
            worker.shutdown();
        }
    }
}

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
    if let Some(error) = app.fatal_error {
        return Err(error.into());
    }
    Ok(())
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
