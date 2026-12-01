//! Native window lifecycle for Noon's typed in-process execution path.
//!
//! This crate owns the OS event loop, window, wgpu surface/device/queue, resize,
//! realtime clock, native platform input collection, frame acquisition, submission,
//! and presentation. Semantic state, input declarations, lowering/runtime behavior,
//! and retained GPU rendering remain owned by their existing engine layers.

#![forbid(unsafe_code)]

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
mod blocking;
#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
pub use blocking::{run_scene, run_scene_with_config};

mod execution_source;
mod playback_controls;
mod pointer_input;
mod selection_overlay;
#[cfg(test)]
mod view_output;

#[cfg(test)]
fn observed_callbacks(scene: &noon::Scene, target: &noon::Mobject) -> RustHostCallbackTable {
    let id = noon_core::HostCallbackId::new(719);
    let mut callbacks = RustHostCallbackTable::new();
    callbacks
        .insert(id, |_| Ok::<(), std::io::Error>(()))
        .unwrap();
    callbacks
        .add_updater(
            &mut scene.integration_store().borrow_mut(),
            target.node_id(),
            id,
            0.0,
            None,
        )
        .unwrap();
    callbacks
}

#[cfg(feature = "audio")]
mod audio_output;

#[cfg(test)]
mod incremental_playback_tests;
#[cfg(test)]
mod realtime_tests;

#[cfg(feature = "latex")]
mod latex;
#[cfg(feature = "latex")]
pub use latex::{NativeLatexBackend, NativeLatexConfig};

#[cfg(test)]
use noon::integration::scene_execution;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
use noon::integration::scene_execution::ExecutionSession;
use noon::integration::{RendererPublication, TimelineWakeState};
use noon::{
    EvaluationError, ExecutionSessionCameraError, ExecutionSessionInputError, LiveContinuation,
    LiveProgram, RustHostCallbackError, RustHostCallbackTable, SceneExecution,
};
use noon_core::{
    Camera2DState, NativeEventOccurrence, NativeEventSource, NativeInputValue, NativeStateSource,
    Vec2,
};
use noon_render_wgpu::text::TextDeviceMetrics;
use noon_render_wgpu::{
    AuthoredViewOutput, Camera2D, GpuRenderer, InteractiveRetainedFrame, OverlayGpuState,
    RetainedFramePreparer, RetainedTextGpuState,
};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};

#[cfg(test)]
fn test_scene_from_store(mut store: noon_core::SemanticStore) -> noon::Scene {
    let members = store.scene_roots().collect::<Vec<_>>();
    let root = store.insert_family();
    for member in members {
        store.add_semantic_family_member(root, member).unwrap();
    }
    scene_execution::adopt_root(std::rc::Rc::new(std::cell::RefCell::new(store)), root).unwrap()
}

#[cfg(test)]
fn test_scene_from_root(
    store: noon_core::SemanticStore,
    root: noon_core::SemanticNodeId,
) -> noon::Scene {
    scene_execution::adopt_root(std::rc::Rc::new(std::cell::RefCell::new(store)), root).unwrap()
}
use winit::window::{Window, WindowId};

use execution_source::{NativeExecutionSource, PlaybackExecutionSource, StaticExecutionSource};

const CLEAR_COLOR: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// Minimal platform configuration for a native Noon viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeViewportConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// Opt in to session-owned cursor-anchored inspection zoom. Authored camera
    /// values and time remain unchanged; ordinary native viewports default off.
    pub inspection_zoom: bool,
    /// Enable native keyboard playback and viewer-audio controls for a complete
    /// finite replayable session. Authored scene buttons use the same commands.
    /// Space toggles playback, arrows seek five seconds or adjust volume,
    /// Page Up/Down select sections, Home restarts, and M toggles mute.
    pub playback_controls: bool,
    /// Immutable labels from the same authored Scene as the execution session.
    /// This metadata contains no playhead and never schedules execution.
    pub section_navigation: noon::SceneSectionNavigation,
}

impl Default for NativeViewportConfig {
    fn default() -> Self {
        Self {
            title: "Noon".to_owned(),
            width: 960,
            height: 540,
            inspection_zoom: false,
            playback_controls: false,
            section_navigation: noon::SceneSectionNavigation::default(),
        }
    }
}

#[derive(Debug)]
pub enum NativeHostError {
    AudioOutputUnavailable,
    Audio(String),
    PlaybackControlsUnavailable,
    Platform(String),
    Gpu(String),
    Runtime(EvaluationError),
    Callback(RustHostCallbackError),
    Camera(ExecutionSessionCameraError),
    Input(ExecutionSessionInputError),
    TranslationDrag(noon::TranslationDragError),
    Program(String),
    PointerFrame(noon::integration::PointerFrameError),
    Inspection(noon::InspectionNavigationError),
}

impl std::fmt::Display for NativeHostError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AudioOutputUnavailable => formatter.write_str(
                "native device audio requires the noon-native audio feature (#2263)",
            ),
            Self::Audio(message) => write!(formatter, "native audio error: {message}"),
            Self::PlaybackControlsUnavailable => formatter.write_str(
                "native playback controls require a freshly lowered finite scene without live execution edits, source continuations, required callbacks, retained history, or external input/effective drivers (#2263)",
            ),
            Self::Platform(message) => write!(formatter, "native platform error: {message}"),
            Self::Gpu(message) => write!(formatter, "native GPU error: {message}"),
            Self::Runtime(error) => error.fmt(formatter),
            Self::Callback(error) => error.fmt(formatter),
            Self::Camera(error) => error.fmt(formatter),
            Self::Input(error) => error.fmt(formatter),
            Self::TranslationDrag(error) => error.fmt(formatter),
            Self::PointerFrame(error) => error.fmt(formatter),
            Self::Inspection(error) => error.fmt(formatter),
            Self::Program(message) => write!(formatter, "native live program error: {message}"),
        }
    }
}

impl std::error::Error for NativeHostError {}

impl From<noon::integration::PointerFrameError> for NativeHostError {
    fn from(value: noon::integration::PointerFrameError) -> Self {
        Self::PointerFrame(value)
    }
}
impl From<noon::InspectionNavigationError> for NativeHostError {
    fn from(value: noon::InspectionNavigationError) -> Self {
        Self::Inspection(value)
    }
}

impl From<EvaluationError> for NativeHostError {
    fn from(value: EvaluationError) -> Self {
        Self::Runtime(value)
    }
}

impl From<RustHostCallbackError> for NativeHostError {
    fn from(value: RustHostCallbackError) -> Self {
        Self::Callback(value)
    }
}

impl From<ExecutionSessionCameraError> for NativeHostError {
    fn from(value: ExecutionSessionCameraError) -> Self {
        Self::Camera(value)
    }
}

impl From<ExecutionSessionInputError> for NativeHostError {
    fn from(value: ExecutionSessionInputError) -> Self {
        Self::Input(value)
    }
}

/// Run one consumed scene execution in a native OS window.
///
/// No serialization or language host participates in this path. The function owns
/// platform lifecycle until the viewport closes.
pub fn run(session: SceneExecution) -> Result<(), NativeHostError> {
    run_with_config(session, NativeViewportConfig::default())
}

/// Run one consumed scene execution with direct Rust host callables.
pub fn run_with_callbacks(
    session: SceneExecution,
    callbacks: RustHostCallbackTable,
) -> Result<(), NativeHostError> {
    run_with_callbacks_and_config(session, callbacks, NativeViewportConfig::default())
}

/// Run one consumed scene execution with explicit window configuration.
pub fn run_with_config(
    session: SceneExecution,
    config: NativeViewportConfig,
) -> Result<(), NativeHostError> {
    run_with_callbacks_and_config(session, RustHostCallbackTable::new(), config)
}

/// Run one consumed scene execution with direct Rust callbacks and viewport config.
pub fn run_with_callbacks_and_config(
    session: SceneExecution,
    callbacks: RustHostCallbackTable,
    config: NativeViewportConfig,
) -> Result<(), NativeHostError> {
    run_source(
        Box::new(StaticExecutionSource::new(session, callbacks)),
        config,
    )
}

/// Run one resumable Rust authoring continuation through the native viewport.
/// The shared player prepares bounded history ahead where admitted and retains
/// the original observed source for callbacks or causal input. No source rerun
/// is used for seeking; an observed source has no replay range.
pub fn run_live_program<C>(program: LiveProgram<C>) -> Result<(), NativeHostError>
where
    C: LiveContinuation + 'static,
    C::Error: std::fmt::Display,
{
    run_live_program_with_config(program, NativeViewportConfig::default())
}

/// Run one resumable Rust authoring continuation with explicit host configuration.
pub fn run_live_program_with_config<C>(
    program: LiveProgram<C>,
    config: NativeViewportConfig,
) -> Result<(), NativeHostError>
where
    C: LiveContinuation + 'static,
    C::Error: std::fmt::Display,
{
    run_live_program_with_callbacks_and_config(program, RustHostCallbackTable::new(), config)
}

/// Run one resumable Rust authoring continuation with direct Rust callbacks.
pub fn run_live_program_with_callbacks<C>(
    program: LiveProgram<C>,
    callbacks: RustHostCallbackTable,
) -> Result<(), NativeHostError>
where
    C: LiveContinuation + 'static,
    C::Error: std::fmt::Display,
{
    run_live_program_with_callbacks_and_config(program, callbacks, NativeViewportConfig::default())
}

/// Run one resumable Rust authoring continuation with explicit host configuration.
pub fn run_live_program_with_callbacks_and_config<C>(
    program: LiveProgram<C>,
    callbacks: RustHostCallbackTable,
    config: NativeViewportConfig,
) -> Result<(), NativeHostError>
where
    C: LiveContinuation + 'static,
    C::Error: std::fmt::Display,
{
    let source = PlaybackExecutionSource::new(program, callbacks)?;
    run_source(Box::new(source), config)
}

fn run_source(
    source: Box<dyn NativeExecutionSource>,
    config: NativeViewportConfig,
) -> Result<(), NativeHostError> {
    admit_source(source.as_ref(), &config)?;

    let event_loop =
        EventLoop::new().map_err(|error| NativeHostError::Platform(error.to_string()))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = NativeApp::from_source(source, config);
    let run_result = event_loop
        .run_app(&mut app)
        .map_err(|error| NativeHostError::Platform(error.to_string()));
    // The source can retain input-owned semantic attachments even after the
    // window closes. Retire them on either event-loop outcome before its owner
    // is dropped; external authoring handles may still retain the same arena.
    app.execution.retire_execution_source()?;
    run_result?;
    if let Some(error) = app.error.take() {
        return Err(error);
    }
    Ok(())
}

fn admit_source(
    source: &dyn NativeExecutionSource,
    config: &NativeViewportConfig,
) -> Result<(), NativeHostError> {
    // Profile admission precedes window/device allocation. The host must not
    // silently omit authored audio or consume a click without its control action.
    if source.session().has_audio() {
        #[cfg(not(feature = "audio"))]
        return Err(NativeHostError::AudioOutputUnavailable);
        #[cfg(feature = "audio")]
        audio_output::admit_profile(source)?;
    }
    if (config.playback_controls || source.session().has_playback_controls())
        && !source.playback_controls_available()
    {
        return Err(NativeHostError::PlaybackControlsUnavailable);
    }
    if config.width == 0 || config.height == 0 {
        return Err(NativeHostError::Platform(
            "initial viewport dimensions must be positive".to_owned(),
        ));
    }

    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct RealtimeClock {
    wall_origin: Instant,
    scene_origin: f64,
}

impl RealtimeClock {
    const fn new(wall_origin: Instant, scene_origin: f64) -> Self {
        Self {
            wall_origin,
            scene_origin,
        }
    }

    fn scene_time_at(self, now: Instant) -> f64 {
        self.scene_origin
            + now
                .saturating_duration_since(self.wall_origin)
                .as_secs_f64()
    }

    fn wall_deadline(self, scene_time: f64) -> Option<Instant> {
        let offset = scene_time - self.scene_origin;
        if !offset.is_finite() {
            return None;
        }
        if offset <= 0.0 {
            return Some(self.wall_origin);
        }
        let offset = Duration::try_from_secs_f64(offset).ok()?;
        self.wall_origin.checked_add(offset)
    }
}

struct NativeApp {
    execution: Box<dyn NativeExecutionSource>,
    config: NativeViewportConfig,
    window: Option<Arc<Window>>,
    gpu: Option<NativeGpu>,
    video: Option<noon_render_wgpu::VideoPresentation>,
    video_waiting: bool,
    video_pending_time: Option<f64>,
    realtime_clock: Option<RealtimeClock>,
    // Viewer intent and presentation admission on the existing host clock;
    // Runtime remains the only authored-time and replay authority.
    playback_paused: bool,
    playback_picture_pending: bool,
    finite_transport_end: Option<f64>,
    viewer_volume: f64,
    viewer_muted: bool,
    #[cfg(feature = "audio")]
    audio_output: Option<audio_output::NativeAudioOutput>,
    #[cfg(feature = "audio")]
    releasing_audio_output: Option<audio_output::NativeAudioOutput>,
    #[cfg(feature = "audio")]
    audio_picture_ready: bool,
    interaction_wall_origin: Instant,
    next_input_sequence: u64,
    pointer: pointer_input::PointerCollector,
    viewer_presentation: noon::integration::ViewerPresentation,
    force_full_redraw: bool,
    last_selection_presentation: Option<noon::integration::PointerSelectionPresentation>,
    error: Option<NativeHostError>,
    #[cfg(test)]
    exit_after_present: Option<f64>,
    #[cfg(test)]
    close_on_user_event: bool,
    #[cfg(test)]
    close_event_timeline: Option<TimelineWakeState>,
    #[cfg(test)]
    presented_frame_time: Option<f64>,
    #[cfg(test)]
    last_geometry_draw_calls: usize,
    #[cfg(test)]
    last_text_draw_calls: usize,
    #[cfg(test)]
    last_bloom_passes: [usize; 5],
}

// A deliberate runtime-incarnation handoff starts a new publication ordering
// domain. Retire disposable renderer state; never renumber source frame epochs.
fn reset_renderer_source(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    preparer: &mut RetainedFramePreparer,
    renderer: &mut GpuRenderer,
    text: &mut RetainedTextGpuState,
) {
    let camera = renderer.camera();
    let mut replacement = GpuRenderer::new(device, queue, format);
    replacement.copy_effect_program_cache_from(device, renderer);
    replacement.set_viewport(device, queue, size[0], size[1]);
    replacement.set_camera(queue, camera);
    *text = replacement.create_retained_text_state(device, queue);
    *renderer = replacement;
    *preparer = RetainedFramePreparer::new();
}

impl NativeApp {
    #[cfg(test)]
    fn new(session: SceneExecution, config: NativeViewportConfig) -> Self {
        Self::from_source(
            Box::new(StaticExecutionSource::new(
                session,
                RustHostCallbackTable::new(),
            )),
            config,
        )
    }

    #[cfg(test)]
    fn new_with_callbacks(
        session: SceneExecution,
        callbacks: RustHostCallbackTable,
        config: NativeViewportConfig,
    ) -> Self {
        Self::from_source(
            Box::new(StaticExecutionSource::new(session, callbacks)),
            config,
        )
    }

    fn from_source(source: Box<dyn NativeExecutionSource>, config: NativeViewportConfig) -> Self {
        let finite_transport_end = source.finite_transport_end().or_else(|| {
            source
                .session()
                .has_audio()
                .then(|| source.session().finite_timeline_end_time())
                .flatten()
        });
        Self {
            execution: source,
            config,
            window: None,
            gpu: None,
            video: None,
            video_waiting: false,
            video_pending_time: None,
            realtime_clock: None,
            playback_paused: false,
            playback_picture_pending: false,
            finite_transport_end,
            viewer_volume: 1.0,
            viewer_muted: false,
            #[cfg(feature = "audio")]
            audio_output: None,
            #[cfg(feature = "audio")]
            releasing_audio_output: None,
            #[cfg(feature = "audio")]
            audio_picture_ready: false,
            interaction_wall_origin: Instant::now(),
            next_input_sequence: 0,
            pointer: pointer_input::PointerCollector::default(),
            viewer_presentation: noon::integration::ViewerPresentation::default(),
            force_full_redraw: false,
            last_selection_presentation: None,
            error: None,
            #[cfg(test)]
            exit_after_present: None,
            #[cfg(test)]
            close_on_user_event: false,
            #[cfg(test)]
            close_event_timeline: None,
            #[cfg(test)]
            presented_frame_time: None,
            #[cfg(test)]
            last_geometry_draw_calls: 0,
            #[cfg(test)]
            last_text_draw_calls: 0,
            #[cfg(test)]
            last_bloom_passes: [0; 5],
        }
    }

    #[cfg(test)]
    fn session(&self) -> &ExecutionSession {
        self.execution.session()
    }

    #[cfg(test)]
    fn static_session_mut(&mut self) -> &mut ExecutionSession {
        self.execution
            .static_session_mut()
            .expect("static native test must own an execution session")
    }

    #[cfg(test)]
    fn exit_after_requested_present(&self) -> bool {
        self.exit_after_present
            .zip(self.presented_frame_time)
            .is_some_and(|(requested_time, presented_time)| {
                presented_time >= requested_time
                    && matches!(self.execution.timeline(), TimelineWakeState::Quiescent)
            })
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: NativeHostError) {
        #[cfg(feature = "audio")]
        {
            self.stop_audio();
        }
        if self.error.is_none() {
            self.error = Some(error);
        }
        event_loop.exit();
    }

    fn dispatch_state(
        &mut self,
        source: NativeStateSource,
        value: NativeInputValue,
    ) -> Result<(), NativeHostError> {
        self.execution.set_native_state_input(source, value)
    }

    fn dispatch_event(&mut self, source: NativeEventSource) -> Result<(), NativeHostError> {
        let sequence = self.next_input_sequence;
        let next = sequence.checked_add(1).ok_or_else(|| {
            NativeHostError::Platform("native input event sequence exhausted".to_owned())
        })?;
        self.execution
            .emit_native_event(NativeEventOccurrence::new(sequence, source))?;
        self.next_input_sequence = next;
        Ok(())
    }

    fn dispatch_viewport_size(
        &mut self,
        window: &Window,
        size: PhysicalSize<u32>,
    ) -> Result<(), NativeHostError> {
        let logical = size.to_logical::<f32>(window.scale_factor());
        self.dispatch_state(
            NativeStateSource::ViewportSize,
            NativeInputValue::Vec2(Vec2::new(logical.width, logical.height)),
        )
    }

    fn dispatch_keyboard(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
    ) -> Result<(), NativeHostError> {
        let PhysicalKey::Code(code) = physical_key else {
            return Ok(());
        };
        let code = native_key_code(code);
        let pressed = state == ElementState::Pressed;
        self.dispatch_state(
            NativeStateSource::Key { code: code.clone() },
            NativeInputValue::Bool(pressed),
        )?;
        self.dispatch_event(if pressed {
            NativeEventSource::KeyPress { code }
        } else {
            NativeEventSource::KeyRelease { code }
        })
    }

    fn realtime_clock_for_timeline(
        &mut self,
        timeline: TimelineWakeState,
        now: Instant,
    ) -> Option<RealtimeClock> {
        if self.playback_paused
            || self.playback_picture_pending
            || !self.execution.presentation_ready()
            || self.execution.buffering()
        {
            return None;
        }
        if matches!(timeline, TimelineWakeState::Quiescent) {
            // Publication/continuation barriers suppress timeline wakes but
            // do not pause an unfinished source. Retire only genuinely idle
            // playback, so a later independent activation gets a fresh epoch.
            if !self.execution.source_active() {
                self.realtime_clock = None;
            }
            return None;
        }
        if self.realtime_clock.is_none() {
            #[cfg(feature = "audio")]
            if self.audio_remaining() {
                // Cold preparation and suspension hold both consumers. The
                // first admitted device buffer supplies one common wall anchor;
                // only this existing native clock advances the scene.
                self.realtime_clock = self.audio_output.as_ref().and_then(|output| output.clock());
                return self.realtime_clock;
            }
            self.realtime_clock = Some(RealtimeClock::new(now, self.execution.frame_time()));
        }
        self.realtime_clock
    }

    fn resume_ready_preserving_clock(&mut self, now: Instant) -> Result<bool, NativeHostError> {
        let identity = self.execution.session().runtime_identity();
        let was_buffering = self.execution.buffering();
        let demand = if self.playback_paused
            || self.playback_picture_pending
            || self.execution.buffering()
        {
            self.execution.frame_time()
        } else {
            self.realtime_clock
                .map_or(self.execution.frame_time(), |clock| {
                    clock.scene_time_at(now)
                })
                .max(self.execution.frame_time())
        };
        let resumed = self.execution.prepare_until(demand + 1.0)?;
        self.sync_playback_presentation(identity, now)?;
        if let Some(programs) = self.execution.pending_effect_programs().map(<[_]>::to_vec) {
            if let Some(gpu) = self.gpu.as_mut() {
                let request = gpu
                    .renderer
                    .effect_module_preparation(&gpu.device, &programs);
                let prepared = pollster::block_on(request.prepare())
                    .map_err(|e| NativeHostError::Gpu(e.to_string()))?;
                gpu.renderer
                    .cache_effect_programs(&gpu.device, &prepared)
                    .map_err(|e| NativeHostError::Gpu(e.to_string()))?;
                self.execution.publish_prepared_effects()?;
                gpu.prepared_effect_modules = Some(prepared);
            }
        }
        self.finite_transport_end = self.execution.finite_transport_end().or_else(|| {
            self.execution
                .session()
                .has_audio()
                .then(|| self.execution.session().finite_timeline_end_time())
                .flatten()
        });
        let _ = self.realtime_clock_for_timeline(self.execution.timeline(), now);
        if resumed || was_buffering != self.execution.buffering() {
            self.update_playback_title();
        }
        Ok(resumed)
    }

    fn sync_playback_presentation(
        &mut self,
        previous: noon::integration::RuntimeIdentity,
        now: Instant,
    ) -> Result<(), NativeHostError> {
        if self.execution.session().runtime_identity() != previous {
            self.video = None;
            self.video_waiting = false;
            self.video_pending_time = None;
            // Retire the collector's old contact and physical receipt. Never
            // retag a historical pointer edge for the causal source incarnation.
            self.pointer_source_changed()?;
            if let Some(gpu) = &mut self.gpu {
                if gpu.preparer.last_applied_publication().is_some() {
                    let format = if gpu.working_profile == noon_core::ViewColorProfile::LinearHdr {
                        wgpu::TextureFormat::Rgba16Float
                    } else {
                        gpu.config.format
                    };
                    reset_renderer_source(
                        &gpu.device,
                        &gpu.queue,
                        format,
                        [gpu.config.width, gpu.config.height],
                        &mut gpu.preparer,
                        &mut gpu.renderer,
                        &mut gpu.text_state,
                    );
                    gpu.prepared_effect_modules = None;
                }
            }
            self.last_selection_presentation = None;
            self.force_full_redraw = true;
        }
        if self.execution.take_clock_reanchor() {
            self.realtime_clock = if self.playback_paused || self.playback_picture_pending {
                None
            } else {
                Some(RealtimeClock::new(
                    now.max(Instant::now()),
                    self.execution.frame_time(),
                ))
            };
        }
        if self.execution.buffering() || !self.execution.presentation_ready() {
            self.realtime_clock = None;
        }
        Ok(())
    }

    fn attach_video(&mut self) -> Result<(), NativeHostError> {
        let videos = self.execution.session().video_rasters();
        if self.video.is_none() && !videos.is_empty() {
            let window = Arc::downgrade(self.window.as_ref().expect("video host owns a window"));
            self.video = Some(
                noon_render_wgpu::VideoPresentation::new(
                    videos,
                    Arc::new(move || {
                        if let Some(window) = window.upgrade() {
                            window.request_redraw();
                        }
                    }),
                )
                .map_err(|error| NativeHostError::Program(error.to_string()))?,
            );
        }
        Ok(())
    }

    fn video_ready(&mut self, target: f64) -> Result<bool, NativeHostError> {
        if let Some(video) = self.video.as_mut() {
            self.video_waiting = !video
                .prepare_realtime(target)
                .map_err(|error| NativeHostError::Program(error.to_string()))?;
        }
        Ok(!self.video_waiting)
    }

    fn advance_with_video(&mut self, target: f64) -> Result<(), NativeHostError> {
        if self.video_ready(target)? {
            self.execution.advance_to(target)
        } else {
            self.video_pending_time = Some(target);
            self.playback_picture_pending = true;
            self.realtime_clock = None;
            self.force_full_redraw = true;
            #[cfg(feature = "audio")]
            self.release_audio();
            self.update_playback_title();
            Ok(())
        }
    }

    fn advance_realtime_timeline(&mut self, now: Instant) -> Result<(), NativeHostError> {
        if self.playback_paused || self.playback_picture_pending {
            return Ok(());
        }
        self.resume_ready_preserving_clock(now)?;
        let timeline = self.execution.timeline();
        let Some(clock) = self.realtime_clock_for_timeline(timeline, now) else {
            return Ok(());
        };
        let requested = clock.scene_time_at(now).max(self.execution.frame_time());
        let requested = self
            .finite_transport_end
            .map_or(requested, |end| requested.min(end));
        let was_finished = self.execution.playback_finished();
        let was_buffering = self.execution.buffering();
        let identity = self.execution.session().runtime_identity();
        match timeline {
            TimelineWakeState::Continuous => self.advance_with_video(requested)?,
            TimelineWakeState::Deadline(scene_time) => {
                if clock
                    .wall_deadline(scene_time)
                    .is_some_and(|deadline| deadline <= now)
                {
                    self.advance_with_video(requested.max(scene_time))?;
                }
            }
            TimelineWakeState::Quiescent => {
                unreachable!("quiescent timeline has no realtime clock")
            }
        }
        self.sync_playback_presentation(identity, now)?;
        // Neither required callbacks nor ordinary source continuations are an
        // intentional pause. Their wall time stays in this epoch and is sampled
        // on the next available wake; it is never subtracted from playback.
        let _ = self.realtime_clock_for_timeline(self.execution.timeline(), now);
        if (!was_finished && self.execution.playback_finished())
            || was_buffering != self.execution.buffering()
        {
            self.update_playback_title();
        }
        Ok(())
    }

    fn redraw(&mut self) -> Result<(), NativeHostError> {
        let Some(window) = self.window.as_ref().cloned() else {
            return Ok(());
        };
        if !self.gpu.as_ref().is_some_and(|gpu| gpu.drawable) {
            return Ok(());
        }

        self.resume_ready_preserving_clock(Instant::now())?;
        if !self.execution.presentation_ready() {
            return Ok(());
        }
        self.attach_video()?;
        let video_was_waiting = self.video_waiting;
        if !self.video_ready(
            self.video_pending_time
                .unwrap_or_else(|| self.execution.frame_time()),
        )? {
            self.update_playback_title();
            return Ok(());
        }
        if let Some(target) = self.video_pending_time.take() {
            self.execution.advance_to(target)?;
            #[cfg(feature = "audio")]
            self.prepare_audio()?;
        }
        if video_was_waiting {
            self.update_playback_title();
        }
        if !self.publication_pending()
            && (self.playback_paused
                || self.execution.buffering()
                || matches!(self.execution.timeline(), TimelineWakeState::Quiescent))
            && !self.execution.session().interactions_active()
            && !self.execution.session().viewer_inspection_active()
        {
            return Ok(());
        }
        let camera = self.execution.camera()?;
        let acquired = {
            let gpu = self
                .gpu
                .as_mut()
                .expect("drawable native host must own GPU state");
            gpu.set_camera(camera)?;
            gpu.acquire(window.clone())?
        };
        let acquired = match acquired {
            NativeSurfaceAcquisition::Ready(frame) => frame,
            NativeSurfaceAcquisition::Deferred => return Ok(()),
            NativeSurfaceAcquisition::Reset => {
                self.rebind_pointer_view()?;
                return Ok(());
            }
        };
        // Surface acquisition can block on presentation. Sample the clock only
        // AFTER it succeeds, not the old timestamp from before that wait.
        let now = Instant::now();
        self.advance_realtime_timeline(now)?;
        if self.video_waiting {
            return Ok(());
        }
        // Reaching a frontier may transfer an already-staged publication to the
        // observed owner. Complete its device handshake before drawing that head.
        self.resume_ready_preserving_clock(now)?;
        self.execution.advance_interactions(
            now.saturating_duration_since(self.interaction_wall_origin)
                .as_secs_f64(),
        )?;
        let mut acquired = Some(acquired);
        const MAX_RETAINED_ENDPOINTS: usize = 64;
        for pass in 0..=MAX_RETAINED_ENDPOINTS {
            let camera = self.execution.camera()?;
            let inset_views = self.execution.inset_2d_views()?;
            self.gpu
                .as_mut()
                .expect("drawable native host must own GPU state")
                .set_camera(camera)?;
            // Capture exactly the view about to be drawn, but do not install it as
            // a receipt until queue submission and presentation have succeeded.
            let frame_size = {
                let gpu = self.gpu.as_ref().expect("drawable native GPU");
                PhysicalSize::new(gpu.config.width, gpu.config.height)
            };
            let pointer_frame =
                self.capture_pointer_presentation(frame_size, window.scale_factor())?;
            let viewport_aspect = {
                let gpu = self
                    .gpu
                    .as_ref()
                    .expect("drawable native host must own GPU state");
                gpu_viewport_aspect(gpu.config.width, gpu.config.height)?
            };
            let viewport_bounds = camera
                .viewport_bounds(viewport_aspect)
                .ok_or_else(|| NativeHostError::Gpu("camera viewport is invalid".to_owned()))?;
            let mut view_bounds = vec![viewport_bounds];
            view_bounds.extend(
                inset_views
                    .iter()
                    .copied()
                    .filter_map(noon_core::Inset2DViewState::camera_bounds),
            );
            let visibility = self.execution.query_viewports(&view_bounds);
            let highlight = self.execution.session().pointer_selection_presentation();
            let overlay = selection_overlay::prepare_highlight(highlight.as_ref())?;
            let force_full_redraw = self.force_full_redraw && pass == 0;
            let endpoint = self
                .execution
                .pending_endpoint()
                .filter(|_| pass < MAX_RETAINED_ENDPOINTS);
            let spatial_camera = self.execution.session().inspection_spatial_camera()?;
            let pick_view = self.capture_viewer_pick_frame(
                &pointer_frame,
                spatial_camera.map(|(_, camera)| camera),
                force_full_redraw,
            );
            let samples = self.execution.session().viewer_indications();
            let gpu = self
                .gpu
                .as_mut()
                .expect("drawable native host must own GPU state");
            let mut rebind_after_present = false;
            #[cfg(feature = "audio")]
            let mut presented_submission = None;
            let presented = self.execution.with_viewer_renderer_publication(
                &samples,
                spatial_camera,
                &self.viewer_presentation,
                &mut |mut publication| {
                    if force_full_redraw {
                        publication.invalidate_all();
                    }
                    gpu.prepare_working_profile(&publication, !inset_views.is_empty(), camera)?;
                    pollster::block_on(
                        gpu.renderer
                            .prepare_effect_programs(&gpu.device, &publication),
                    )
                    .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    gpu.prepared_effect_modules = None;
                    gpu.overlay.update(&gpu.device, &gpu.queue, overlay);
                    gpu.renderer
                        .prepare_spatial(&gpu.device, &gpu.queue, &publication)
                        .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    let metrics = gpu.text_metrics(camera)?;
                    gpu.preparer.set_inset_views_active(!inset_views.is_empty());
                    gpu.renderer
                        .set_inset_2d_views(
                            &gpu.device,
                            &gpu.queue,
                            &mut gpu.text_state,
                            &inset_views,
                        )
                        .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    let derived = gpu
                        .preparer
                        .prepare_transient_presentations_visible(
                            &publication,
                            visibility.object_indices(),
                        )
                        .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    // Glow can contribute outside the semantic object's hit bounds.
                    // Query the existing renderer-derived source set, then keep its
                    // ordinary painter slot in the retained GPU preparation.
                    let mut viewer_visible = Vec::new();
                    let visible = if samples.is_empty() {
                        visibility.object_indices()
                    } else {
                        // A group pulse may move a member into the viewport. Include
                        // those affected rows without refitting the authored index.
                        viewer_visible.extend_from_slice(visibility.object_indices());
                        viewer_visible.extend(samples.iter().filter_map(|sample| {
                            let index = publication.object_index(sample.object)?;
                            let bounds = publication.object_bounds(index)?;
                            view_bounds
                                .iter()
                                .any(|view| {
                                    view.min.x <= bounds.max.x
                                        && bounds.min.x <= view.max.x
                                        && view.min.y <= bounds.max.y
                                        && bounds.min.y <= view.max.y
                                })
                                .then_some(index)
                        }));
                        viewer_visible
                            .sort_unstable_by_key(|&index| publication.painter_rank(index));
                        viewer_visible.dedup();
                        &viewer_visible
                    };
                    let glow_visible = gpu
                        .renderer
                        .effect_source_visibility(&publication, visible)
                        .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    let prepared = gpu
                        .preparer
                        .prepare_planned_publication_visible(
                            &gpu.device,
                            &publication,
                            glow_visible,
                            metrics,
                        )
                        .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    gpu.renderer.upload_retained(
                        &gpu.device,
                        &gpu.queue,
                        &prepared,
                        &mut gpu.text_state,
                    );
                    if let Some(video) = self.video.as_ref() {
                        video
                            .upload(&mut gpu.renderer, &gpu.queue)
                            .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    }
                    if !derived.slots.is_empty() {
                        gpu.renderer
                            .upload_derived(&gpu.device, &gpu.queue, &derived);
                    }
                    let retained = publication.context();
                    if let Some(expected) = endpoint {
                        if retained != expected {
                            return Err(NativeHostError::Program(
                                "retained endpoint changed during native frame preparation"
                                    .to_owned(),
                            ));
                        }
                        return Ok(retained);
                    }
                    let (surface_texture, reconfigure_after_present) = acquired
                        .take()
                        .expect("final pass owns the acquired native surface");
                    let view = surface_texture
                        .texture
                        .create_view(&wgpu::TextureViewDescriptor::default());
                    let mut encoder =
                        gpu.device
                            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                label: Some("Noon native frame"),
                            });
                    let clear = noon_render_wgpu::authored_clear_color(
                        CLEAR_COLOR,
                        publication.color_profile(),
                    );
                    let no_overlay = OverlayGpuState::default();
                    // Endpoint drains above retain the same surface and renderer; only
                    // the final bounded pass may create a glow capture/blur workload.
                    gpu.renderer
                        .prepare_retained_effects(
                            &gpu.device,
                            &gpu.queue,
                            &mut encoder,
                            &prepared,
                            &gpu.text_state,
                            &publication,
                            clear,
                            noon_render_wgpu::DEFAULT_EFFECT_TEXTURE_BUDGET,
                        )
                        .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    let strength = publication.playback_motion_blur();
                    gpu.renderer.prepare_playback_motion_blur(
                        &gpu.device,
                        &gpu.queue,
                        (strength > 0.0).then(|| {
                            now.saturating_duration_since(self.interaction_wall_origin)
                                .as_secs_f64()
                                * 1000.0
                        }),
                        publication.frame().time,
                        strength,
                    );
                    let _draw = gpu
                        .renderer
                        .encode_retained_with_transient_presentations_and_overlay(
                            &mut encoder,
                            gpu.view_output.scene_view(&view),
                            InteractiveRetainedFrame {
                                prepared: &prepared,
                                text: &gpu.text_state,
                                transient: Some(&derived),
                                overlay: if gpu.view_output.is_hdr() {
                                    &no_overlay
                                } else {
                                    &gpu.overlay
                                },
                            },
                            clear,
                            None,
                        )
                        .map_err(|error| {
                            gpu.renderer.invalidate_effect_captures();
                            gpu.view_output.invalidate();
                            NativeHostError::Gpu(error.to_string())
                        })?;
                    #[cfg(test)]
                    {
                        self.last_geometry_draw_calls = _draw.geometry.draw_calls;
                        self.last_text_draw_calls = _draw.text.draw_calls;
                    }
                    let _view_work = gpu
                        .view_output
                        .resolve(
                            &gpu.device,
                            &gpu.queue,
                            &mut encoder,
                            &mut gpu.renderer,
                            &publication,
                            f64::from(camera.height),
                            &gpu.overlay,
                            &surface_texture.texture,
                        )
                        .map_err(|e| NativeHostError::Gpu(e.to_string()))?;
                    #[cfg(test)]
                    {
                        self.last_bloom_passes = _view_work.passes;
                    }
                    window.pre_present_notify();
                    let _submission = gpu.queue.submit(Some(encoder.finish()));
                    gpu.queue.present(surface_texture);
                    if reconfigure_after_present {
                        gpu.surface.configure(&gpu.device, &gpu.config);
                    }
                    #[cfg(feature = "audio")]
                    {
                        presented_submission = Some(_submission);
                    }
                    if reconfigure_after_present {
                        rebind_after_present = true;
                    }
                    Ok(retained)
                },
            )?;
            self.viewer_presentation.presented(&samples, spatial_camera);
            if endpoint.is_some() {
                // Retain the endpoint in the same renderer before releasing the
                // source. No picture or pointer receipt was displayed for it.
                self.execution.admit_retained_publication(presented)?;
                self.advance_realtime_timeline(now)?;
                if self.video_waiting {
                    return Ok(());
                }
                continue;
            }
            debug_assert_eq!(pointer_frame.publication(), presented);
            self.execution.admit_presented_frame(&pointer_frame)?;
            #[cfg(feature = "audio")]
            if !self.audio_picture_ready {
                if let Some(output) = self.audio_output.as_ref() {
                    // One cold/resume barrier, never a per-frame GPU fence.
                    gpu.device
                        .poll(wgpu::PollType::Wait {
                            submission_index: presented_submission,
                            timeout: Some(Duration::from_secs(10)),
                        })
                        .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                    self.audio_picture_ready = true;
                    if self.releasing_audio_output.is_none() && !self.playback_paused {
                        output.admit();
                    }
                }
            }

            self.pointer.presented_viewer = pick_view;
            self.pointer.presented = Some(pointer_frame);
            self.pointer.refresh_pending = false;
            self.last_selection_presentation = highlight;
            #[cfg(test)]
            {
                self.presented_frame_time = Some(self.execution.frame_time());
            }
            self.force_full_redraw = false;
            self.playback_picture_pending = false;
            if rebind_after_present {
                // The submitted image belongs to the old surface configuration.
                self.rebind_pointer_view()?;
            }
            return Ok(());
        }
        unreachable!("the final bounded preparation pass always presents")
    }

    fn set_wait_mode(&self, event_loop: &ActiveEventLoop, flow: ControlFlow) {
        #[cfg(feature = "audio")]
        let flow = self.audio_control_flow(flow);
        event_loop.set_control_flow(flow);
    }

    fn publication_pending(&self) -> bool {
        self.force_full_redraw
            || self.execution.frame_pending()
            || self.selection_overlay_pending()
            || self.pointer.refresh_pending
            || (self.execution.session().has_native_pointer_subscribers()
                && self
                    .pointer
                    .presented
                    .as_ref()
                    .is_some_and(|frame| frame.needs_input_refresh(self.execution.session())))
    }

    /// Bind runtime invalidation consumption to a successful surface acquisition.
    ///
    /// A timeout, occlusion, or surface recovery leaves the session's pending
    /// publication intact so the next acquired surface receives the same changes.
    #[cfg(test)]
    fn take_renderer_publication_after_acquire<T>(
        execution: &mut dyn NativeExecutionSource,
        force_full_redraw: bool,
        acquired: Option<T>,
    ) -> Option<(T, RendererPublication<'_>)> {
        let acquired = acquired?;
        let mut publication = execution.take_renderer_publication();
        if force_full_redraw {
            publication.invalidate_all();
        }
        // An acquired overlay-only redraw must redraw the retained scene too:
        // surface contents are not retained, and clearing selection must erase it.
        Some((acquired, publication))
    }
}

impl ApplicationHandler for NativeApp {
    #[cfg(test)]
    fn user_event(&mut self, event_loop: &ActiveEventLoop, _event: ()) {
        if self.close_on_user_event {
            self.close_on_user_event = false;
            self.close_event_timeline = Some(self.execution.timeline());
            let window = self
                .window
                .as_ref()
                .expect("close fixture owns a window")
                .id();
            self.window_event(event_loop, window, WindowEvent::CloseRequested);
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(feature = "audio")]
        if let Err(error) = self.suspend_audio(Instant::now()) {
            self.fail(event_loop, error);
            return;
        }
        if let Err(error) = self
            .pointer_focus_lost()
            .and_then(|()| self.rebind_pointer_view())
        {
            self.fail(event_loop, error);
        }
        self.gpu = None;
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            let attributes = Window::default_attributes()
                .with_title(self.config.title.clone())
                .with_inner_size(PhysicalSize::new(self.config.width, self.config.height));
            let window = match event_loop.create_window(attributes) {
                Ok(window) => Arc::new(window),
                Err(error) => {
                    self.fail(event_loop, NativeHostError::Platform(error.to_string()));
                    return;
                }
            };
            if let Err(error) = self.dispatch_viewport_size(&window, window.inner_size()) {
                self.fail(event_loop, error);
                return;
            }
            self.window = Some(window);
        }

        if let Err(error) = self.attach_video() {
            self.fail(event_loop, error);
            return;
        }
        if self.gpu.is_none() {
            let window = self
                .window
                .as_ref()
                .expect("resumed native host must own a window")
                .clone();
            let camera = match self.execution.camera() {
                Ok(camera) => camera,
                Err(error) => {
                    self.fail(event_loop, error);
                    return;
                }
            };
            match pollster::block_on(NativeGpu::new(window, camera)) {
                Ok(gpu) => {
                    self.gpu = Some(gpu);
                    self.force_full_redraw = true;
                }
                Err(error) => self.fail(event_loop, error),
            }
        }
        #[cfg(feature = "audio")]
        if self.error.is_none() {
            if let Err(error) = self.prepare_audio() {
                self.fail(event_loop, error);
            }
        }
        self.update_playback_title();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.as_ref().cloned() else {
            return;
        };
        if window.id() != window_id {
            return;
        }

        match event {
            WindowEvent::CloseRequested => {
                #[cfg(feature = "audio")]
                {
                    self.stop_audio();
                }
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                #[cfg(feature = "audio")]
                if size.width == 0 || size.height == 0 {
                    if let Err(error) = self.suspend_audio(Instant::now()) {
                        self.fail(event_loop, error);
                        return;
                    }
                }
                if let Err(error) = self.dispatch_viewport_size(&window, size) {
                    self.fail(event_loop, error);
                    return;
                }
                let camera = match self.execution.camera() {
                    Ok(camera) => camera,
                    Err(error) => {
                        self.fail(event_loop, error);
                        return;
                    }
                };
                if let Some(gpu) = self.gpu.as_mut() {
                    if let Err(error) = gpu.resize(size, camera) {
                        self.fail(event_loop, error);
                        return;
                    }
                    self.force_full_redraw = true;
                }
                if let Err(error) = self.rebind_pointer_view() {
                    self.fail(event_loop, error);
                }
                #[cfg(feature = "audio")]
                if size.width > 0 && size.height > 0 && self.error.is_none() {
                    if let Err(error) = self.prepare_audio() {
                        self.fail(event_loop, error);
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Err(error) = self.pointer_scale_changed(window.inner_size(), scale_factor) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::Moved(_) => {
                // A window-system move can invalidate the cached local cursor
                // before a new CursorMoved event is delivered.
                if let Err(error) = self.rebind_pointer_view() {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.pointer.modifiers = modifiers.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Err(error) = self.dispatch_pointer_position(
                    position,
                    window.inner_size(),
                    window.scale_factor(),
                ) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                // This shell does not promise cross-platform OS capture. Leaving
                // the surface explicitly cancels, rather than risking a stuck drag.
                if let Err(error) = self.pointer_left() {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::Focused(false) => {
                if let Err(error) = self.pointer_focus_lost() {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let result = self
                    .dispatch_playback_key(event.physical_key, event.state, event.repeat)
                    .and_then(|handled| {
                        if handled {
                            Ok(())
                        } else {
                            self.dispatch_keyboard(event.physical_key, event.state)
                        }
                    });
                if let Err(error) = result {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Err(error) = self.dispatch_inspection_scroll(
                    delta,
                    window.inner_size(),
                    window.scale_factor(),
                ) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Err(error) = self.dispatch_pointer_button(
                    button,
                    state,
                    window.inner_size(),
                    window.scale_factor(),
                ) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw() {
                    self.fail(event_loop, error);
                }
                #[cfg(test)]
                if self.exit_after_requested_present() {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(feature = "audio")]
        if let Err(error) = self.check_audio(Instant::now()) {
            self.fail(event_loop, error);
            return;
        }
        let Some(window) = self.window.as_ref().cloned() else {
            self.set_wait_mode(event_loop, ControlFlow::Wait);
            return;
        };
        if !self.gpu.as_ref().is_some_and(|gpu| gpu.drawable) {
            self.set_wait_mode(event_loop, ControlFlow::Wait);
            return;
        }

        if let Err(error) = self.resume_ready_preserving_clock(Instant::now()) {
            self.fail(event_loop, error);
            return;
        }
        #[cfg(test)]
        if self.exit_after_requested_present() {
            event_loop.exit();
            return;
        }
        if self.video_waiting {
            self.set_wait_mode(event_loop, ControlFlow::Wait);
            return;
        }
        if self.publication_pending() {
            window.request_redraw();
            self.set_wait_mode(event_loop, ControlFlow::Wait);
            return;
        }

        if self.execution.session().interactions_active()
            || self.execution.session().viewer_inspection_active()
        {
            window.request_redraw();
            self.set_wait_mode(event_loop, ControlFlow::Poll);
            return;
        }
        if self.playback_paused {
            self.set_wait_mode(event_loop, ControlFlow::Wait);
            return;
        }
        let timeline = self.execution.timeline();
        let now = Instant::now();
        let clock = self.realtime_clock_for_timeline(timeline, now);
        #[cfg(feature = "audio")]
        if clock.is_none() && self.audio_picture_ready && self.audio_remaining() {
            // The prepared picture is already visible. Wait for the admitted
            // device anchor without repeatedly redrawing a frozen scene.
            self.set_wait_mode(event_loop, ControlFlow::Wait);
            return;
        }
        match timeline {
            TimelineWakeState::Continuous => {
                window.request_redraw();
                self.set_wait_mode(event_loop, ControlFlow::Poll);
            }
            TimelineWakeState::Deadline(scene_time) => {
                let Some(clock) = clock else {
                    window.request_redraw();
                    self.set_wait_mode(event_loop, ControlFlow::Wait);
                    return;
                };
                let Some(deadline) = clock.wall_deadline(scene_time) else {
                    self.set_wait_mode(event_loop, ControlFlow::Wait);
                    return;
                };
                if deadline <= now {
                    window.request_redraw();
                    self.set_wait_mode(event_loop, ControlFlow::Wait);
                } else {
                    self.set_wait_mode(event_loop, ControlFlow::WaitUntil(deadline));
                }
            }
            TimelineWakeState::Quiescent => {
                self.set_wait_mode(event_loop, ControlFlow::Wait);
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        #[cfg(feature = "audio")]
        {
            self.stop_audio();
        }
    }
}

enum NativeSurfaceAcquisition {
    Ready((wgpu::SurfaceTexture, bool)),
    Deferred,
    Reset,
}

struct NativeGpu {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    drawable: bool,
    preparer: RetainedFramePreparer,
    text_state: RetainedTextGpuState,
    renderer: GpuRenderer,
    prepared_effect_modules: Option<noon_render_wgpu::PreparedEffectPrograms>,
    overlay: OverlayGpuState,
    view_output: AuthoredViewOutput,
    working_profile: noon_core::ViewColorProfile,
}

impl NativeGpu {
    async fn new(window: Arc<Window>, camera: Camera2DState) -> Result<Self, NativeHostError> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(window)
            .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                apply_limit_buckets: false,
            })
            .await
            .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Noon native GPU device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })
            .await
            .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
        let config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| {
                NativeHostError::Gpu("surface has no supported configuration".to_owned())
            })?;
        surface.configure(&device, &config);

        let mut renderer = GpuRenderer::new(&device, &queue, config.format);
        renderer.set_viewport(&device, &queue, width, height);
        renderer.set_camera(&queue, camera_for_viewport(camera, width, height)?);

        let text_state = renderer.create_retained_text_state(&device, &queue);
        let view_output = AuthoredViewOutput::new(
            &adapter,
            &device,
            config.format,
            noon_render_wgpu::OutputTransfer::Direct,
        );
        Ok(Self {
            instance,
            surface,
            device,
            queue,
            config,
            drawable: size.width > 0 && size.height > 0,
            preparer: RetainedFramePreparer::new(),
            text_state,
            renderer,
            prepared_effect_modules: None,
            overlay: OverlayGpuState::default(),
            view_output,
            working_profile: noon_core::ViewColorProfile::Compatibility,
        })
    }

    fn resize(
        &mut self,
        size: PhysicalSize<u32>,
        camera: Camera2DState,
    ) -> Result<(), NativeHostError> {
        self.drawable = size.width > 0 && size.height > 0;
        if !self.drawable {
            return Ok(());
        }
        if self.working_profile == noon_core::ViewColorProfile::LinearHdr {
            AuthoredViewOutput::validate_extent(&self.device, [size.width, size.height])
                .map_err(|e| NativeHostError::Gpu(e.to_string()))?;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.device, &self.config);
        self.renderer
            .set_viewport(&self.device, &self.queue, size.width, size.height);
        self.renderer.set_camera(
            &self.queue,
            camera_for_viewport(camera, size.width, size.height)?,
        );
        Ok(())
    }

    fn prepare_working_profile(
        &mut self,
        publication: &RendererPublication<'_>,
        insets_active: bool,
        camera: Camera2DState,
    ) -> Result<(), NativeHostError> {
        let profile = self
            .view_output
            .prepare(
                &self.device,
                publication,
                insets_active,
                [self.config.width, self.config.height],
            )
            .map_err(|e| NativeHostError::Gpu(e.to_string()))?;
        if profile != self.working_profile {
            let format = if profile == noon_core::ViewColorProfile::LinearHdr {
                wgpu::TextureFormat::Rgba16Float
            } else {
                self.config.format
            };
            let mut renderer = GpuRenderer::new(&self.device, &self.queue, format);
            renderer.copy_effect_program_cache_from(&self.device, &self.renderer);
            renderer.set_viewport(
                &self.device,
                &self.queue,
                self.config.width,
                self.config.height,
            );
            self.text_state = renderer.create_retained_text_state(&self.device, &self.queue);
            self.renderer = renderer;
            self.preparer = RetainedFramePreparer::new();
            self.working_profile = profile;
        }
        self.set_camera(camera)
    }

    fn set_camera(&mut self, camera: Camera2DState) -> Result<(), NativeHostError> {
        if !self.drawable {
            return Ok(());
        }
        self.renderer.set_camera(
            &self.queue,
            camera_for_viewport(camera, self.config.width, self.config.height)?,
        );
        Ok(())
    }

    fn text_metrics(&self, camera: Camera2DState) -> Result<TextDeviceMetrics, NativeHostError> {
        let pixels_per_world = self.config.height as f32 / camera.height;
        TextDeviceMetrics::uniform(pixels_per_world)
            .and_then(|metrics| {
                metrics.with_world_origin_pixels(Vec2::new(
                    self.config.width as f32 * 0.5 - camera.center.x * pixels_per_world,
                    self.config.height as f32 * 0.5 + camera.center.y * pixels_per_world,
                ))
            })
            .map_err(|error| NativeHostError::Gpu(error.to_string()))
    }

    fn acquire(
        &mut self,
        window: Arc<Window>,
    ) -> Result<NativeSurfaceAcquisition, NativeHostError> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => {
                Ok(NativeSurfaceAcquisition::Ready((texture, false)))
            }
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                Ok(NativeSurfaceAcquisition::Ready((texture, true)))
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                Ok(NativeSurfaceAcquisition::Deferred)
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                Ok(NativeSurfaceAcquisition::Reset)
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                self.surface = self
                    .instance
                    .create_surface(window)
                    .map_err(|error| NativeHostError::Gpu(error.to_string()))?;
                self.surface.configure(&self.device, &self.config);
                Ok(NativeSurfaceAcquisition::Reset)
            }
            wgpu::CurrentSurfaceTexture::Validation => Err(NativeHostError::Gpu(
                "surface acquisition reported a validation failure".to_owned(),
            )),
        }
    }
}

fn native_key_code(code: KeyCode) -> String {
    // winit mostly follows the W3C `KeyboardEvent.code` vocabulary, but names
    // MetaLeft/MetaRight as SuperLeft/SuperRight. Normalize those exceptions so
    // browser and native hosts address the same authored source identity.
    match code {
        KeyCode::SuperLeft => "MetaLeft".to_owned(),
        KeyCode::SuperRight => "MetaRight".to_owned(),
        _ => format!("{code:?}"),
    }
}

fn native_pointer_button(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Back => Some(3),
        MouseButton::Forward => Some(4),
        MouseButton::Other(button) => u8::try_from(button).ok(),
    }
}

fn camera_for_viewport(
    state: Camera2DState,
    width: u32,
    height: u32,
) -> Result<Camera2D, NativeHostError> {
    if width == 0 || height == 0 {
        return Err(NativeHostError::Gpu(
            "camera viewport dimensions must be positive".to_owned(),
        ));
    }
    let aspect = width as f32 / height as f32;
    Camera2D::new(state.center, Vec2::new(state.height * aspect, state.height))
        .map_err(|error| NativeHostError::Gpu(error.to_string()))
}

fn gpu_viewport_aspect(width: u32, height: u32) -> Result<f32, NativeHostError> {
    if width == 0 || height == 0 {
        return Err(NativeHostError::Gpu(
            "camera viewport dimensions must be positive".to_owned(),
        ));
    }
    Ok(width as f32 / height as f32)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use noon::{ContinuationStep, Scene};
    use noon_core::{AnimationOptions, RateFunction};

    use super::*;

    #[test]
    #[cfg(not(feature = "audio"))]
    fn native_host_rejects_audio_before_opening_a_window() {
        let mut scene = Scene::new();
        scene
            .audio(
                noon_core::AudioResource::from_interleaved(8_000, 1, vec![0.0; 8_000], 32_000)
                    .unwrap(),
                noon_core::AudioClipOptions::default(),
            )
            .unwrap();
        assert!(matches!(
            run(scene.into_execution().unwrap()),
            Err(NativeHostError::AudioOutputUnavailable)
        ));
    }

    #[test]
    fn native_host_admits_finite_scene_controls_without_an_audio_device() {
        let mut scene = Scene::new();
        let mut button = scene.rectangle(1.7, 0.65).unwrap();
        button.set_fill(0.2, 0.4, 0.5, 1.0).unwrap();
        scene.add(&button).unwrap();
        scene
            .on_click_playback(&button, noon::PlaybackControl::TogglePlayback)
            .unwrap();
        let session = scene.into_execution().unwrap();
        assert!(!session.session().has_audio());
        assert!(session.session().has_playback_controls());
        assert!(matches!(
            run_with_config(session, NativeViewportConfig { width: 0, ..Default::default() }),
            Err(NativeHostError::Platform(message)) if message == "initial viewport dimensions must be positive"
        ));
    }

    #[test]
    fn native_profile_gate_preserves_existing_click_indicate_admission() {
        let mut scene = Scene::new();
        let circle = scene.circle(0.5).unwrap();
        scene.add(&circle).unwrap();
        scene
            .on_click_indicate(
                &circle,
                noon::IndicateOptions::default(),
                AnimationOptions::new(),
            )
            .unwrap();
        let session = scene.into_execution().unwrap();
        assert!(!session.session().has_playback_controls());
        // The pre-existing configuration error proves this supported interaction
        // passes profile admission without requiring a real event loop/window.
        let error = run_with_config(
            session,
            NativeViewportConfig {
                width: 0,
                ..NativeViewportConfig::default()
            },
        )
        .unwrap_err();
        assert!(matches!(error, NativeHostError::Platform(ref message)
            if message == "initial viewport dimensions must be positive"));
    }

    struct NativeWaitContinuation {
        resumes: Rc<Cell<usize>>,
        waiting: bool,
    }

    impl LiveContinuation for NativeWaitContinuation {
        const EFFECTS: noon::ContinuationEffects = noon::ContinuationEffects::SceneOnly;
        type Error = noon::LiveSessionError;

        fn resume(
            &mut self,
            scene: &mut noon::ContinuationScene,
        ) -> Result<ContinuationStep, Self::Error> {
            let live = &mut scene.live();
            self.resumes.set(self.resumes.get() + 1);
            if self.waiting {
                Ok(ContinuationStep::Finished)
            } else {
                self.waiting = true;
                Ok(ContinuationStep::Await(live.wait_segment(1.0)?))
            }
        }
    }

    #[test]
    fn prepared_wait_finishes_source_ahead_without_advancing_the_display() {
        let mut scene = Scene::new();
        let circle = scene.circle(0.4).unwrap();
        scene.add(&circle).unwrap();
        let resumes = Rc::new(Cell::new(0));
        let program = scene
            .into_live_program(NativeWaitContinuation {
                resumes: Rc::clone(&resumes),
                waiting: false,
            })
            .unwrap();
        let source = PlaybackExecutionSource::new(program, RustHostCallbackTable::new()).unwrap();
        let mut app = NativeApp::from_source(Box::new(source), NativeViewportConfig::default());
        app.execution.take_renderer_publication();
        assert!(!app.publication_pending());
        assert_eq!(resumes.get(), 1);

        let origin = Instant::now();
        app.advance_realtime_timeline(origin).unwrap();
        app.advance_realtime_timeline(origin + Duration::from_millis(500))
            .unwrap();
        assert_eq!(
            resumes.get(),
            2,
            "prepare one source call ahead of the wait deadline"
        );
        assert_eq!(app.execution.frame_time(), 0.0);
        assert!(!app.publication_pending());

        app.advance_realtime_timeline(origin + Duration::from_secs(1))
            .unwrap();
        assert_eq!(resumes.get(), 2);
        assert!(!app.publication_pending());
        assert!(app.realtime_clock.is_none());
    }

    struct NativeWaitThenAnimateContinuation {
        source: noon::Mobject,
        target: noon::Mobject,
        step: u8,
    }

    impl LiveContinuation for NativeWaitThenAnimateContinuation {
        const EFFECTS: noon::ContinuationEffects = noon::ContinuationEffects::SceneOnly;
        type Error = noon::LiveSessionError;

        fn resume(
            &mut self,
            scene: &mut noon::ContinuationScene,
        ) -> Result<ContinuationStep, Self::Error> {
            let live = &mut scene.live();
            let step = self.step;
            self.step += 1;
            match step {
                0 => Ok(ContinuationStep::Await(live.wait_segment(1.0)?)),
                1 => Ok(ContinuationStep::Await(
                    live.declare_and_activate_transform_to(
                        &self.source,
                        &self.target,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Linear),
                    )?,
                )),
                _ => Ok(ContinuationStep::Finished),
            }
        }
    }

    #[test]
    fn late_wait_resume_preserves_elapsed_time_in_the_next_animation() {
        let mut scene = Scene::new();
        let source = scene.circle(0.4).unwrap();
        scene.add(&source).unwrap();
        let mut target = source.target_editor().unwrap();
        target.set_translation(2.0, 0.0).unwrap();
        let program = scene
            .into_live_program(NativeWaitThenAnimateContinuation {
                source,
                target,
                step: 0,
            })
            .unwrap();
        let source = PlaybackExecutionSource::new(program, RustHostCallbackTable::new()).unwrap();
        let mut app = NativeApp::from_source(Box::new(source), NativeViewportConfig::default());
        app.execution.take_renderer_publication();

        let origin = Instant::now();
        app.advance_realtime_timeline(origin).unwrap();
        let late_resume = origin + Duration::from_millis(1_700);
        app.advance_realtime_timeline(late_resume).unwrap();

        assert!((app.session().frame().time - 1.7).abs() < 1.0e-9);
        let clock = app
            .realtime_clock
            .expect("the next animation needs a clock");
        assert_eq!(clock.wall_origin, origin);
        assert_eq!(clock.scene_origin, 0.0);
        assert!(
            (app.session().frame().objects[0].transform.translation.x - 1.4).abs() < 1.0e-6,
            "a late wait boundary must not postpone the following animation"
        );

        app.advance_realtime_timeline(origin + Duration::from_secs(2))
            .unwrap();
        assert_eq!(app.session().frame().time, 2.0);
        assert_eq!(
            app.session().frame().objects[0].transform.translation.x,
            2.0
        );
        assert!(app.execution.pending_endpoint().is_none());
        assert_eq!(app.execution.finite_transport_end(), Some(2.0));
        assert!(!app.execution.source_active());
        assert!(app.realtime_clock.is_none());
    }

    struct NativeAnimatedContinuation {
        source: noon::Mobject,
        target: noon::Mobject,
        resumes: Rc<Cell<usize>>,
        started: bool,
    }

    impl LiveContinuation for NativeAnimatedContinuation {
        type Error = noon::LiveSessionError;

        fn resume(
            &mut self,
            scene: &mut noon::ContinuationScene,
        ) -> Result<ContinuationStep, Self::Error> {
            let live = &mut scene.live();
            self.resumes.set(self.resumes.get() + 1);
            if self.started {
                Ok(ContinuationStep::Finished)
            } else {
                self.started = true;
                Ok(ContinuationStep::Await(
                    live.declare_and_activate_transform_to(
                        &self.source,
                        &self.target,
                        AnimationOptions::new()
                            .run_time(1.0)
                            .rate_func(RateFunction::Linear),
                    )?,
                ))
            }
        }
    }

    #[test]
    fn live_endpoint_resumes_only_after_the_exact_retained_publication_is_admitted() {
        let mut scene = Scene::new();
        let source = scene.circle(0.4).unwrap();
        scene.add(&source).unwrap();
        let mut target = source.target_editor().unwrap();
        target.set_translation(2.0, 0.0).unwrap();
        let resumes = Rc::new(Cell::new(0));
        let callbacks = observed_callbacks(&scene, &source);
        let program = scene
            .into_live_program(NativeAnimatedContinuation {
                source,
                target,
                resumes: Rc::clone(&resumes),
                started: false,
            })
            .unwrap();
        let mut execution = PlaybackExecutionSource::new(program, callbacks).unwrap();
        let initial = execution.take_renderer_publication().context();
        execution.advance_to(1.0).unwrap();
        assert_eq!(resumes.get(), 1);

        let endpoint = execution.take_renderer_publication().context();
        execution.resume_ready().unwrap();
        assert_eq!(
            resumes.get(),
            1,
            "taking an endpoint without renderer admission must not resume authoring"
        );
        assert!(execution.admit_retained_publication(initial).is_err());
        assert_eq!(resumes.get(), 1);

        execution.admit_retained_publication(endpoint).unwrap();
        execution.resume_ready().unwrap();
        assert_eq!(resumes.get(), 2);
    }

    #[test]
    fn realtime_clock_preserves_nonzero_authored_time_origin() {
        let wall_origin = Instant::now();
        let clock = RealtimeClock::new(wall_origin, 12.5);
        let two_seconds_later = wall_origin + Duration::from_secs(2);

        assert_eq!(clock.scene_time_at(two_seconds_later), 14.5);
        assert_eq!(
            clock.wall_deadline(15.5),
            Some(wall_origin + Duration::from_secs(3))
        );
    }

    #[test]
    fn realtime_clock_rejects_unrepresentable_deadline_without_panicking() {
        let clock = RealtimeClock::new(Instant::now(), 0.0);
        assert_eq!(clock.wall_deadline(f64::MAX), None);
    }

    #[test]
    fn realtime_clock_reanchors_when_timed_work_starts_after_quiescence() {
        let mut scene = Scene::new();
        let circle = scene.circle(1.0).unwrap();
        scene.add(&circle).unwrap();
        let target = scene.target_editor(&circle).unwrap();
        scene.set_translation(&target, 4.0, 0.0).unwrap();
        let animation = scene
            .declare_transform_to(
                &circle,
                &target,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        let session = scene.into_execution().unwrap();
        let mut app = NativeApp::new(session, NativeViewportConfig::default());

        let original_wall = Instant::now();
        app.realtime_clock = Some(RealtimeClock::new(original_wall, 0.0));
        assert!(app
            .realtime_clock_for_timeline(TimelineWakeState::Quiescent, original_wall)
            .is_none());
        assert!(app.realtime_clock.is_none());

        let restart_wall = original_wall + Duration::from_secs(30);
        app.execution
            .static_execution_mut()
            .unwrap()
            .live()
            .play_animation(&animation)
            .unwrap();
        app.advance_realtime_timeline(restart_wall).unwrap();
        assert_eq!(app.session().frame().time, 0.0);

        app.advance_realtime_timeline(restart_wall + Duration::from_millis(500))
            .unwrap();
        assert!((app.session().frame().time - 0.5).abs() < 1.0e-9);
        assert_eq!(
            app.session().wake_state().timeline(),
            TimelineWakeState::Continuous
        );

        app.advance_realtime_timeline(restart_wall + Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            app.session().wake_state().timeline(),
            TimelineWakeState::Quiescent
        );
        assert!(app.realtime_clock.is_none());
    }

    #[test]
    fn native_realtime_bootstrap_runs_time_zero_callbacks_before_presentation() {
        use std::cell::Cell;
        use std::rc::Rc;

        use noon::RustHostCallbackTable;
        use noon_core::HostCallbackId;
        use noon_core::{
            SemanticMutationTransaction, SemanticObjectState, SemanticStore, StoredGeometry,
        };

        const CALLBACK: HostCallbackId = HostCallbackId::new(1);

        let mut store = SemanticStore::new();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        let mut transaction = SemanticMutationTransaction::new();
        transaction.add_updater(object, CALLBACK, 0.0, None);
        transaction.apply(&mut store).unwrap();

        let invocations = Rc::new(Cell::new(0));
        let invoked = Rc::clone(&invocations);
        let mut callbacks = RustHostCallbackTable::new();
        callbacks
            .insert(CALLBACK, move |context| {
                invoked.set(invoked.get() + 1);
                let mut transform = context.target_state().transform;
                transform.translation.y = 2.0;
                context.set_target_transform(transform)
            })
            .unwrap();
        let session = test_scene_from_store(store).into_execution().unwrap();
        let mut app =
            NativeApp::new_with_callbacks(session, callbacks, NativeViewportConfig::default());

        // Native viewport bootstrap is a no-op when the scene has no subscriber.
        // The same first redraw path must then execute the authored time-zero phase
        // before the renderer can consume the initial publication.
        app.dispatch_state(
            NativeStateSource::ViewportSize,
            NativeInputValue::Vec2(Vec2::new(960.0, 540.0)),
        )
        .unwrap();
        app.advance_realtime_timeline(Instant::now()).unwrap();

        assert_eq!(invocations.get(), 1);
        assert_eq!(app.session().frame().time, 0.0);
        assert_eq!(
            app.session().frame().objects[0].transform.translation.y,
            2.0
        );
    }

    #[test]
    fn native_callback_completion_preserves_the_active_epoch() {
        use noon::RustHostCallbackTable;
        use noon_core::HostCallbackId;
        use noon_core::{AnimationOptions, RateFunction};

        const CALLBACK: HostCallbackId = HostCallbackId::new(1);

        let mut scene = noon::Scene::new();
        let object = scene.circle(1.0).unwrap();
        scene.add(&object).unwrap();
        let target = scene.target_editor(&object).unwrap();
        scene.set_translation(&target, 2.0, 0.0).unwrap();
        let animation = scene
            .declare_transform_to(
                &object,
                &target,
                AnimationOptions::new()
                    .run_time(1.0)
                    .rate_func(RateFunction::Linear),
            )
            .unwrap();
        scene_execution::add_updater(&mut scene, &object, CALLBACK, 0.0, None).unwrap();

        let mut callbacks = RustHostCallbackTable::new();
        callbacks
            .insert(CALLBACK, |_context| Ok::<_, std::io::Error>(()))
            .unwrap();
        let mut session = scene.into_execution().unwrap();
        session.live().play_animation(&animation).unwrap();
        let mut app =
            NativeApp::new_with_callbacks(session, callbacks, NativeViewportConfig::default());

        // The host observation may be delivered late. Even after a genuine
        // callback phase, the next sample uses elapsed time from the old epoch.
        // Inject timestamps rather than relying on a timing-sensitive sleep.
        let origin = Instant::now().checked_sub(Duration::from_secs(5)).unwrap();
        app.advance_realtime_timeline(origin).unwrap();
        let clock = app.realtime_clock.expect("animation remains active");
        assert_eq!(clock.wall_origin, origin);
        assert_eq!(clock.scene_origin, 0.0);

        app.advance_realtime_timeline(origin + Duration::from_millis(750))
            .unwrap();
        assert!((app.session().frame().time - 0.75).abs() < 1.0e-9);
        assert!((app.session().frame().objects[0].transform.translation.x - 1.5).abs() < 1.0e-6);
        assert_eq!(app.realtime_clock.unwrap().wall_origin, origin);
    }

    #[test]
    fn canonical_camera_tracks_native_viewport_aspect() {
        let state = Camera2DState {
            center: Vec2::new(2.0, -1.0),
            height: 6.0,
        };
        let camera = camera_for_viewport(state, 1600, 900).unwrap();
        assert_eq!(camera.center, state.center);
        assert!((camera.world_size.x - (6.0 * 16.0 / 9.0)).abs() < 1.0e-5);
        assert_eq!(camera.world_size.y, 6.0);
    }

    #[test]
    fn default_camera_tracks_native_viewport_aspect() {
        let camera = camera_for_viewport(Camera2DState::default(), 1600, 900).unwrap();
        assert_eq!(camera.center, Vec2::ZERO);
        assert!((camera.world_size.x - (8.0 * 16.0 / 9.0)).abs() < 1.0e-5);
        assert_eq!(camera.world_size.y, 8.0);
    }

    #[test]
    fn zero_sized_camera_viewport_is_rejected() {
        assert!(camera_for_viewport(Camera2DState::default(), 0, 720).is_err());
        assert!(camera_for_viewport(Camera2DState::default(), 1280, 0).is_err());
    }

    #[test]
    fn native_key_and_pointer_identity_match_cross_platform_input_vocabulary() {
        assert_eq!(native_key_code(KeyCode::Space), "Space");
        assert_eq!(native_key_code(KeyCode::KeyA), "KeyA");
        assert_eq!(native_key_code(KeyCode::SuperLeft), "MetaLeft");
        assert_eq!(native_key_code(KeyCode::SuperRight), "MetaRight");
        assert_eq!(native_pointer_button(MouseButton::Left), Some(0));
        assert_eq!(native_pointer_button(MouseButton::Middle), Some(1));
        assert_eq!(native_pointer_button(MouseButton::Right), Some(2));
        assert_eq!(native_pointer_button(MouseButton::Back), Some(3));
        assert_eq!(native_pointer_button(MouseButton::Forward), Some(4));
        assert_eq!(native_pointer_button(MouseButton::Other(42)), Some(42));
        assert_eq!(native_pointer_button(MouseButton::Other(300)), None);
    }

    #[test]
    fn native_app_dispatches_normalized_state_and_events_through_execution_session() {
        use noon_core::{
            SemanticObjectProperty, SemanticObjectState, SemanticStore, SemanticVec3,
            StoredGeometry,
        };

        let mut store = SemanticStore::new();
        let viewport = store
            .insert_semantic_input_signal(SemanticVec3::new(0.0, 0.0, 0.0))
            .unwrap();
        store
            .bind_semantic_native_state_input(viewport, NativeStateSource::ViewportSize)
            .unwrap();
        let key_event = store.insert_semantic_input_signal(0.0_f64).unwrap();
        store
            .bind_semantic_native_event_input(
                key_event,
                NativeEventSource::KeyPress {
                    code: "Space".to_owned(),
                },
            )
            .unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(viewport, object, SemanticObjectProperty::Translation)
            .unwrap();
        store
            .bind_semantic_signal(key_event, object, SemanticObjectProperty::RotationZ)
            .unwrap();
        let session = test_scene_from_store(store).into_execution().unwrap();
        let mut app = NativeApp::new(session, NativeViewportConfig::default());

        app.dispatch_state(
            NativeStateSource::ViewportSize,
            NativeInputValue::Vec2(Vec2::new(640.0, 360.0)),
        )
        .unwrap();
        assert_eq!(
            app.session().frame().objects[0].transform.translation,
            Vec2::new(640.0, 360.0)
        );
        assert_eq!(app.session().frame().time, 0.0);

        app.dispatch_event(NativeEventSource::KeyPress {
            code: "Space".to_owned(),
        })
        .unwrap();
        app.dispatch_event(NativeEventSource::KeyPress {
            code: "Space".to_owned(),
        })
        .unwrap();
        assert_eq!(app.session().frame().objects[0].transform.rotation, 2.0);
        assert_eq!(app.session().frame().time, 0.0);
        assert_eq!(app.next_input_sequence, 2);
    }

    #[test]
    fn transient_surface_acquire_retains_pending_session_publication() {
        use noon_core::{
            SemanticObjectProperty, SemanticObjectState, SemanticStore, SemanticVec3,
            StoredGeometry,
        };

        let mut store = SemanticStore::new();
        let viewport = store
            .insert_semantic_input_signal(SemanticVec3::new(0.0, 0.0, 0.0))
            .unwrap();
        store
            .bind_semantic_native_state_input(viewport, NativeStateSource::ViewportSize)
            .unwrap();
        let object =
            store.insert_semantic_object(SemanticObjectState::new(StoredGeometry::Circle {
                radius: 1.0,
            }));
        store.attach_to_scene(object).unwrap();
        store
            .bind_semantic_signal(viewport, object, SemanticObjectProperty::Translation)
            .unwrap();
        let session = test_scene_from_store(store).into_execution().unwrap();
        let mut app = NativeApp::new(session, NativeViewportConfig::default());

        assert!(app.execution.take_renderer_publication().changes().is_all());
        assert!(!app.publication_pending());

        app.dispatch_state(
            NativeStateSource::ViewportSize,
            NativeInputValue::Vec2(Vec2::new(640.0, 360.0)),
        )
        .unwrap();
        assert!(!app.force_full_redraw);
        assert!(app.publication_pending());
        let force_full_redraw = app.force_full_redraw;
        assert!(NativeApp::take_renderer_publication_after_acquire::<()>(
            app.execution.as_mut(),
            force_full_redraw,
            None,
        )
        .is_none());
        assert!(
            app.session().wake_state().frame_pending(),
            "a failed surface acquisition must not consume the runtime publication"
        );
        assert!(
            !app.force_full_redraw,
            "a failed surface acquisition must not promote an incremental publication to a full redraw"
        );

        let force_full_redraw = app.force_full_redraw;
        {
            let Some(((), publication)) = NativeApp::take_renderer_publication_after_acquire(
                app.execution.as_mut(),
                force_full_redraw,
                Some(()),
            ) else {
                panic!("the retry must receive the pending runtime publication");
            };
            assert!(!publication.changes().is_all());
            assert_eq!(publication.changes().object_indices(), &[0]);
        }
        assert!(!app.session().wake_state().frame_pending());
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires an X11 display and a working native wgpu adapter"]
    fn native_surface_smoke_presents_typed_semantic_frame() {
        use noon::{Scene, Text};
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut scene = Scene::new();
        let mut circle = scene.circle(0.5).unwrap();
        circle.shift(-2.0, 0.0).unwrap();
        scene.add(&circle).unwrap();
        let mut label = scene.text(Text::new("Noon").with_font_size(48.0)).unwrap();
        label.shift(1.0, 0.0).unwrap();
        scene.add(&label).unwrap();
        let session = scene.into_execution().unwrap();

        let mut event_loop_builder = EventLoop::builder();
        event_loop_builder.with_any_thread(true);
        let event_loop = event_loop_builder.build().unwrap();
        event_loop.set_control_flow(ControlFlow::Wait);

        let mut app = NativeApp::new(
            session,
            NativeViewportConfig {
                title: "Noon native mixed text smoke".to_owned(),
                width: 320,
                height: 180,
                inspection_zoom: false,
                ..Default::default()
            },
        );
        app.exit_after_present = Some(0.0);
        event_loop.run_app(&mut app).unwrap();

        if let Some(error) = app.error.take() {
            panic!("native surface smoke failed before presentation: {error}");
        }
        assert!(
            app.presented_frame_time.is_some(),
            "native host exited without presenting a frame"
        );
        assert!(
            app.last_geometry_draw_calls > 0,
            "native mixed renderer emitted no geometry draw calls"
        );
        assert!(
            app.last_text_draw_calls > 0,
            "native mixed renderer emitted no text draw calls"
        );
    }

    #[cfg(target_os = "linux")]
    fn present_native_source_until(
        source: Box<dyn NativeExecutionSource>,
        endpoint: f64,
    ) -> NativeApp {
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut event_loop_builder = EventLoop::builder();
        event_loop_builder.with_any_thread(true);
        let event_loop = event_loop_builder.build().unwrap();
        event_loop.set_control_flow(ControlFlow::Wait);
        let mut app = NativeApp::from_source(
            source,
            NativeViewportConfig {
                title: "Noon native continuation smoke".to_owned(),
                width: 320,
                height: 180,
                inspection_zoom: false,
                ..Default::default()
            },
        );
        app.exit_after_present = Some(endpoint);
        event_loop.run_app(&mut app).unwrap();
        if let Some(error) = app.error.take() {
            panic!("native continuation surface smoke failed before its endpoint: {error}");
        }
        assert!(app
            .presented_frame_time
            .is_some_and(|time| time >= endpoint));
        assert!(
            app.last_geometry_draw_calls > 0,
            "native continuation endpoint emitted no geometry draw calls"
        );
        app
    }

    #[cfg(target_os = "linux")]
    fn present_continuation_endpoint(
        source: Box<dyn NativeExecutionSource>,
        endpoint: f64,
    ) -> NativeApp {
        let app = present_native_source_until(source, endpoint);
        assert_eq!(app.presented_frame_time, Some(endpoint));
        assert_eq!(app.session().frame().time, endpoint);
        app
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires an X11 display and a working native wgpu adapter"]
    fn native_surface_smoke_presents_spatial_mesh_frame() {
        let session = noon::example_scenes::spatial_mesh::session().unwrap();
        let source = StaticExecutionSource::new(session, RustHostCallbackTable::new());
        let app = present_native_source_until(Box::new(source), 2.0);
        assert_eq!(app.session().frame().objects.len(), 3);
        assert_eq!(
            app.session().camera_3d().unwrap().unwrap().position,
            noon_core::SemanticVec3::new(0.25, 0.0, 5.0),
        );
        let front = app
            .session()
            .frame()
            .objects
            .iter()
            .find(|object| object.style.fill == Some(noon_core::Color::RED))
            .unwrap();
        assert_eq!(front.world_transform().unwrap().translation.z, -1.0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires an X11 display and a working native wgpu adapter"]
    fn native_surface_smoke_presents_affine_continuation_endpoint() {
        let program = noon::example_scenes::ordinary_affine_continuation_program().unwrap();
        let source = PlaybackExecutionSource::new(program, RustHostCallbackTable::new()).unwrap();
        let app = present_continuation_endpoint(Box::new(source), 4.0);
        assert_eq!(
            app.session().frame().render_transform(0).translation,
            Vec2::new(5.0, -1.0),
            "native continuation must expose its final effective geometry state"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires an X11 display and a working native wgpu adapter"]
    fn native_surface_smoke_presents_callback_continuation_endpoint() {
        let (program, callbacks) =
            noon::example_scenes::ordinary_callback_continuation_program().unwrap();
        let source = PlaybackExecutionSource::new(program, callbacks).unwrap();
        let app = present_continuation_endpoint(Box::new(source), 1.0);
        assert_eq!(
            app.session().frame().render_transform(0).translation,
            Vec2::new(2.0, 1.0),
            "ordered callback writes must reach the presented native endpoint"
        );
        assert_eq!(app.session().frame().objects[0].style.opacity, 0.5);
    }
}
