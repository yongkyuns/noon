#[cfg(test)]
const MANIM_DEFAULT_CAMERA_HEIGHT: f32 = 8.0;

#[cfg(target_arch = "wasm32")]
const MANIM_DEFAULT_CLEAR_COLOR: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

#[cfg(target_arch = "wasm32")]
mod wasm {
    use crate::audio_output::{ViewerAudioControls, WebAudioOutput};
    use crate::browser_pointer_input::{
        self, BrowserPointerAdmissionError, BrowserPointerBinding, BrowserPointerInput,
        BrowserPointerKind, BrowserPointerTarget,
    };
    use crate::direct_pointer_presentation::DirectPointerPresentation;
    use noon::integration::scene_execution::{self, ExecutionSession};
    use noon::integration::{
        ForwardSample, ForwardSampleStatus, NativePointerInputPublication, NativePointerInputToken,
        PointerFrameError, PointerFrameSnapshot, PointerFrameView, PointerSelectionPresentation,
        RendererPublication,
    };
    use noon::{
        LiveContinuation, LiveProgram, LiveProgramStatus, RustHostCallbackTable, SceneExecution,
    };
    use noon_core::{
        Camera2DState, NativeEventOccurrence, NativeEventSource, NativeInputValue, NativePointerId,
        NativePointerInput, NativeStateSource, PlaybackControl, PublicationContext, ReactiveValue,
        Rect, SemanticNodeId, Vec2,
    };
    use noon_render_wgpu::text::TextDeviceMetrics;
    use noon_render_wgpu::{
        AnalyticOverlay, AuthoredViewOutput, Camera2D, GpuRenderer, InteractiveRetainedFrame,
        OverlayGpuState, RetainedFramePreparer, RetainedTextGpuState,
    };
    use serde::Serialize;
    use wasm_bindgen::prelude::*;
    use web_sys::OffscreenCanvas;

    use crate::{
        gpu_diagnostics::{install_wgpu_error_handler, GpuDiagnosticMailbox},
        gpu_timestamps::GpuTimestampProfiler,
        webgl_context_lifecycle::prepare_main_thread_webgl_context,
        BrowserExecutionCadence, BrowserExecutionWakeClock, BrowserExecutionWakePlan,
        BrowserHostWake,
    };

    use crate::gpu_effect_programs::EffectProgramTask;

    use super::MANIM_DEFAULT_CLEAR_COLOR;

    #[derive(Debug)]
    struct WebDisplaySource;

    impl wgpu::rwh::HasDisplayHandle for WebDisplaySource {
        fn display_handle(&self) -> Result<wgpu::rwh::DisplayHandle<'_>, wgpu::rwh::HandleError> {
            Ok(wgpu::rwh::DisplayHandle::web())
        }
    }

    #[derive(Clone, Copy, Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct DirectWakeDirectiveJson {
        present_now: bool,
        cadence: &'static str,
        delay_ms: Option<f64>,
    }

    /// One admitted play request waiting on the platform audio device. Its
    /// identity is the existing input sequence and committed publication; it is
    /// not another command queue, playhead, or semantic identity space.
    struct PendingSceneControl {
        sequence: u64,
        publication: PublicationContext,
        unlock: js_sys::Promise,
    }

    struct InitializedGpu {
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
        device: wgpu::Device,
        queue: wgpu::Queue,
        backend: wgpu::Backend,
        config: wgpu::SurfaceConfiguration,
        view_output: AuthoredViewOutput,
        timestamp_query_supported: bool,
    }

    /// Narrow direct-host view of a shared live continuation program.
    ///
    /// A continuation keeps its scene and session encapsulated; the canvas may
    /// only drive its current segment, consume a renderer publication, admit that
    /// exact publication after presentation, and forward typed platform input.
    trait DirectLiveProgram: BrowserPointerTarget {
        // Live authoring hosts retain their own read-only orchestration view.
        // Browser input itself no longer requires access to a source session.
        fn session(&self) -> &ExecutionSession;
        fn refresh_pointer_hover(
            &mut self,
            frame: &noon::integration::PointerFrameSnapshot,
        ) -> Result<(), JsValue>;
        fn advance_interactions(&mut self, wall_time_seconds: f64) -> Result<(), JsValue>;
        fn retire_execution_source(&mut self) -> Result<(), JsValue>;
        fn set_pointer_fill_selection(&mut self, max_movement: Option<f32>) -> Result<(), JsValue>;
        fn wake_plan(&self) -> BrowserExecutionWakePlan;
        /// A pending authoring/publication barrier is not a user pause.
        fn source_active(&self) -> bool;
        fn pending_endpoint(&self) -> Option<noon_core::PublicationContext>;
        fn pending_effect_programs(&self) -> Option<&[noon_core::WgslEffectProgram]>;
        fn publish_prepared_effects(&mut self) -> Result<(), JsValue>;
        fn query_viewports(&mut self, bounds: &[Rect])
            -> noon::integration::ExecutionViewportQuery;
        /// Returns whether this operation resumed a subsequent continuation stage.
        fn drive_to(&mut self, requested_time: f64) -> Result<(), JsValue>;
        fn take_renderer_publication(&mut self) -> RendererPublication<'_>;
        fn admit_rendered_publication(
            &mut self,
            publication: noon_core::PublicationContext,
        ) -> Result<bool, JsValue>;
        fn set_native_state_input(
            &mut self,
            source: NativeStateSource,
            value: NativeInputValue,
        ) -> Result<(), JsValue>;
        fn emit_native_event(&mut self, occurrence: NativeEventOccurrence) -> Result<(), JsValue>;
        #[cfg(feature = "blocking-scene")]
        fn blocking_with_scene(
            &mut self,
            operation: &mut crate::blocking_scene::AuthoringOperation<'_>,
        ) -> Result<(), noon::ScriptError>;
        #[cfg(feature = "blocking-scene")]
        fn blocking_begin(
            &mut self,
            boundary: noon::integration::BlockingBoundary,
        ) -> Result<(), noon::ScriptError>;
        #[cfg(feature = "blocking-scene")]
        fn blocking_complete(&self) -> Result<bool, noon::ScriptError>;
        #[cfg(feature = "blocking-scene")]
        fn blocking_finish(&mut self) -> Result<(), noon::ScriptError>;
        #[cfg(feature = "blocking-scene")]
        fn blocking_cancel(&mut self) -> Result<(), noon::ScriptError>;
    }

    trait AuthoringAccess<C> {
        #[cfg(feature = "blocking-scene")]
        fn with_scene(
            _program: &mut LiveProgram<C>,
            _operation: &mut crate::blocking_scene::AuthoringOperation<'_>,
        ) -> Result<(), noon::ScriptError> {
            Err(noon::ScriptError::Inactive)
        }
        #[cfg(feature = "blocking-scene")]
        fn begin(
            _program: &mut LiveProgram<C>,
            _boundary: noon::integration::BlockingBoundary,
        ) -> Result<(), noon::ScriptError> {
            Err(noon::ScriptError::Inactive)
        }
        #[cfg(feature = "blocking-scene")]
        fn complete(_program: &LiveProgram<C>) -> Result<bool, noon::ScriptError> {
            Err(noon::ScriptError::Inactive)
        }
        #[cfg(feature = "blocking-scene")]
        fn finish(_program: &mut LiveProgram<C>) -> Result<(), noon::ScriptError> {
            Err(noon::ScriptError::Inactive)
        }
        #[cfg(feature = "blocking-scene")]
        fn cancel(_program: &mut LiveProgram<C>) -> Result<(), noon::ScriptError> {
            Err(noon::ScriptError::Inactive)
        }
    }

    struct NoAuthoring;
    impl<C> AuthoringAccess<C> for NoAuthoring {}

    #[cfg(feature = "blocking-scene")]
    struct BlockingAuthoring;

    #[cfg(feature = "blocking-scene")]
    impl AuthoringAccess<noon::integration::BlockingContinuation> for BlockingAuthoring {
        fn with_scene(
            program: &mut LiveProgram<noon::integration::BlockingContinuation>,
            operation: &mut crate::blocking_scene::AuthoringOperation<'_>,
        ) -> Result<(), noon::ScriptError> {
            program.with_authoring_scene(operation)
        }
        fn begin(
            program: &mut LiveProgram<noon::integration::BlockingContinuation>,
            boundary: noon::integration::BlockingBoundary,
        ) -> Result<(), noon::ScriptError> {
            program.begin_boundary(boundary)
        }
        fn complete(
            program: &LiveProgram<noon::integration::BlockingContinuation>,
        ) -> Result<bool, noon::ScriptError> {
            Ok(program.boundary_complete())
        }
        fn finish(
            program: &mut LiveProgram<noon::integration::BlockingContinuation>,
        ) -> Result<(), noon::ScriptError> {
            program.finish_authoring()
        }
        fn cancel(
            program: &mut LiveProgram<noon::integration::BlockingContinuation>,
        ) -> Result<(), noon::ScriptError> {
            program.cancel_authoring()
        }
    }

    struct DirectLiveProgramAdapter<C, A = NoAuthoring> {
        program: LiveProgram<C>,
        callbacks: RustHostCallbackTable,
        authoring: std::marker::PhantomData<A>,
    }

    impl<C, A> DirectLiveProgramAdapter<C, A>
    where
        C: LiveContinuation + 'static,
        C::Error: std::fmt::Display,
        A: AuthoringAccess<C> + 'static,
    {
        fn new_with_callbacks(
            mut program: LiveProgram<C>,
            mut callbacks: RustHostCallbackTable,
        ) -> Result<Self, JsValue> {
            program.require_effect_resource_preparation();
            let status = if program.can_resume() {
                program.resume().map_err(js_error)?
            } else {
                program.status()
            };
            if !matches!(
                status,
                LiveProgramStatus::Awaiting(_)
                    | LiveProgramStatus::Finished
                    | LiveProgramStatus::PreparingResources
                    | LiveProgramStatus::ReadyToResume
            ) {
                return Err(js_message(
                    "direct live continuation did not begin at an await or finished state",
                ));
            }
            // Publish the first ordered callback phase before the initial frame,
            // matching direct sessions and the native host's first redraw.
            if matches!(status, LiveProgramStatus::Awaiting(_)) {
                let initial_time = program.session().frame().time;
                program
                    .drive_to(&mut callbacks, initial_time)
                    .map_err(js_error)?;
            }
            Ok(Self {
                program,
                callbacks,
                authoring: std::marker::PhantomData,
            })
        }

        fn resume_if_ready(&mut self) -> Result<bool, JsValue> {
            if self.program.can_resume() {
                self.program.resume().map_err(js_error)?;
                return Ok(true);
            }
            Ok(false)
        }
    }

    impl<C, A> DirectLiveProgram for DirectLiveProgramAdapter<C, A>
    where
        C: LiveContinuation + 'static,
        C::Error: std::fmt::Display,
        A: AuthoringAccess<C> + 'static,
    {
        #[cfg(feature = "blocking-scene")]
        fn blocking_with_scene(
            &mut self,
            operation: &mut crate::blocking_scene::AuthoringOperation<'_>,
        ) -> Result<(), noon::ScriptError> {
            A::with_scene(&mut self.program, operation)
        }
        #[cfg(feature = "blocking-scene")]
        fn blocking_begin(
            &mut self,
            boundary: noon::integration::BlockingBoundary,
        ) -> Result<(), noon::ScriptError> {
            A::begin(&mut self.program, boundary)
        }
        #[cfg(feature = "blocking-scene")]
        fn blocking_complete(&self) -> Result<bool, noon::ScriptError> {
            A::complete(&self.program)
        }
        #[cfg(feature = "blocking-scene")]
        fn blocking_finish(&mut self) -> Result<(), noon::ScriptError> {
            A::finish(&mut self.program)
        }
        #[cfg(feature = "blocking-scene")]
        fn blocking_cancel(&mut self) -> Result<(), noon::ScriptError> {
            A::cancel(&mut self.program)
        }
        fn pending_effect_programs(&self) -> Option<&[noon_core::WgslEffectProgram]> {
            self.program.pending_effect_programs()
        }
        fn publish_prepared_effects(&mut self) -> Result<(), JsValue> {
            self.program
                .publish_prepared_effects()
                .map(|_| ())
                .map_err(js_error)
        }
        fn session(&self) -> &ExecutionSession {
            self.program.session()
        }
        fn retire_execution_source(&mut self) -> Result<(), JsValue> {
            self.program.retire_execution_source().map_err(js_error)
        }

        fn advance_interactions(&mut self, wall_time_seconds: f64) -> Result<(), JsValue> {
            self.program
                .advance_interactions(wall_time_seconds)
                .map(|_| ())
                .map_err(js_error)
        }

        fn set_pointer_fill_selection(&mut self, max_movement: Option<f32>) -> Result<(), JsValue> {
            self.program
                .set_pointer_fill_selection(max_movement)
                .map_err(js_error)
        }

        fn wake_plan(&self) -> BrowserExecutionWakePlan {
            BrowserExecutionWakePlan::from_runtime(self.program.wake_state())
        }

        fn source_active(&self) -> bool {
            !matches!(
                self.program.status(),
                LiveProgramStatus::Finished | LiveProgramStatus::Terminal
            )
        }

        fn pending_endpoint(&self) -> Option<noon_core::PublicationContext> {
            match self.program.status() {
                LiveProgramStatus::PublicationPending(context) => Some(context),
                _ => None,
            }
        }

        fn query_viewports(
            &mut self,
            bounds: &[Rect],
        ) -> noon::integration::ExecutionViewportQuery {
            let queries = bounds
                .iter()
                .copied()
                .map(|bounds| self.program.query_viewport(bounds))
                .collect::<Vec<_>>();
            self.program
                .session()
                .renderer_viewport_query_union(queries)
                .expect("fresh viewport queries share this publication")
        }

        fn drive_to(&mut self, requested_time: f64) -> Result<(), JsValue> {
            // Share the native/export forward sampler for bounded ordered
            // callbacks and zero-dirty waits; never skip renderer publications.
            const MAX_TRANSITIONS: u32 = 64;
            let mut sampler = ForwardSample::new(
                &mut self.program,
                &mut self.callbacks,
                requested_time,
                MAX_TRANSITIONS,
            )
            .map_err(js_error)?;
            for _ in 0..MAX_TRANSITIONS {
                let before = sampler.program_status();
                match sampler.advance().map_err(js_error)? {
                    ForwardSampleStatus::Progress => {
                        // A newly resumed continuation that starts at the
                        // *exact* observed wall-time target belongs to the
                        // next browser wake. In particular, a zero-duration
                        // final wait must expose its timer-at-now barrier; do
                        // not silently consume it while preparing this frame.
                        //
                        // When the host is late, the frame time is still below
                        // its original requested target, so the shared sampler
                        // continues across overdue waits and source handoffs.
                        if matches!(before, LiveProgramStatus::ReadyToResume)
                            && sampler.session().frame().time >= requested_time
                        {
                            return Ok(());
                        }
                    }
                    ForwardSampleStatus::ResourcePreparationPending
                    | ForwardSampleStatus::PublicationPending(_)
                    | ForwardSampleStatus::Ready(_)
                    | ForwardSampleStatus::SourceFinished(_) => return Ok(()),
                }
            }
            Ok(())
        }

        fn take_renderer_publication(&mut self) -> RendererPublication<'_> {
            self.program.take_renderer_publication()
        }

        fn admit_rendered_publication(
            &mut self,
            publication: noon_core::PublicationContext,
        ) -> Result<bool, JsValue> {
            if !matches!(
                self.program.status(),
                LiveProgramStatus::PublicationPending(_)
            ) {
                return Ok(false);
            }
            self.program
                .admit_publication(publication)
                .map_err(js_error)?;
            self.resume_if_ready()
        }

        fn set_native_state_input(
            &mut self,
            source: NativeStateSource,
            value: NativeInputValue,
        ) -> Result<(), JsValue> {
            self.program
                .set_native_state_input(source, value)
                .map(|_| ())
                .map_err(js_error)
        }

        fn refresh_pointer_hover(
            &mut self,
            frame: &noon::integration::PointerFrameSnapshot,
        ) -> Result<(), JsValue> {
            self.program
                .refresh_pointer_hover(frame)
                .map(|_| ())
                .map_err(js_error)
        }

        fn emit_native_event(&mut self, occurrence: NativeEventOccurrence) -> Result<(), JsValue> {
            self.program
                .emit_native_event(occurrence)
                .map(|_| ())
                .map_err(js_error)
        }
    }

    impl<C: LiveContinuation, A> BrowserPointerTarget for DirectLiveProgramAdapter<C, A>
    where
        C::Error: std::fmt::Display,
    {
        fn has_native_pointer_subscribers(&self) -> bool {
            BrowserPointerTarget::has_native_pointer_subscribers(&self.program)
        }
        fn translation_drag_active(&self) -> bool {
            BrowserPointerTarget::translation_drag_active(&self.program)
        }
        fn inspection_camera(
            &self,
        ) -> Result<noon_core::Camera2DState, noon::integration::PointerFrameError> {
            BrowserPointerTarget::inspection_camera(&self.program)
        }
        fn validate_pointer_frame(
            &self,
            frame: &noon::integration::PointerFrameSnapshot,
            view: noon::integration::PointerFrameView,
            validation: crate::browser_pointer_input::PointerFrameValidation,
        ) -> Result<(), noon::integration::PointerFrameError> {
            BrowserPointerTarget::validate_pointer_frame(&self.program, frame, view, validation)
        }
        fn pointer_input_token_for_frame(
            &self,
            frame: &noon::integration::PointerFrameSnapshot,
            view: noon::integration::PointerFrameView,
        ) -> Result<NativePointerInputToken, noon::integration::PointerFrameError> {
            BrowserPointerTarget::pointer_input_token_for_frame(&self.program, frame, view)
        }
        fn capture_pointer_frame(
            &mut self,
            view: PointerFrameView,
        ) -> Result<PointerFrameSnapshot, PointerFrameError> {
            self.program.capture_pointer_frame(view)
        }
        fn pointer_frame_needs_refresh(&self, frame: &PointerFrameSnapshot) -> bool {
            frame.needs_input_refresh(self.program.session())
        }
        fn validate_pointer_position(
            &mut self,
            frame: &PointerFrameSnapshot,
            view: PointerFrameView,
            surface: Vec2,
        ) -> Result<(), BrowserPointerAdmissionError> {
            self.program.validate_pointer_position(frame, view, surface)
        }
        fn pointer_frame_token(
            &mut self,
            frame: &PointerFrameSnapshot,
            view: PointerFrameView,
            surface: Vec2,
        ) -> Result<NativePointerInputToken, BrowserPointerAdmissionError> {
            self.program.pointer_frame_token(frame, view, surface)
        }
        fn observe_pointer_frame(
            &mut self,
            frame: &noon::integration::PointerFrameSnapshot,
        ) -> Result<(), noon::integration::PointerFrameError> {
            self.program.refresh_pointer_hover(frame).map(|_| ())
        }
        fn configure_pointer(
            &mut self,
            pointer: NativePointerId,
            view: u64,
        ) -> Result<NativePointerInputToken, String> {
            self.program.configure_pointer(pointer, view)
        }
        fn pointer_token(&self) -> Result<NativePointerInputToken, String> {
            self.program.pointer_token()
        }
        fn scroll_inspection(
            &mut self,
            frame: &noon::integration::PointerFrameSnapshot,
            view: noon::integration::PointerFrameView,
            surface: Vec2,
            delta_pixels: f64,
        ) -> Result<bool, String> {
            self.program
                .scroll_inspection(frame, view, surface, delta_pixels)
        }
        fn submit_pointer(
            &mut self,
            token: &NativePointerInputToken,
            input: NativePointerInput,
        ) -> Result<NativePointerInputPublication, String> {
            self.program.submit_pointer(token, input)
        }
    }

    // Keep the scene state off the renderer initialization stack while the
    // WebGL backend validates its shaders.
    enum DirectSourceAuthority {
        Session {
            session: Box<SceneExecution>,
            callbacks: RustHostCallbackTable,
        },
        Program(Box<dyn DirectLiveProgram>),
        #[cfg(feature = "prepared-prefix")]
        Prepared(Box<crate::prepared_canvas_playback::PreparedCanvasPlayback>),
    }

    struct DirectExecutionSource {
        authority: DirectSourceAuthority,
        next_native_event_sequence: u64,
        browser_pointer_binding: Option<BrowserPointerBinding>,
    }

    impl DirectExecutionSource {
        fn from_scene_execution(session: SceneExecution, callbacks: RustHostCallbackTable) -> Self {
            Self {
                authority: DirectSourceAuthority::Session {
                    session: Box::new(session),
                    callbacks,
                },
                next_native_event_sequence: 0,
                browser_pointer_binding: None,
            }
        }

        fn from_live_program_with_callbacks<C>(
            program: LiveProgram<C>,
            callbacks: RustHostCallbackTable,
        ) -> Result<Self, JsValue>
        where
            C: LiveContinuation + 'static,
            C::Error: std::fmt::Display,
        {
            Ok(Self {
                authority: DirectSourceAuthority::Program(Box::new(
                    DirectLiveProgramAdapter::<C>::new_with_callbacks(program, callbacks)?,
                )),
                next_native_event_sequence: 0,
                browser_pointer_binding: None,
            })
        }

        #[cfg(feature = "blocking-scene")]
        fn from_blocking_program(
            program: LiveProgram<noon::integration::BlockingContinuation>,
        ) -> Result<Self, JsValue> {
            Ok(Self {
                authority: DirectSourceAuthority::Program(Box::new(DirectLiveProgramAdapter::<
                    _,
                    BlockingAuthoring,
                >::new_with_callbacks(
                    program,
                    RustHostCallbackTable::new(),
                )?)),
                next_native_event_sequence: 0,
                browser_pointer_binding: None,
            })
        }

        #[cfg(feature = "blocking-scene")]
        fn blocking_program(&mut self) -> Result<&mut dyn DirectLiveProgram, noon::ScriptError> {
            match &mut self.authority {
                DirectSourceAuthority::Program(program) => Ok(program.as_mut()),
                _ => Err(noon::ScriptError::Inactive),
            }
        }

        fn playback_motion_blur(&self) -> f32 {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().playback_motion_blur()
                }
                DirectSourceAuthority::Program(program) => program.session().playback_motion_blur(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.reader.playback_motion_blur(),
            }
        }

        // Only live source variants have an authored session. A prepared reader
        // never exposes or borrows the producer through canvas audio/control APIs.
        fn authored_session(&self) -> Result<&ExecutionSession, JsValue> {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => Ok(session.session()),
                DirectSourceAuthority::Program(program) => Ok(program.session()),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => Err(js_message(
                    "prepared playback does not expose an authored source session",
                )),
            }
        }

        fn has_audio(&self) -> bool {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => session.session().has_audio(),
                DirectSourceAuthority::Program(program) => program.session().has_audio(),
                // Prepared source admission rejects authored audio before a
                // reader exists; observing that invariant does not allocate.
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => false,
            }
        }

        fn has_playback_controls(&self) -> bool {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().has_playback_controls()
                }
                DirectSourceAuthority::Program(program) => {
                    program.session().has_playback_controls()
                }
                // Historical Indicate is admitted independently. Live playback
                // controls cannot enter a prepared source or its retained past.
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => false,
            }
        }

        fn paused_wake_plan(&self) -> BrowserExecutionWakePlan {
            let state = match &self.authority {
                DirectSourceAuthority::Session { session, .. } => session.session().wake_state(),
                DirectSourceAuthority::Program(program) => program.session().wake_state(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.wake_state(),
            };
            BrowserExecutionWakePlan::from_runtime(state.without_timeline_wake())
        }

        fn pointer_target(&self) -> &dyn BrowserPointerTarget {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => session.as_ref(),
                DirectSourceAuthority::Program(program) => program.as_ref(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => &playback.reader,
            }
        }

        fn frame_pending(&self) -> bool {
            self.wake_plan().present_now()
        }
        fn inspection_camera(&self) -> Result<Camera2DState, noon::integration::PointerFrameError> {
            self.pointer_target().inspection_camera()
        }
        fn has_native_pointer_subscribers(&self) -> bool {
            self.pointer_target().has_native_pointer_subscribers()
        }
        fn frame(&self) -> &noon_runtime::FrameState {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => session.session().frame(),
                DirectSourceAuthority::Program(program) => program.session().frame(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.reader.frame(),
            }
        }
        fn publication_context(&self) -> noon_core::PublicationContext {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().publication_context()
                }
                DirectSourceAuthority::Program(program) => program.session().publication_context(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.reader.publication_context(),
            }
        }
        #[cfg(any(debug_assertions, feature = "renderer-smoke"))]
        fn inspection_view_revision(&self) -> u64 {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().inspection_view_revision()
                }
                DirectSourceAuthority::Program(program) => {
                    program.session().inspection_view_revision()
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    playback.reader.inspection_view_revision()
                }
            }
        }
        fn interactions_active(&self) -> bool {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().interactions_active()
                }
                DirectSourceAuthority::Program(program) => program.session().interactions_active(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.reader.interactions_active(),
            }
        }
        fn pointer_selection_presentation(&self) -> Option<PointerSelectionPresentation> {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().pointer_selection_presentation()
                }
                DirectSourceAuthority::Program(program) => {
                    program.session().pointer_selection_presentation()
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    playback.reader.pointer_selection_presentation()
                }
            }
        }
        fn painter_order(&self) -> &[u32] {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => session.session().painter_order(),
                DirectSourceAuthority::Program(program) => program.session().painter_order(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.reader.painter_order(),
            }
        }
        fn inset_2d_views(&self) -> Result<Vec<noon_core::Inset2DViewState>, JsValue> {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().inset_2d_views().map_err(js_error)
                }
                DirectSourceAuthority::Program(program) => {
                    program.session().inset_2d_views().map_err(js_error)
                }
                // Prefix source admission rejects insets; do not borrow future producer views.
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => Ok(Vec::new()),
            }
        }
        fn bounded_realtime_target(&self, requested: f64) -> f64 {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().bounded_realtime_target(requested)
                }
                DirectSourceAuthority::Program(program) => {
                    program.session().bounded_realtime_target(requested)
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => requested,
            }
        }
        #[cfg(any(debug_assertions, feature = "renderer-smoke"))]
        fn diagnostic_frame_value(&self) -> serde_json::Value {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    noon::diagnostics::execution_frame_value(session.session())
                }
                DirectSourceAuthority::Program(program) => {
                    noon::diagnostics::execution_frame_value(program.session())
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    playback.reader.diagnostic_frame_value()
                }
            }
        }
        fn seek(&mut self, time: f64) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    if session.session().has_required_callbacks() {
                        return Err(js_message(
                            "opaque host callback sessions do not support seek or replay",
                        ));
                    }
                    session.seek(time).map_err(js_error)?;
                    Ok(())
                }
                DirectSourceAuthority::Program(_) => Err(js_message(
                    "live continuation does not support arbitrary seek",
                )),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.seek(time).map_err(js_error),
            }
        }

        fn capture_pointer_presentation(
            &mut self,
            presentation: &DirectPointerPresentation,
            camera: Camera2DState,
        ) -> Result<Option<PointerFrameSnapshot>, JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    presentation.capture(session.as_mut(), camera)
                }
                DirectSourceAuthority::Program(program) => {
                    presentation.capture(program.as_mut(), camera)
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    presentation.capture(&mut playback.reader, camera)
                }
            }
            .map_err(js_error)
        }

        fn refresh_pointer_hover(
            &mut self,
            frame: &noon::integration::PointerFrameSnapshot,
        ) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => session
                    .session_mut()
                    .refresh_pointer_hover(frame, frame.view())
                    .map(|_| ())
                    .map_err(js_error),
                DirectSourceAuthority::Program(program) => program.refresh_pointer_hover(frame),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback
                    .reader
                    .refresh_pointer_hover(frame, frame.view())
                    .map(|_| ())
                    .map_err(js_error),
            }
        }

        fn session_mut(&mut self) -> Option<&mut ExecutionSession> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => Some(session.session_mut()),
                DirectSourceAuthority::Program(_) => None,
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => None,
            }
        }

        fn static_execution_mut(&mut self) -> Option<&mut SceneExecution> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => Some(session),
                DirectSourceAuthority::Program(_) => None,
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => None,
            }
        }

        fn wake_plan(&self) -> BrowserExecutionWakePlan {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    BrowserExecutionWakePlan::from_session(session.session())
                }
                DirectSourceAuthority::Program(program) => program.wake_plan(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    BrowserExecutionWakePlan::from_runtime(playback.wake_state())
                }
            }
        }

        fn pending_effect_programs(&self) -> Option<&[noon_core::WgslEffectProgram]> {
            match &self.authority {
                DirectSourceAuthority::Program(p) => p.pending_effect_programs(),
                _ => None,
            }
        }
        fn publish_prepared_effects(&mut self) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Program(p) => p.publish_prepared_effects(),
                _ => Err(js_message("source has no staged publication")),
            }
        }
        fn source_active(&self) -> bool {
            match &self.authority {
                DirectSourceAuthority::Session { .. } => false,
                DirectSourceAuthority::Program(program) => program.source_active(),
                // Buffering is a real pause: the host must release its wall-time anchor.
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => false,
            }
        }

        fn pending_endpoint(&self) -> Option<noon_core::PublicationContext> {
            match &self.authority {
                DirectSourceAuthority::Session { .. } => None,
                DirectSourceAuthority::Program(program) => program.pending_endpoint(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => None,
            }
        }

        fn query_viewports(
            &mut self,
            bounds: &[Rect],
        ) -> noon::integration::ExecutionViewportQuery {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    let query = session.session_mut().query_viewports(bounds);
                    session
                        .session()
                        .renderer_viewport_query(query)
                        .expect("fresh viewport query shares this publication")
                }
                DirectSourceAuthority::Program(program) => program.query_viewports(bounds),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    playback.reader.query_renderer_viewports(bounds)
                }
            }
        }

        fn advance_interactions(&mut self, wall_time_seconds: f64) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => session
                    .advance_interactions(wall_time_seconds)
                    .map(|_| ())
                    .map_err(js_error),
                DirectSourceAuthority::Program(program) => {
                    program.advance_interactions(wall_time_seconds)
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback
                    .reader
                    .advance_interactions(wall_time_seconds)
                    .map_err(js_error),
            }
        }

        fn retire_execution_source(&mut self) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.retire_execution_source().map_err(js_error)
                }
                DirectSourceAuthority::Program(program) => program.retire_execution_source(),
                // A reader has no mutable semantic arena or temporary GlowPulse attachment.
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => Ok(()),
            }
        }

        /// Realtime host timer and RAF callbacks can carry out-of-order sampled
        /// wall times. Only a prepared reader may ignore a stale clock sample;
        /// explicit history advancement continues to reject backwards time.
        fn stale_prepared_clock_sample(&self, requested_time: f64) -> bool {
            if !requested_time.is_finite() {
                return false;
            }
            match &self.authority {
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    requested_time < playback.reader.frame().time
                }
                DirectSourceAuthority::Session { .. } | DirectSourceAuthority::Program(_) => false,
            }
        }

        #[cfg(feature = "prepared-prefix")]
        fn take_prepared_clock_reanchor(&mut self) -> bool {
            match &mut self.authority {
                DirectSourceAuthority::Prepared(playback) => playback.take_clock_reanchor(),
                DirectSourceAuthority::Session { .. } | DirectSourceAuthority::Program(_) => false,
            }
        }

        fn drive_from_clock(&mut self, requested_time: f64) -> Result<(), JsValue> {
            if self.stale_prepared_clock_sample(requested_time) {
                return Ok(());
            }
            self.drive_to(requested_time)
        }

        fn drive_to(&mut self, requested_time: f64) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, callbacks } => {
                    callbacks
                        .advance_to(session.session_mut(), requested_time)
                        .map_err(js_error)?;
                    Ok(())
                }
                DirectSourceAuthority::Program(program) => program.drive_to(requested_time),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    playback.advance(requested_time).map_err(js_error)
                }
            }
        }

        fn resource_publication(&self) -> RendererPublication<'_> {
            match &self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session().resource_publication()
                }
                DirectSourceAuthority::Program(program) => program.session().resource_publication(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => playback.reader.resource_publication(),
            }
        }

        fn take_renderer_publication(&mut self) -> RendererPublication<'_> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    session.session_mut().take_renderer_publication()
                }
                DirectSourceAuthority::Program(program) => program.take_renderer_publication(),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    playback.reader.take_renderer_publication()
                }
            }
        }

        fn admit_rendered_publication(
            &mut self,
            publication: noon_core::PublicationContext,
        ) -> Result<bool, JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { .. } => Ok(false),
                DirectSourceAuthority::Program(program) => {
                    program.admit_rendered_publication(publication)
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => Ok(false),
            }
        }

        fn set_native_state_input(
            &mut self,
            source: NativeStateSource,
            value: NativeInputValue,
        ) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => session
                    .session_mut()
                    .set_native_state_input(source, value)
                    .map(|_| ())
                    .map_err(js_error),
                DirectSourceAuthority::Program(program) => {
                    program.set_native_state_input(source, value)
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => Err(js_message(
                    "prepared playback does not admit causal state input",
                )),
            }
        }

        fn emit_native_event(&mut self, source: NativeEventSource) -> Result<(), JsValue> {
            let sequence = self.next_native_event_sequence;
            let next = sequence
                .checked_add(1)
                .ok_or_else(|| js_message("native input event sequence exhausted"))?;
            let occurrence = NativeEventOccurrence::new(sequence, source);
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => session
                    .session_mut()
                    .emit_native_event(occurrence)
                    .map(|_| ())
                    .map_err(js_error)?,
                DirectSourceAuthority::Program(program) => program.emit_native_event(occurrence)?,
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(_) => {
                    return Err(js_message("prepared playback does not admit causal events"))
                }
            }
            self.next_native_event_sequence = next;
            Ok(())
        }

        fn submit_browser_pointer(
            &mut self,
            input: BrowserPointerInput,
            presentation: &mut DirectPointerPresentation,
        ) -> Result<Option<NativePointerInputPublication>, JsValue> {
            let binding = &mut self.browser_pointer_binding;
            let sequence = &mut self.next_native_event_sequence;
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    presentation.submit(session.as_mut(), binding, sequence, input)
                }
                DirectSourceAuthority::Program(program) => {
                    presentation.submit(program.as_mut(), binding, sequence, input)
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    presentation.submit(&mut playback.reader, binding, sequence, input)
                }
            }
            .map_err(js_error)
        }

        fn scroll_inspection(
            &mut self,
            presentation: &mut DirectPointerPresentation,
            revision: u64,
            viewport: Vec2,
            surface: Vec2,
            delta_pixels: f64,
        ) -> Result<Option<bool>, JsValue> {
            let binding = &mut self.browser_pointer_binding;
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => presentation.scroll(
                    session.as_mut(),
                    binding,
                    revision,
                    viewport,
                    surface,
                    delta_pixels,
                ),
                DirectSourceAuthority::Program(program) => presentation.scroll(
                    program.as_mut(),
                    binding,
                    revision,
                    viewport,
                    surface,
                    delta_pixels,
                ),
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => presentation.scroll(
                    &mut playback.reader,
                    binding,
                    revision,
                    viewport,
                    surface,
                    delta_pixels,
                ),
            }
            .map_err(js_error)
        }

        fn cancel_browser_pointer(&mut self, retire_source: bool) -> Result<(), JsValue> {
            let binding = &mut self.browser_pointer_binding;
            let sequence = &mut self.next_native_event_sequence;
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => {
                    browser_pointer_input::cancel_browser_pointer_input(
                        session.as_mut(),
                        binding,
                        sequence,
                        retire_source,
                    )
                }
                DirectSourceAuthority::Program(program) => {
                    browser_pointer_input::cancel_browser_pointer_input(
                        program.as_mut(),
                        binding,
                        sequence,
                        retire_source,
                    )
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => {
                    browser_pointer_input::cancel_browser_pointer_input(
                        &mut playback.reader,
                        binding,
                        sequence,
                        retire_source,
                    )
                }
            }
            .map_err(js_error)
        }

        fn set_pointer_fill_selection(&mut self, max_movement: Option<f32>) -> Result<(), JsValue> {
            match &mut self.authority {
                DirectSourceAuthority::Session { session, .. } => match max_movement {
                    Some(value) => session.session_mut().enable_pointer_fill_selection(value),
                    None => session.session_mut().disable_pointer_fill_selection(),
                }
                .map_err(js_error),
                DirectSourceAuthority::Program(program) => {
                    program.set_pointer_fill_selection(max_movement)
                }
                #[cfg(feature = "prepared-prefix")]
                DirectSourceAuthority::Prepared(playback) => match max_movement {
                    Some(value) => playback.reader.enable_pointer_fill_selection(value),
                    None => playback.reader.disable_pointer_fill_selection(),
                }
                .map_err(js_error),
            }
        }

        fn live_object_count(&self) -> usize {
            self.painter_order()
                .iter()
                .filter(|&&index| {
                    self.frame()
                        .presences
                        .get(index as usize)
                        .copied()
                        .unwrap_or(false)
                })
                .count()
        }
    }

    #[wasm_bindgen(js_name = ExecutionCanvasRenderer)]
    pub struct WasmExecutionCanvasRenderer {
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
        device: wgpu::Device,
        queue: wgpu::Queue,
        backend: wgpu::Backend,
        canvas: OffscreenCanvas,
        config: wgpu::SurfaceConfiguration,
        drawable: bool,
        source: DirectExecutionSource,
        direct_wake_clock: BrowserExecutionWakeClock,
        section_navigation: noon::SceneSectionNavigation,
        /// Explicit viewer transport control over the existing wake mapping.
        /// Audio and scene-control sessions start paused; preparation is silent.
        direct_paused: bool,
        /// Admission-time bound borrowed from the immutable Runtime timeline.
        /// Hosts without audio or controls retain their unbounded wake behavior.
        finite_transport_end: Option<f64>,
        audio_controls: ViewerAudioControls,
        audio_output: Option<WebAudioOutput>,
        pending_scene_control: Option<PendingSceneControl>,
        /// One observed wall-time target, not a second semantic scheduler.
        sampled_scene_target: Option<f64>,
        direct_preparer: RetainedFramePreparer,
        renderer: GpuRenderer,
        effect_program_task: EffectProgramTask,
        prepared_effect_modules: Option<noon_render_wgpu::PreparedEffectPrograms>,
        view_output: AuthoredViewOutput,
        working_profile: noon_core::ViewColorProfile,
        direct_text_gpu: RetainedTextGpuState,
        timestamp_query_supported: bool,
        timestamp_profiler: Option<GpuTimestampProfiler>,
        camera_center: Vec2,
        camera_height: f32,
        clear_color: wgpu::Color,
        last_draw_calls: usize,
        last_text_draw_calls: usize,
        last_instances_drawn: usize,
        last_bytes_uploaded: usize,
        last_geometry_cache_misses: usize,
        gpu_generation: u32,
        gpu_diagnostics: GpuDiagnosticMailbox,
        webgl_context_lifecycle: crate::webgl_context_lifecycle::WebGlContextLifecycle,
        surface_frame_pending: bool,
        pointer_presentation: DirectPointerPresentation,
        selection_overlay: OverlayGpuState,
        last_selection_presentation: Option<PointerSelectionPresentation>,
    }

    #[wasm_bindgen(js_class = ExecutionCanvasRenderer)]
    impl WasmExecutionCanvasRenderer {
        /// Release input-owned semantic state before disposing this source.
        /// GPU recovery retains the source and must not call this boundary.
        #[wasm_bindgen(js_name = retireExecutionSource)]
        pub fn retire_execution_source(&mut self) -> Result<(), JsValue> {
            self.source.retire_execution_source()?;
            self.effect_program_task.cancel();
            self.prepared_effect_modules = None;
            Ok(())
        }

        /// Recreate the complete WebGL wgpu stack after context restoration:
        /// the old device and queue retain context-created GPU resources.
        #[wasm_bindgen(js_name = recoverWebGlContext)]
        pub async fn recover_webgl_context(&mut self) -> Result<bool, JsValue> {
            if self.backend != wgpu::Backend::Gl || !self.webgl_context_lifecycle.recovery_pending()
            {
                return Ok(false);
            }
            self.pause_audio_for_host_failure();
            self.invalidate_pointer_surface()?;
            let next_generation = self
                .gpu_generation
                .checked_add(1)
                .ok_or_else(|| js_message("GPU recovery generation exhausted"))?;
            let profiling_enabled = self.timestamp_profiler.is_some();
            let InitializedGpu {
                instance,
                surface,
                device,
                queue,
                backend,
                config,
                view_output,
                timestamp_query_supported,
            } = initialize_gpu(&self.canvas, self.config.width, self.config.height).await?;
            if backend != wgpu::Backend::Gl {
                return Err(js_message(
                    "WebGL context recovery unexpectedly selected a different GPU backend",
                ));
            }
            install_wgpu_error_handler(
                &device,
                next_generation,
                backend,
                self.gpu_diagnostics.clone(),
            );
            let mut renderer = GpuRenderer::new(&device, &queue, config.format);
            {
                let publication = self.source.resource_publication();
                let work = renderer
                    .prepare_effect_programs(&device, &publication)
                    .await
                    .map_err(js_error)?;
                self.effect_program_task.record(work);
            }
            let direct_text_gpu = renderer.create_retained_text_state(&device, &queue);

            self.instance = instance;
            self.surface = surface;
            self.device = device;
            self.queue = queue;
            self.backend = backend;
            self.config = config;
            self.timestamp_query_supported = timestamp_query_supported;
            self.renderer = renderer;
            self.effect_program_task.cancel();
            self.prepared_effect_modules = None;
            self.view_output = view_output;
            self.working_profile = noon_core::ViewColorProfile::Compatibility;
            self.direct_text_gpu = direct_text_gpu;
            self.direct_preparer = RetainedFramePreparer::new();
            self.selection_overlay = OverlayGpuState::default();
            self.timestamp_profiler =
                profiling_enabled.then(|| GpuTimestampProfiler::new(&self.device, &self.queue));
            self.gpu_generation = next_generation;
            self.surface_frame_pending = true;
            self.last_draw_calls = 0;
            self.last_text_draw_calls = 0;
            self.last_instances_drawn = 0;
            self.last_bytes_uploaded = 0;
            self.last_geometry_cache_misses = 0;
            self.update_camera()?;
            self.webgl_context_lifecycle.finish_recovery();
            Ok(true)
        }

        /// Replace only WebGPU-owned platform state after the browser loses the
        /// current device. Semantic execution/session state remains authoritative.
        #[wasm_bindgen(js_name = recoverWebGpuDevice)]
        pub async fn recover_webgpu_device(&mut self) -> Result<bool, JsValue> {
            if self.backend != wgpu::Backend::BrowserWebGpu
                || !self
                    .gpu_diagnostics
                    .device_loss_pending(self.gpu_generation)
            {
                return Ok(false);
            }

            self.pause_audio_for_host_failure();
            self.invalidate_pointer_surface()?;
            let lost_generation = self.gpu_generation;
            let next_generation = lost_generation
                .checked_add(1)
                .ok_or_else(|| js_message("GPU recovery generation exhausted"))?;
            let profiling_enabled = self.timestamp_profiler.is_some();
            let InitializedGpu {
                instance,
                surface,
                device,
                queue,
                backend,
                config,
                view_output,
                timestamp_query_supported,
            } = initialize_webgpu(&self.canvas, self.config.width, self.config.height)
                .await
                .map_err(|error| js_message(&format!("WebGPU device recovery failed: {error}")))?;
            if backend != wgpu::Backend::BrowserWebGpu {
                return Err(js_message(
                    "WebGPU device recovery unexpectedly selected a different GPU backend",
                ));
            }

            install_wgpu_error_handler(
                &device,
                next_generation,
                backend,
                self.gpu_diagnostics.clone(),
            );
            let mut renderer = GpuRenderer::new(&device, &queue, config.format);
            {
                let publication = self.source.resource_publication();
                let work = renderer
                    .prepare_effect_programs(&device, &publication)
                    .await
                    .map_err(js_error)?;
                self.effect_program_task.record(work);
            }
            let direct_text_gpu = renderer.create_retained_text_state(&device, &queue);

            // The WebGPU backend has no destructor-side browser teardown. Once
            // a replacement is ready, retire the previous browser device.
            if self.backend == wgpu::Backend::BrowserWebGpu {
                self.device.destroy();
            }
            self.instance = instance;
            self.surface = surface;
            self.device = device;
            self.queue = queue;
            self.backend = backend;
            self.config = config;
            self.timestamp_query_supported = timestamp_query_supported;
            self.renderer = renderer;
            self.effect_program_task.cancel();
            self.prepared_effect_modules = None;
            self.view_output = view_output;
            self.working_profile = noon_core::ViewColorProfile::Compatibility;
            self.direct_text_gpu = direct_text_gpu;
            self.direct_preparer = RetainedFramePreparer::new();
            self.selection_overlay = OverlayGpuState::default();
            self.timestamp_profiler =
                profiling_enabled.then(|| GpuTimestampProfiler::new(&self.device, &self.queue));
            self.gpu_generation = next_generation;
            self.surface_frame_pending = true;
            self.last_draw_calls = 0;
            self.last_text_draw_calls = 0;
            self.last_instances_drawn = 0;
            self.last_bytes_uploaded = 0;
            self.last_geometry_cache_misses = 0;
            self.update_camera()?;
            self.gpu_diagnostics.clear_device_loss(lost_generation);
            Ok(true)
        }

        /// Device-resource observations only; no scene/time state is mirrored here.
        #[cfg(any(debug_assertions, feature = "renderer-smoke"))]
        #[wasm_bindgen(js_name = debugEffectProgramsJson)]
        pub fn debug_effect_programs_json(&self) -> String {
            let [rows, programs] = self.renderer.resident_effect_program_counts();
            serde_json::json!({
                "rows": rows, "programs": programs,
                "pipelineCompiles": self.effect_program_task.pipeline_compiles,
                "pending": self.effect_program_task.is_pending(),
            })
            .to_string()
        }

        pub fn render(&mut self) -> Result<bool, JsValue> {
            let result = (|| {
                if self.webgl_context_lifecycle.is_lost() {
                    self.pointer_presentation.invalidate();
                    self.pause_audio_for_host_failure();
                    return Ok(false);
                }
                if self.webgl_context_lifecycle.recovery_pending() {
                    self.pointer_presentation.invalidate();
                    self.pause_audio_for_host_failure();
                    return Ok(false);
                }
                if self.backend == wgpu::Backend::BrowserWebGpu
                    && self
                        .gpu_diagnostics
                        .device_loss_pending(self.gpu_generation)
                {
                    self.pointer_presentation.invalidate();
                    self.pause_audio_for_host_failure();
                    return Ok(false);
                }
                let changes_pending = self.source.frame_pending()
                    || self.source.pending_effect_programs().is_some()
                    || self.surface_frame_pending
                    || self
                        .pointer_presentation
                        .needs_refresh(self.source.pointer_target())
                    || self.selection_pending();
                if !self.drawable {
                    self.pause_audio_for_host_failure();
                    return Ok(false);
                }
                if !changes_pending {
                    return Ok(false);
                }

                if !self.prepare_direct_effect_programs()? {
                    return Ok(false);
                }
                let (surface_texture, reconfigure_after_present) =
                    match self.surface.get_current_texture() {
                        wgpu::CurrentSurfaceTexture::Success(texture) => (texture, false),
                        wgpu::CurrentSurfaceTexture::Suboptimal(texture) => (texture, true),
                        wgpu::CurrentSurfaceTexture::Timeout
                        | wgpu::CurrentSurfaceTexture::Occluded => {
                            self.pause_audio_for_host_failure();
                            return Ok(false);
                        }
                        wgpu::CurrentSurfaceTexture::Outdated => {
                            self.invalidate_pointer_surface()?;
                            self.surface_frame_pending = true;
                            self.surface.configure(&self.device, &self.config);
                            return Ok(false);
                        }
                        wgpu::CurrentSurfaceTexture::Lost => {
                            self.pause_audio_for_host_failure();
                            self.invalidate_pointer_surface()?;
                            self.surface_frame_pending = true;
                            if self.backend == wgpu::Backend::Gl {
                                self.webgl_context_lifecycle.mark_recovery_pending();
                            } else {
                                self.surface = create_surface(&self.instance, &self.canvas)?;
                                self.surface.configure(&self.device, &self.config);
                            }
                            return Ok(false);
                        }
                        // The device error callback owns validation diagnostics. Keep
                        // the pending frame intact so a recoverable validation can be
                        // reported once and presentation retried unchanged.
                        wgpu::CurrentSurfaceTexture::Validation => {
                            self.pause_audio_for_host_failure();
                            return Ok(false);
                        }
                    };

                self.render_direct(surface_texture, reconfigure_after_present)
            })();
            if result.is_err() {
                self.pause_audio_for_host_failure();
            }
            result
        }

        pub fn resize(&mut self, width: u32, height: u32) -> Result<(), JsValue> {
            // Assigning canvas dimensions clears its contents even when unchanged.
            if self.canvas.width() == width && self.canvas.height() == height {
                return Ok(());
            }
            if width > 0
                && height > 0
                && self.working_profile == noon_core::ViewColorProfile::LinearHdr
            {
                AuthoredViewOutput::validate_extent(&self.device, [width, height])
                    .map_err(js_error)?;
            }
            self.invalidate_pointer_surface()?;
            self.surface_frame_pending = true;
            self.canvas.set_width(width);
            self.canvas.set_height(height);
            self.drawable = width > 0 && height > 0;
            if !self.drawable {
                self.pause_audio_for_host_failure();
                return Ok(());
            }
            if self.config.width != width || self.config.height != height {
                self.config.width = width;
                self.config.height = height;
                self.surface.configure(&self.device, &self.config);
            }
            self.update_camera()
        }

        /// Manual camera control remains as a low-level host API. Authoritative
        /// direct-session camera updates overwrite it when published.
        #[wasm_bindgen(js_name = setCamera)]
        pub fn set_camera(
            &mut self,
            center_x: f32,
            center_y: f32,
            world_height: f32,
        ) -> Result<(), JsValue> {
            let center = Vec2::new(center_x, center_y);
            Camera2D::new(center, Vec2::new(world_height, world_height)).map_err(js_error)?;
            self.camera_center = center;
            self.camera_height = world_height;
            self.update_camera()
        }

        #[wasm_bindgen(js_name = rendererBackend)]
        pub fn renderer_backend(&self) -> String {
            match self.backend {
                wgpu::Backend::BrowserWebGpu => "WebGPU".to_owned(),
                wgpu::Backend::Gl => "WebGL2".to_owned(),
                other => format!("{other:?}"),
            }
        }

        #[wasm_bindgen(js_name = gpuGeneration)]
        pub fn gpu_generation(&self) -> u32 {
            self.gpu_generation
        }

        /// Actual device identity, queried once outside a measurement loop.
        #[wasm_bindgen(js_name = rendererAdapterInfo)]
        pub fn renderer_adapter_info(&self) -> Result<String, JsValue> {
            crate::gpu_diagnostics::renderer_adapter_info(&self.device).map_err(js_error)
        }

        #[wasm_bindgen(js_name = takeGpuDiagnosticJson)]
        pub fn take_gpu_diagnostic_json(&self) -> Result<Option<String>, JsValue> {
            self.gpu_diagnostics
                .take_for_generation(self.gpu_generation)
                .map(|diagnostic| serde_json::to_string(&diagnostic).map_err(js_error))
                .transpose()
        }

        /// Drain asynchronously completed WebGPU render-pass timestamps. The
        /// host never waits for a mapped buffer while presenting a frame.
        #[wasm_bindgen(js_name = takeGpuTimestampJson)]
        pub fn take_gpu_timestamp_json(&self) -> Result<String, JsValue> {
            let metrics = self
                .timestamp_profiler
                .as_ref()
                .map(GpuTimestampProfiler::take_metrics)
                .unwrap_or_default();
            serde_json::to_string(&metrics).map_err(js_error)
        }

        /// Timestamp diagnostics are opt-in so ordinary browser presentation
        /// never allocates or maps profiling buffers.
        #[wasm_bindgen(js_name = enableGpuTimestampProfiling)]
        pub fn enable_gpu_timestamp_profiling(&mut self, enabled: bool) -> bool {
            if !enabled {
                self.timestamp_profiler = None;
                return false;
            }
            if !self.timestamp_query_supported {
                return false;
            }
            if self.timestamp_profiler.is_none() {
                self.timestamp_profiler =
                    Some(GpuTimestampProfiler::new(&self.device, &self.queue));
            }
            true
        }

        /// Start a new measurement window only once preceding asynchronous
        /// readbacks have drained, keeping its counters frame-local.
        #[wasm_bindgen(js_name = resetGpuTimestampMetrics)]
        pub fn reset_gpu_timestamp_metrics(&self) -> bool {
            self.timestamp_profiler
                .as_ref()
                .is_some_and(GpuTimestampProfiler::reset)
        }

        pub fn time(&self) -> f64 {
            self.source.frame().time
        }

        #[cfg(feature = "prepared-prefix")]
        #[wasm_bindgen(js_name = preparedPlaybackStateJson)]
        pub fn prepared_playback_state_json(&self) -> Result<String, JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            serde_json::to_string(&playback.observation()).map_err(js_error)
        }

        /// Pause authored prepared playback without stopping temporary effects.
        #[cfg(feature = "prepared-prefix")]
        #[wasm_bindgen(js_name = setPreparedPlaying)]
        pub fn set_prepared_playing(&mut self, playing: bool) -> Result<(), JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &mut self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            if playback.set_playing(playing) {
                self.direct_wake_clock = BrowserExecutionWakeClock::default();
                self.sampled_scene_target = None;
            }
            Ok(())
        }

        /// Configure the existing gallery loop policy for a prepared reader.
        #[cfg(feature = "prepared-prefix")]
        #[wasm_bindgen(js_name = setPreparedLoopDuration)]
        pub fn set_prepared_loop_duration(&mut self, duration: Option<f64>) -> Result<(), JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &mut self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            playback.set_loop_duration(duration).map_err(js_message)?;
            self.direct_wake_clock = BrowserExecutionWakeClock::default();
            self.sampled_scene_target = None;
            Ok(())
        }

        /// Explicit test/debug observation, not a scene transport or clock authority.
        #[cfg(all(
            feature = "prepared-prefix",
            any(debug_assertions, feature = "renderer-smoke")
        ))]
        #[wasm_bindgen(js_name = debugPreparedPlaybackJson)]
        pub fn debug_prepared_playback_json(&self) -> Result<String, JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            serde_json::to_string(&playback.observation()).map_err(js_error)
        }

        #[wasm_bindgen(js_name = sectionCount)]
        pub fn section_count(&self) -> usize {
            self.section_navigation.sections().len()
        }

        #[wasm_bindgen(js_name = sectionName)]
        pub fn section_name(&self, index: usize) -> Result<String, JsValue> {
            self.section_navigation
                .sections()
                .get(index)
                .map(|section| section.name.clone())
                .ok_or_else(|| js_message("unknown scene section"))
        }

        #[wasm_bindgen(js_name = sectionTime)]
        pub fn section_time(&self, index: usize) -> Result<f64, JsValue> {
            self.section_navigation
                .sections()
                .get(index)
                .map(|section| section.time)
                .ok_or_else(|| js_message("unknown scene section"))
        }

        /// Resolve the authored marker in shared Rust and use the ordinary
        /// coherent seek, including its audio stop/reschedule behavior.
        #[wasm_bindgen(js_name = seekSectionDirect)]
        pub fn seek_section(&mut self, previous: bool, wall_time_ms: f64) -> Result<bool, JsValue> {
            if !wall_time_ms.is_finite() {
                return Err(js_message(
                    "section navigation requires a finite browser timestamp",
                ));
            }
            let direction = if previous {
                noon::SectionNavigation::Previous
            } else {
                noon::SectionNavigation::Next
            };
            let observed_time = if self.direct_paused {
                self.time()
            } else {
                self.direct_wake_clock
                    .scene_time_at(wall_time_ms)
                    .map(|time| self.bound_transport_target(time).max(self.time()))
                    .unwrap_or_else(|| self.time())
            };
            let target = self
                .section_navigation
                .target(observed_time, direction)
                .map_err(|error| js_message(&error))?
                .map(|(_, section)| section.time);
            let Some(time) = target else {
                return Ok(false);
            };
            self.seek(time)?;
            Ok(true)
        }

        /// Read-only diagnostic identity; never feeds back into engine execution.
        #[cfg(any(debug_assertions, feature = "renderer-smoke"))]
        #[wasm_bindgen(js_name = directSceneRevision)]
        pub fn direct_scene_revision(&self) -> Result<u64, JsValue> {
            Ok(self.source.publication_context().scene_revision().get())
        }

        /// Seek a direct Rust/WASM execution session and publish its renderer-facing changes.
        #[wasm_bindgen(js_name = seekDirect)]
        pub fn seek(&mut self, time: f64) -> Result<bool, JsValue> {
            self.ensure_direct_source_idle()?;
            if self
                .finite_transport_end
                .is_some_and(|end| !time.is_finite() || time < 0.0 || time > end)
            {
                return Err(js_message(
                    "direct seek time must lie within the admitted finite timeline",
                ));
            }
            self.source.seek(time)?;
            let motion_blur = self.source.playback_motion_blur() > 0.0;
            if motion_blur {
                self.renderer.reset_playback_motion_blur();
                self.surface_frame_pending = true;
            }
            let pending = self.source.frame_pending();
            let camera = self.source.inspection_camera().map_err(js_error);
            self.pending_scene_control = None;
            self.direct_wake_clock = BrowserExecutionWakeClock::default();
            self.sampled_scene_target = None;
            self.release_audio()?;
            let camera_result = camera.and_then(|camera| self.sync_camera(camera));
            if let Err(error) = camera_result {
                self.stop_audio();
                if self.source.has_audio() {
                    self.direct_paused = true;
                }
                return Err(error);
            }
            if let Some(output) = &mut self.audio_output {
                if let Err(error) = output.preload(self.source.authored_session()?) {
                    self.stop_audio();
                    self.direct_paused = true;
                    return Err(error);
                }
            }
            Ok(pending || (motion_blur && self.surface_frame_pending) || self.selection_pending())
        }

        /// Unlock browser audio from a user gesture without advancing the scene.
        /// Await the returned promise, then call resumeDirect to start playback.
        #[wasm_bindgen(js_name = enableAudio)]
        pub fn enable_audio(&mut self) -> Result<js_sys::Promise, JsValue> {
            self.ensure_audio_profile()?;
            if !self.source.has_audio() {
                return Err(js_message(
                    "this execution session contains no authored audio",
                ));
            }
            if !self.direct_paused {
                return Err(js_message(
                    "pause direct playback before enabling its audio device",
                ));
            }
            if self.audio_output.is_none() {
                self.audio_output = Some(WebAudioOutput::new(self.audio_controls)?);
            }
            let output = self.audio_output.as_mut().unwrap();
            output.preload(self.source.authored_session()?)?;
            output.unlock()
        }

        /// Pause at one accepted authored-time observation, including an interval
        /// whose unchanged visual frame has been sleeping on a runtime deadline.
        #[wasm_bindgen(js_name = pauseDirect)]
        pub fn pause_direct(&mut self, wall_time_ms: f64) -> Result<bool, JsValue> {
            self.ensure_direct_transport_profile()?;
            if !wall_time_ms.is_finite() {
                return Err(js_message(
                    "direct pause requires a finite browser timestamp",
                ));
            }
            let target = (!self.direct_paused)
                .then(|| self.direct_wake_clock.scene_time_at(wall_time_ms))
                .flatten();
            self.pending_scene_control = None;
            // Freeze authored time now and release ordinary playback briefly.
            // Hidden-page and failure cancellation still silence immediately.
            self.direct_paused = true;
            self.release_audio()?;
            self.direct_wake_clock = BrowserExecutionWakeClock::default();
            self.sampled_scene_target = None;
            let observation: Result<(), JsValue> = (|| {
                if let Some(target) = target {
                    if !self.source.frame_pending() {
                        let target = self
                            .bound_transport_target(self.source.bounded_realtime_target(target));
                        self.source.drive_from_clock(target)?;
                        let camera = self.source.inspection_camera().map_err(js_error)?;
                        self.sync_camera(camera)?;
                    }
                }
                Ok(())
            })();
            if let Err(error) = observation {
                self.stop_audio();
                return Err(error);
            }
            let motion_blur = self.source.playback_motion_blur() > 0.0;
            if motion_blur {
                self.renderer.reset_playback_motion_blur();
                self.surface_frame_pending = true;
            }
            Ok(self.source.frame_pending() || motion_blur)
        }

        /// Resume at the next accepted browser wake using the existing direct
        /// clock. No device or authored time advances during control latency.
        #[wasm_bindgen(js_name = resumeDirect)]
        pub fn resume_direct(&mut self) -> Result<(), JsValue> {
            self.ensure_direct_transport_profile()?;
            self.pending_scene_control = None;
            if !self.direct_paused {
                return Ok(());
            }
            if self.source.has_audio()
                && !self
                    .audio_output
                    .as_ref()
                    .is_some_and(WebAudioOutput::is_ready)
            {
                return Err(js_message(
                    "enable audio from a user gesture before resuming playback",
                ));
            }
            // A preceding pause may still own one device-only release. The
            // next anchor starts at its exact source offset behind that bus.
            self.direct_wake_clock = BrowserExecutionWakeClock::default();
            self.sampled_scene_target = None;
            self.direct_paused = false;
            Ok(())
        }

        #[wasm_bindgen(js_name = isDirectPlaying)]
        pub fn is_direct_playing(&self) -> bool {
            !self.direct_paused
                && (self.source.source_active()
                    || !matches!(
                        self.source.wake_plan().cadence(),
                        BrowserExecutionCadence::Idle
                    ))
        }

        /// Viewer gain is separate from authored clip gain and is never exported.
        #[wasm_bindgen(js_name = setAudioVolume)]
        pub fn set_audio_volume(&mut self, volume: f64) -> Result<(), JsValue> {
            self.audio_controls.set_volume(volume).map_err(js_error)?;
            if let Some(output) = &mut self.audio_output {
                if let Err(error) = output.set_controls(self.audio_controls) {
                    self.pause_audio_for_host_failure();
                    return Err(error);
                }
            }
            Ok(())
        }

        #[wasm_bindgen(js_name = audioVolume)]
        pub fn audio_volume(&self) -> f64 {
            self.audio_controls.volume()
        }

        #[wasm_bindgen(js_name = setAudioMuted)]
        pub fn set_audio_muted(&mut self, muted: bool) -> Result<(), JsValue> {
            self.audio_controls.set_muted(muted);
            if let Some(output) = &mut self.audio_output {
                if let Err(error) = output.set_controls(self.audio_controls) {
                    self.pause_audio_for_host_failure();
                    return Err(error);
                }
            }
            Ok(())
        }

        #[wasm_bindgen(js_name = audioMuted)]
        pub fn audio_muted(&self) -> bool {
            self.audio_controls.muted()
        }

        #[wasm_bindgen(js_name = audioEnabled)]
        pub fn audio_enabled(&self) -> bool {
            self.audio_output
                .as_ref()
                .is_some_and(WebAudioOutput::is_ready)
        }

        /// Count retained device voices, including future voices and the one
        /// bounded release graph. This diagnostic never drives authored time.
        #[wasm_bindgen(js_name = audioVoiceCount)]
        pub fn audio_voice_count(&self) -> usize {
            self.audio_output
                .as_ref()
                .map_or(0, WebAudioOutput::voice_count)
        }

        /// Retire every device node and pending unlock capability immediately.
        #[wasm_bindgen(js_name = disposeAudio)]
        pub fn dispose_audio(&mut self) {
            self.pending_scene_control = None;
            self.audio_output = None;
            if self.source.has_audio() {
                self.direct_paused = true;
                self.direct_wake_clock = BrowserExecutionWakeClock::default();
                self.sampled_scene_target = None;
            }
        }

        /// Return one direct-session browser scheduling directive. JavaScript owns
        /// only the concrete RAF/timer handles; cadence, deadlines, and presentation
        /// dirtiness remain derived from the authoritative ExecutionSession.
        #[wasm_bindgen(js_name = directWakeDirectiveJson)]
        pub fn direct_wake_directive_json(&mut self, wall_time_ms: f64) -> Result<String, JsValue> {
            let (present_now, wake) = self.direct_wake_directive(wall_time_ms)?;
            let (cadence, delay_ms) = match wake {
                BrowserHostWake::AnimationFrame => ("animation-frame", None),
                BrowserHostWake::TimerAfterMilliseconds(delay_ms) => ("timer", Some(delay_ms)),
                BrowserHostWake::Idle => ("idle", None),
            };
            serde_json::to_string(&DirectWakeDirectiveJson {
                present_now,
                cadence,
                delay_ms,
            })
            .map_err(js_error)
        }

        /// Advance direct authored time from one browser monotonic callback timestamp.
        ///
        /// A RAF advances continuously. A deterministic timer advances only after its
        /// runtime-authored deadline is due. Idle observations never advance scene time.
        #[wasm_bindgen(js_name = advanceDirectRealtime)]
        pub fn advance_direct_realtime(&mut self, wall_time_ms: f64) -> Result<bool, JsValue> {
            self.require_ready_audio_device()?;
            let (plan, scene_time) = self.direct_wake_observation();
            let directive = self
                .direct_wake_clock
                .directive_for_source(plan, wall_time_ms, scene_time, self.source.source_active())
                .ok_or_else(|| js_message("direct execution wake clock received invalid time"))?;
            self.start_audio_at_anchor(plan)?;

            let target_time = match (directive.wake(), plan.cadence()) {
                (BrowserHostWake::AnimationFrame, BrowserExecutionCadence::AnimationFrame) => {
                    Some(self.direct_scene_time_at(wall_time_ms)?)
                }
                (
                    BrowserHostWake::TimerAfterMilliseconds(delay_ms),
                    BrowserExecutionCadence::TimerAtSceneTime(scene_deadline),
                ) if delay_ms <= 0.0 => {
                    Some(self.direct_scene_time_at(wall_time_ms)?.max(scene_deadline))
                }
                (BrowserHostWake::TimerAfterMilliseconds(_), _) | (BrowserHostWake::Idle, _) => {
                    None
                }
                _ => {
                    return Err(js_message(
                        "direct execution wake directive diverged from session cadence",
                    ));
                }
            };

            let Some(target_time) = target_time else {
                self.source.advance_interactions(wall_time_ms / 1_000.0)?;
                return Ok(self.source.frame_pending());
            };
            // Hold the original wall-derived sample across required endpoint
            // admissions. Initial work still clips at its first publication.
            let wall_sample_target = self.bound_transport_target(target_time);
            let target_time =
                self.bound_transport_target(self.source.bounded_realtime_target(target_time));
            let (pending, camera, wrapped, presented_time) = {
                let direct = &mut self.source;
                if !direct.stale_prepared_clock_sample(target_time) {
                    direct.drive_to(target_time)?;
                }
                let wrapped = direct.take_prepared_clock_reanchor();
                direct.advance_interactions(wall_time_ms / 1_000.0)?;
                let camera = direct.inspection_camera().map_err(js_error)?;
                (direct.frame_pending(), camera, wrapped, direct.frame().time)
            };
            // Callback commits and ordinary source handoffs are elapsed wall
            // time, not explicit pauses. Preserve the same active epoch.
            self.sync_camera(camera)?;
            if wrapped {
                self.direct_wake_clock
                    .reanchor(wall_time_ms, presented_time)
                    .ok_or_else(|| js_message("prepared loop could not re-anchor its clock"))?;
            }
            self.sampled_scene_target = Some(if wrapped {
                presented_time
            } else {
                wall_sample_target
            });
            let (next_plan, next_scene_time) = self.direct_wake_observation();
            self.direct_wake_clock
                .directive_for_source(
                    next_plan,
                    wall_time_ms,
                    next_scene_time,
                    self.source.source_active(),
                )
                .ok_or_else(|| js_message("direct execution wake clock received invalid time"))?;
            self.start_audio_at_anchor(next_plan)?;
            Ok(pending)
        }

        /// One immutable DOM occurrence, converted into typed Rust input before
        /// session admission. These scalars cross only the platform ABI: neither
        /// scene nor runtime state is serialized between direct engine layers.
        #[allow(clippy::too_many_arguments)]
        #[wasm_bindgen(js_name = nativePointerInput)]
        pub fn native_pointer_input(
            &mut self,
            kind: String,
            source_id: f64,
            pointer_id: f64,
            view_revision: f64,
            surface_x: Option<f32>,
            surface_y: Option<f32>,
            viewport_width: Option<f32>,
            viewport_height: Option<f32>,
            button: Option<f64>,
            shift: bool,
            control: bool,
            alt: bool,
            meta: bool,
        ) -> Result<Option<bool>, JsValue> {
            let exact = browser_pointer_input::dom_integer;
            let input = BrowserPointerInput {
                kind: BrowserPointerKind::from_name(&kind).map_err(js_error)?,
                source_id: exact(source_id, 1.0, 9_007_199_254_740_991.0).map_err(js_error)? as u64,
                pointer_id: exact(pointer_id, f64::from(i32::MIN), f64::from(i32::MAX))
                    .map_err(js_error)? as i32,
                view_revision: exact(view_revision, 0.0, 9_007_199_254_740_991.0)
                    .map_err(js_error)? as u64,
                surface_x,
                surface_y,
                viewport_width,
                viewport_height,
                button: button
                    .map(|v| exact(v, 0.0, 255.0).map(|v| v as u8))
                    .transpose()
                    .map_err(js_error)?,
                shift,
                control,
                alt,
                meta,
            };
            if !self.source.has_native_pointer_subscribers() {
                return Ok(Some(false));
            }
            if !self.drawable
                || self.webgl_context_lifecycle.is_lost()
                || self.webgl_context_lifecycle.recovery_pending()
                || self
                    .gpu_diagnostics
                    .device_loss_pending(self.gpu_generation)
            {
                self.pending_scene_control = None;
                self.pointer_presentation.invalidate();
            }
            let publication = self
                .source
                .submit_browser_pointer(input, &mut self.pointer_presentation)?;
            let pending = self.finish_direct_native_input()?;
            if publication.is_none() {
                self.pending_scene_control = None;
            }
            if let Some(publication) = publication {
                if input.cancellation().is_some() {
                    self.pending_scene_control = None;
                }
                if let Some(control) = publication.playback_control() {
                    self.dispatch_scene_control(control, publication)?;
                }
            }
            // Undefined is a recoverable rejection, not an admitted clean sample.
            // The synchronous DOM caller retires the contact and requests redraw.
            Ok(publication.map(|_| pending || self.source.frame_pending()))
        }

        /// Existing input sequence of the single device-unlock request, if any.
        /// JavaScript only carries this receipt across the native Promise.
        #[wasm_bindgen(js_name = pendingSceneControlSequence)]
        pub fn pending_scene_control_sequence(&self) -> Option<u64> {
            self.pending_scene_control
                .as_ref()
                .map(|request| request.sequence)
        }

        #[wasm_bindgen(js_name = sceneControlAudioUnlock)]
        pub fn scene_control_audio_unlock(&self) -> Option<js_sys::Promise> {
            self.pending_scene_control
                .as_ref()
                .map(|request| request.unlock.clone())
        }

        /// Complete only the same admitted gesture against its unchanged
        /// publication. Pause, seek, another scene action, resize, retirement or an
        /// observed host failure invalidates it before a delayed Promise returns.
        #[wasm_bindgen(js_name = completeSceneControl)]
        pub fn complete_scene_control(&mut self, sequence: u64) -> Result<bool, JsValue> {
            let Some(request) = self.pending_scene_control.as_ref() else {
                return Ok(false);
            };
            if request.sequence != sequence {
                return Ok(false);
            }
            let publication = request.publication;
            self.pending_scene_control = None;
            if publication != self.source.publication_context()
                || !self.direct_paused
                || !self.drawable
                || self.webgl_context_lifecycle.is_lost()
                || self.webgl_context_lifecycle.recovery_pending()
                || self
                    .gpu_diagnostics
                    .device_loss_pending(self.gpu_generation)
                || web_sys::window()
                    .and_then(|window| window.document())
                    .is_some_and(|document| document.hidden())
            {
                return Ok(false);
            }
            self.resume_scene_playback()?;
            Ok(true)
        }

        /// Explicit viewer scroll opt-in. No semantic wheel event, animation
        /// track, authored-time advancement or serialized engine boundary.
        #[wasm_bindgen(js_name = nativeInspectionScroll)]
        pub fn native_inspection_scroll(
            &mut self,
            revision: f64,
            width: f32,
            height: f32,
            x: f32,
            y: f32,
            delta_pixels: f64,
        ) -> Result<Option<bool>, JsValue> {
            let revision =
                browser_pointer_input::dom_integer(revision, 0.0, 9_007_199_254_740_991.0)
                    .map_err(js_error)? as u64;
            if !self.drawable
                || self.webgl_context_lifecycle.is_lost()
                || self.webgl_context_lifecycle.recovery_pending()
                || self
                    .gpu_diagnostics
                    .device_loss_pending(self.gpu_generation)
            {
                self.pointer_presentation.invalidate();
            }
            let changed = self.source.scroll_inspection(
                &mut self.pointer_presentation,
                revision,
                Vec2::new(width, height),
                Vec2::new(x, y),
                delta_pixels,
            )?;
            self.finish_direct_native_input()?;
            Ok(changed)
        }

        /// Register the DOM content view before presentation. JavaScript supplies
        /// only platform coordinates; the Rust host captures its own frame.
        #[wasm_bindgen(js_name = setPointerView)]
        pub fn set_pointer_view(
            &mut self,
            revision: f64,
            width: f32,
            height: f32,
        ) -> Result<bool, JsValue> {
            let revision =
                browser_pointer_input::dom_integer(revision, 0.0, 9_007_199_254_740_991.0)
                    .map_err(js_error)? as u64;
            if !self
                .pointer_presentation
                .set_view(revision, Vec2::new(width, height))
                .map_err(js_error)?
            {
                return Ok(false);
            }
            self.pending_scene_control = None;
            self.source.cancel_browser_pointer(true)?;
            self.update_camera()?;
            Ok(true)
        }

        #[wasm_bindgen(js_name = setPointerFillSelection)]
        pub fn set_pointer_fill_selection(
            &mut self,
            max_movement: Option<f32>,
        ) -> Result<bool, JsValue> {
            self.apply_direct_native_input(|direct| direct.set_pointer_fill_selection(max_movement))
        }

        /// Explicit qualification/debug observation, never part of frame scheduling.
        #[cfg(any(debug_assertions, feature = "renderer-smoke"))]
        #[wasm_bindgen(js_name = debugSelectionFrameJson)]
        pub fn debug_selection_frame_json(&self) -> String {
            self.source.diagnostic_frame_value().to_string()
        }

        /// Explicit raster fixture/readback boundary; never used in Scene playback.
        #[cfg(any(debug_assertions, feature = "renderer-smoke"))]
        #[wasm_bindgen(js_name = qualifyGaussianBlurRaster)]
        pub async fn qualify_gaussian_blur_raster(
            &self,
            pixels: Vec<u8>,
            width: u32,
            height: u32,
            sigma: f64,
        ) -> Result<JsValue, JsValue> {
            crate::gaussian_blur_smoke::qualify(
                &self.device,
                &self.queue,
                pixels,
                width,
                height,
                sigma,
            )
            .await
        }

        /// Read-only qualification evidence, never used to construct an input token.
        #[cfg(any(debug_assertions, feature = "renderer-smoke"))]
        #[wasm_bindgen(js_name = debugPointerPresentationJson)]
        pub fn debug_pointer_presentation_json(&self) -> String {
            serde_json::json!({
                "current": self.source.publication_context().frame_epoch().get().to_string(),
                "presented": self.pointer_presentation.presented.as_ref().map(|frame|
                    frame.publication().frame_epoch().get().to_string()),
                "refreshPending": self.pointer_presentation.needs_refresh(self.source.pointer_target()),
                "view": self.pointer_presentation.viewport().map(|view| [view.x, view.y]),
                "inspectionRevision": self.source.inspection_view_revision().to_string(),
                "presentedInspectionRevision": self.pointer_presentation.presented.as_ref()
                    .map(|frame| frame.inspection_revision().to_string()),
                "camera": [self.camera_center.x, self.camera_center.y, self.camera_height],
            }).to_string()
        }

        /// Deliver one keyboard state sample followed by its ordered edge event.
        #[wasm_bindgen(js_name = nativeKey)]
        pub fn native_key(&mut self, code: String, pressed: bool) -> Result<bool, JsValue> {
            validate_native_name("key code", &code)?;
            self.apply_direct_native_input(move |direct| {
                direct.set_native_state_input(
                    NativeStateSource::Key { code: code.clone() },
                    NativeInputValue::Bool(pressed),
                )?;
                direct.emit_native_event(if pressed {
                    NativeEventSource::KeyPress { code }
                } else {
                    NativeEventSource::KeyRelease { code }
                })
            })
        }

        /// Deliver one CSS-pixel wheel sample followed by its ordered event.
        #[wasm_bindgen(js_name = nativeWheel)]
        pub fn native_wheel(&mut self, x: f32, y: f32) -> Result<bool, JsValue> {
            self.apply_direct_native_input(move |direct| {
                direct.set_native_state_input(
                    NativeStateSource::WheelDelta,
                    NativeInputValue::Vec2(Vec2::new(x, y)),
                )?;
                direct.emit_native_event(NativeEventSource::Wheel)
            })
        }

        /// Deliver one named scalar control sample.
        #[wasm_bindgen(js_name = nativeControl)]
        pub fn native_control(&mut self, name: String, value: f32) -> Result<bool, JsValue> {
            validate_native_name("control name", &name)?;
            self.set_native_state_input(
                NativeStateSource::Control { name },
                NativeInputValue::Scalar(value),
            )
        }

        /// Deliver one ordered named-control commit event.
        #[wasm_bindgen(js_name = nativeControlCommit)]
        pub fn native_control_commit(&mut self, name: String) -> Result<bool, JsValue> {
            validate_native_name("control name", &name)?;
            self.emit_native_event(NativeEventSource::ControlCommit { name })
        }

        #[wasm_bindgen(js_name = objectCount)]
        /// Live painter-order objects whose runtime presence is enabled.
        /// Retired stable frame rows are intentionally excluded.
        pub fn object_count(&self) -> usize {
            self.source.live_object_count()
        }

        #[wasm_bindgen(js_name = lastDrawCalls)]
        pub fn last_draw_calls(&self) -> usize {
            self.last_draw_calls
        }

        /// Draw calls issued for text from the direct mixed renderer's last frame.
        #[wasm_bindgen(js_name = lastTextDrawCalls)]
        pub fn last_text_draw_calls(&self) -> usize {
            self.last_text_draw_calls
        }

        #[wasm_bindgen(js_name = lastInstancesDrawn)]
        pub fn last_instances_drawn(&self) -> usize {
            self.last_instances_drawn
        }

        #[wasm_bindgen(js_name = lastBytesUploaded)]
        pub fn last_bytes_uploaded(&self) -> usize {
            self.last_bytes_uploaded
        }

        #[wasm_bindgen(js_name = lastGeometryCacheMisses)]
        pub fn last_geometry_cache_misses(&self) -> usize {
            self.last_geometry_cache_misses
        }
    }

    impl WasmExecutionCanvasRenderer {
        /// The Rust host consumes this typed observation directly. Only the
        /// existing JavaScript diagnostics/scheduling export serializes it.
        pub(crate) fn direct_wake_directive(
            &mut self,
            wall_time_ms: f64,
        ) -> Result<(bool, BrowserHostWake), JsValue> {
            self.require_ready_audio_device()?;
            let (plan, scene_time) = self.direct_wake_observation();
            let directive = self
                .direct_wake_clock
                .directive_for_source(plan, wall_time_ms, scene_time, self.source.source_active())
                .ok_or_else(|| js_message("direct execution wake clock received invalid time"))?;
            self.start_audio_at_anchor(plan)?;
            let wake = if self.source.interactions_active() {
                BrowserHostWake::AnimationFrame
            } else {
                directive.wake()
            };
            let present_now = self.drawable
                && (directive.present_now()
                    || self.source.pending_effect_programs().is_some()
                    || self.surface_frame_pending
                    || self
                        .pointer_presentation
                        .needs_refresh(self.source.pointer_target())
                    || self.selection_pending());
            Ok((present_now, wake))
        }

        #[cfg(feature = "blocking-scene")]
        pub(crate) async fn create_from_blocking_program(
            canvas: OffscreenCanvas,
            program: LiveProgram<noon::integration::BlockingContinuation>,
        ) -> Result<Self, JsValue> {
            let source = DirectExecutionSource::from_blocking_program(program)?;
            let camera = source.inspection_camera().map_err(js_error)?;
            Self::create_with_source(canvas, source, camera.center, camera.height).await
        }

        #[cfg(feature = "blocking-scene")]
        pub(crate) fn blocking_with_scene(
            &mut self,
            operation: &mut crate::blocking_scene::AuthoringOperation<'_>,
        ) -> Result<(), noon::ScriptError> {
            self.source
                .blocking_program()?
                .blocking_with_scene(operation)
        }

        #[cfg(feature = "blocking-scene")]
        pub(crate) fn blocking_begin(
            &mut self,
            boundary: noon::integration::BlockingBoundary,
        ) -> Result<(), noon::ScriptError> {
            self.source.blocking_program()?.blocking_begin(boundary)
        }

        #[cfg(feature = "blocking-scene")]
        pub(crate) fn blocking_complete(&mut self) -> Result<bool, noon::ScriptError> {
            self.source.blocking_program()?.blocking_complete()
        }

        #[cfg(feature = "blocking-scene")]
        pub(crate) fn blocking_finish(&mut self) -> Result<(), noon::ScriptError> {
            self.source.blocking_program()?.blocking_finish()
        }

        #[cfg(all(
            feature = "blocking-scene",
            any(debug_assertions, feature = "renderer-smoke")
        ))]
        pub(crate) fn blocking_clock_anchor(&self) -> Option<(f64, f64)> {
            self.direct_wake_clock.debug_anchor()
        }

        #[cfg(feature = "blocking-scene")]
        pub(crate) fn blocking_cancel(&mut self) -> Result<(), noon::ScriptError> {
            let result = self.source.blocking_program()?.blocking_cancel();
            self.effect_program_task.cancel();
            self.prepared_effect_modules = None;
            self.direct_wake_clock = BrowserExecutionWakeClock::default();
            self.sampled_scene_target = None;
            result
        }

        /// Install the independent reader as this canvas's sole presentation owner.
        /// The producer remains outside the host. No scene/history crosses JavaScript.
        #[cfg(feature = "prepared-prefix")]
        pub async fn create_from_prepared_prefix(
            canvas: OffscreenCanvas,
            reader: noon::PrefixReader,
        ) -> Result<Self, JsValue> {
            let camera = reader.inspection_camera().map_err(js_error)?;
            let source = DirectExecutionSource {
                authority: DirectSourceAuthority::Prepared(Box::new(
                    crate::prepared_canvas_playback::PreparedCanvasPlayback::new(reader),
                )),
                next_native_event_sequence: 0,
                browser_pointer_binding: None,
            };
            Self::create_with_source(canvas, source, camera.center, camera.height).await
        }

        /// Explicit allocation barrier, separate from future-history adoption.
        #[cfg(feature = "prepared-prefix")]
        pub fn reserve_prepared_prefix_capacity(
            &mut self,
            batch: &noon::PrefixBatch,
        ) -> Result<(), JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &mut self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            playback
                .reader
                .reserve_append_capacity(batch)
                .map_err(js_error)
        }

        /// Borrowed admission lets a caller retain a wrongly routed/capacity-limited batch.
        #[cfg(feature = "prepared-prefix")]
        pub fn preflight_prepared_prefix(
            &self,
            batch: &noon::PrefixBatch,
        ) -> Result<noon::PrefixBatchStats, JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            playback.reader.preflight_append(batch).map_err(js_error)
        }

        /// Typed same-context delivery; the host must wake its existing driver after
        /// success. Receiving history does not present, seek, or invalidate a receipt.
        #[cfg(feature = "prepared-prefix")]
        pub fn append_prepared_prefix(
            &mut self,
            batch: noon::PrefixBatch,
        ) -> Result<noon::PrefixBatchStats, JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &mut self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            let was_buffering = playback.buffering();
            let stats = playback.append(batch).map_err(js_error)?;
            if was_buffering && !playback.buffering() {
                self.direct_wake_clock = BrowserExecutionWakeClock::default();
                self.sampled_scene_target = None;
            }
            Ok(stats)
        }

        /// Read-only demand for a host-owned interpreter whose completed batch
        /// has already been adopted here. Hosts never reconstruct authored time
        /// from debug snapshots; a completed reader never requests more source.
        #[cfg(feature = "prepared-prefix")]
        pub fn prepared_source_needs_work(&self, lookahead_seconds: f64) -> Result<bool, JsValue> {
            let DirectSourceAuthority::Prepared(playback) = &self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            playback
                .needs_preparation(lookahead_seconds)
                .map_err(js_message)
        }

        /// Prepare at most one ordinary source continuation and deliver its batch.
        /// The source stays outside the canvas. Borrowed admission retains a
        /// rejected suffix for retry and prevents invoking the continuation twice.
        /// Hosts must yield between calls; one segment is not a wall-time bound.
        /// `None` means look-ahead demand is satisfied. Sleep until the ordinary
        /// playback driver or navigation wakes preparation, rather than polling.
        /// A buffered open frontier admits one refill even when the last evaluated
        /// sample predates a long wait; otherwise throttling could deadlock playback.
        #[cfg(feature = "prepared-prefix")]
        pub fn prepare_source_step<C: noon::LiveContinuation>(
            &mut self,
            source: &mut noon::PreparedSource<C>,
            lookahead_seconds: f64,
        ) -> Result<Option<noon::PreparedSourceStatus>, JsValue>
        where
            C::Error: std::fmt::Display,
        {
            // Check host ownership before calling any user code.
            let DirectSourceAuthority::Prepared(playback) = &self.source.authority else {
                return Err(js_message("canvas does not own a prepared reader"));
            };
            let target = playback
                .preparation_target(lookahead_seconds)
                .map_err(js_message)?;
            let buffering = playback.buffering();
            if source.status() == noon::PreparedSourceStatus::ReaderReady {
                return Err(js_message(
                    "take the source reader before preparing its canvas",
                ));
            }
            let progress = if buffering {
                source.prepare_next().map(Some)
            } else {
                source.prepare_until(target)
            }
            .map_err(js_error)?;
            match progress {
                Some(noon::PreparedSourceStatus::ExecutionRequired(requirement)) => {
                    return Err(js_error(format!(
                        "source requires observed execution: {requirement:?}"
                    )));
                }
                Some(noon::PreparedSourceStatus::Transferred) => {
                    return Err(js_message("source execution ownership was transferred"));
                }
                None => return Ok(None),
                _ => {}
            }
            if let Some(batch) = source.pending_batch() {
                let DirectSourceAuthority::Prepared(playback) = &mut self.source.authority else {
                    unreachable!()
                };
                playback
                    .reader
                    .reserve_append_capacity(batch)
                    .map_err(js_error)?;
                self.append_prepared_prefix(
                    source.take_batch().expect("borrowed batch was admitted"),
                )?;
            }
            Ok(Some(source.status()))
        }

        /// Install immutable Scene-authored navigation labels for this host.
        /// This neither changes execution time nor bypasses seek admission.
        pub fn set_section_navigation(&mut self, navigation: noon::SceneSectionNavigation) {
            self.section_navigation = navigation;
        }

        /// Build the browser canvas host from one consumed Scene and its typed execution.
        ///
        /// This constructor is intentionally Rust-only: JavaScript may supply the canvas during
        /// WASM bootstrap, but no scene/execution document or transport mirror is introduced.
        pub async fn create_from_scene_execution(
            canvas: OffscreenCanvas,
            session: SceneExecution,
        ) -> Result<Self, JsValue> {
            Self::create_from_scene_execution_with_callbacks(
                canvas,
                session,
                RustHostCallbackTable::new(),
            )
            .await
        }

        /// Build the browser canvas host from one consumed Scene execution and its Rust callables.
        ///
        /// The callable table stays in the same WASM execution context. JavaScript
        /// receives neither callback requests nor effective-property overlays.
        pub async fn create_from_scene_execution_with_callbacks(
            canvas: OffscreenCanvas,
            mut session: SceneExecution,
            mut callbacks: RustHostCallbackTable,
        ) -> Result<Self, JsValue> {
            if session.session().has_audio() && session.session().has_required_callbacks() {
                return Err(js_message(
                    "direct audio output currently requires a finite session without required callbacks",
                ));
            }
            let initial_time = session.session().frame().time;
            callbacks
                .advance_to(session.session_mut(), initial_time)
                .map_err(js_error)?;
            let camera = session.session().inspection_camera().map_err(js_error)?;
            Self::create_with_source(
                canvas,
                DirectExecutionSource::from_scene_execution(session, callbacks),
                camera.center,
                camera.height,
            )
            .await
        }

        /// Build the browser canvas host from one shared Rust continuation program.
        ///
        /// The program owns its consumed semantic scene, matching execution session,
        /// continuation state, completion, and resume gates. JavaScript receives only
        /// the normal canvas renderer and its derived RAF/timer directives.
        pub async fn create_from_live_program<C>(
            canvas: OffscreenCanvas,
            program: LiveProgram<C>,
        ) -> Result<Self, JsValue>
        where
            C: LiveContinuation + 'static,
            C::Error: std::fmt::Display,
        {
            Self::create_from_live_program_with_callbacks(
                canvas,
                program,
                RustHostCallbackTable::new(),
            )
            .await
        }

        /// Build the browser canvas host from one shared Rust continuation and
        /// its target-native callable table.
        ///
        /// Callback phases are selected and committed by the program's execution
        /// session in the same WASM context. JavaScript receives only the canvas
        /// renderer and its derived wake directives.
        pub async fn create_from_live_program_with_callbacks<C>(
            canvas: OffscreenCanvas,
            program: LiveProgram<C>,
            callbacks: RustHostCallbackTable,
        ) -> Result<Self, JsValue>
        where
            C: LiveContinuation + 'static,
            C::Error: std::fmt::Display,
        {
            let source =
                DirectExecutionSource::from_live_program_with_callbacks(program, callbacks)?;
            let camera = source.inspection_camera().map_err(js_error)?;
            Self::create_with_source(canvas, source, camera.center, camera.height).await
        }

        /// Evaluate a direct Rust/WASM execution session and publish only its runtime changes.
        pub fn evaluate(&mut self, time: f64) -> Result<bool, JsValue> {
            self.ensure_direct_source_idle()?;
            let (pending, camera) = {
                let execution = self.source.static_execution_mut().ok_or_else(|| {
                    js_message("typed execution APIs require a direct session source")
                })?;
                if execution.session().has_required_callbacks() {
                    return Err(js_message(
                        "opaque host callback sessions require monotonic realtime advancement",
                    ));
                }
                scene_execution::evaluate(execution.scene_mut(), time).map_err(js_error)?;
                let session = execution.session();
                let camera = session.inspection_camera().map_err(js_error)?;
                (session.wake_state().frame_pending(), camera)
            };
            self.pending_scene_control = None;
            self.sync_camera(camera)?;
            self.direct_wake_clock = BrowserExecutionWakeClock::default();
            self.sampled_scene_target = None;
            self.stop_audio();
            if self.source.has_audio() {
                self.direct_paused = true;
            }
            Ok(pending)
        }

        /// Apply one semantic native-reactive input without exposing the execution VM signal ID.
        pub fn set_reactive_input(
            &mut self,
            signal: SemanticNodeId,
            value: impl Into<ReactiveValue>,
        ) -> Result<bool, JsValue> {
            self.ensure_direct_source_idle()?;
            let (pending, camera) = {
                let session = self.source.session_mut().ok_or_else(|| {
                    js_message("typed execution APIs require a direct session source")
                })?;
                session
                    .set_reactive_input(signal, value)
                    .map_err(js_error)?;
                let camera = session.inspection_camera().map_err(js_error)?;
                (session.wake_state().frame_pending(), camera)
            };
            self.sync_camera(camera)?;
            Ok(pending)
        }

        /// Deliver one typed native state sample to this direct Rust/WASM session.
        ///
        /// Unlike timeline advancement, native input may accumulate while a
        /// renderer publication is pending. `ExecutionSession` unions those
        /// local changes and the next `render` consumes them once. Contextual
        /// pointer occurrences use `native_pointer_input` so state and button
        /// edges commit together without a browser-owned queue or runtime mirror.
        pub fn set_native_state_input(
            &mut self,
            source: NativeStateSource,
            value: NativeInputValue,
        ) -> Result<bool, JsValue> {
            self.apply_direct_native_input(move |direct| {
                direct.set_native_state_input(source, value)
            })
        }

        /// Deliver one typed, ordered native event to this direct Rust/WASM session.
        ///
        /// The canvas host allocates only an occurrence serial. The semantic
        /// source routing and event-counter update remain session-owned, and a
        /// rejected occurrence does not consume the serial.
        pub fn emit_native_event(&mut self, source: NativeEventSource) -> Result<bool, JsValue> {
            self.apply_direct_native_input(move |direct| direct.emit_native_event(source))
        }

        fn apply_direct_native_input(
            &mut self,
            apply: impl FnOnce(&mut DirectExecutionSource) -> Result<(), JsValue>,
        ) -> Result<bool, JsValue> {
            apply(&mut self.source)?;
            self.finish_direct_native_input()
        }

        fn finish_direct_native_input(&mut self) -> Result<bool, JsValue> {
            let pending = self.source.frame_pending();
            let camera = self.source.inspection_camera().map_err(js_error)?;
            self.sync_camera(camera)?;
            Ok(pending
                || self.selection_pending()
                || self
                    .pointer_presentation
                    .needs_refresh(self.source.pointer_target()))
        }

        fn selection_pending(&self) -> bool {
            self.source.pointer_selection_presentation() != self.last_selection_presentation
        }

        fn dispatch_scene_control(
            &mut self,
            control: PlaybackControl,
            publication: NativePointerInputPublication,
        ) -> Result<(), JsValue> {
            self.ensure_direct_transport_profile()?;
            self.pending_scene_control = None;
            let wall_time = web_sys::window()
                .and_then(|window| window.performance())
                .ok_or_else(|| {
                    js_message("scene playback controls require a Window performance clock")
                })?
                .now();
            match control {
                PlaybackControl::TogglePlayback => {
                    if self.is_direct_playing() {
                        self.pause_direct(wall_time)?;
                    } else if self.source.has_audio() && !self.audio_enabled() {
                        // Start resume synchronously while the release still has
                        // browser user activation. Never retain a mutable borrow
                        // across the asynchronous device operation.
                        let unlock = self.enable_audio()?;
                        self.pending_scene_control = Some(PendingSceneControl {
                            sequence: publication.input().sequence(),
                            publication: publication.publication(),
                            unlock,
                        });
                    } else {
                        self.resume_scene_playback()?;
                    }
                }
                PlaybackControl::Restart => {
                    self.seek(0.0)?;
                }
                PlaybackControl::PreviousSection => {
                    self.seek_section(true, wall_time)?;
                }
                PlaybackControl::NextSection => {
                    self.seek_section(false, wall_time)?;
                }
                PlaybackControl::ToggleAudioMuted => self.set_audio_muted(!self.audio_muted())?,
            }
            Ok(())
        }

        fn resume_scene_playback(&mut self) -> Result<(), JsValue> {
            if self
                .finite_transport_end
                .is_some_and(|end| self.time() >= end)
            {
                self.seek(0.0)?;
            }
            self.resume_direct()
        }

        fn ensure_direct_source_idle(&self) -> Result<(), JsValue> {
            if self.source.frame_pending() {
                return Err(js_message(
                    "direct execution host must present pending runtime changes before advancing again",
                ));
            }
            Ok(())
        }

        fn ensure_direct_transport_profile(&self) -> Result<(), JsValue> {
            if !matches!(self.source.authority, DirectSourceAuthority::Session { .. }) {
                return Err(js_message(
                    "direct transport controls currently require a pre-authored execution session",
                ));
            }
            if self.source.authored_session()?.has_required_callbacks() {
                return Err(js_message(
                    "direct transport controls currently require a session without required callbacks",
                ));
            }
            Ok(())
        }

        fn ensure_audio_profile(&self) -> Result<(), JsValue> {
            self.ensure_direct_transport_profile()?;
            if self.source.authored_session()?.replay_scope_active() {
                return Err(js_message(
                    "direct audio output does not yet support retained source history",
                ));
            }
            Ok(())
        }

        fn stop_audio(&mut self) {
            if let Some(output) = &mut self.audio_output {
                output.stop();
            }
        }

        fn release_audio(&mut self) -> Result<(), JsValue> {
            if web_sys::window()
                .and_then(|window| window.document())
                .is_some_and(|document| document.hidden())
            {
                self.stop_audio();
                return Ok(());
            }
            if let Some(output) = &mut self.audio_output {
                if let Err(error) = output.release() {
                    self.pause_audio_for_host_failure();
                    return Err(error);
                }
            }
            Ok(())
        }

        fn pause_audio_for_host_failure(&mut self) {
            self.pending_scene_control = None;
            if self.source.has_audio() || self.source.has_playback_controls() {
                self.stop_audio();
                self.direct_paused = true;
                self.direct_wake_clock = BrowserExecutionWakeClock::default();
                self.sampled_scene_target = None;
            }
        }

        fn bound_transport_target(&self, target: f64) -> f64 {
            self.finite_transport_end
                .map_or(target, |end| target.min(end))
        }

        fn require_ready_audio_device(&mut self) -> Result<(), JsValue> {
            if !self.direct_paused
                && self.source.has_audio()
                && !self
                    .audio_output
                    .as_ref()
                    .is_some_and(WebAudioOutput::is_ready)
            {
                self.stop_audio();
                self.direct_paused = true;
                self.direct_wake_clock = BrowserExecutionWakeClock::default();
                self.sampled_scene_target = None;
                return Err(js_message(
                    "audio device is suspended; enable audio again before resuming playback",
                ));
            }
            Ok(())
        }

        fn start_audio_at_anchor(&mut self, plan: BrowserExecutionWakePlan) -> Result<(), JsValue> {
            if self.direct_paused || !self.source.has_audio() {
                return Ok(());
            }
            if matches!(plan.cadence(), BrowserExecutionCadence::Idle) {
                self.stop_audio();
                self.direct_paused = true;
                self.direct_wake_clock = BrowserExecutionWakeClock::default();
                self.sampled_scene_target = None;
                return Ok(());
            }
            let output = self
                .audio_output
                .as_mut()
                .ok_or_else(|| js_message("enable audio before starting direct audio playback"))?;
            if !output.is_scheduled() {
                if let Err(error) = output.start(self.source.authored_session()?) {
                    self.stop_audio();
                    self.direct_paused = true;
                    self.direct_wake_clock = BrowserExecutionWakeClock::default();
                    self.sampled_scene_target = None;
                    return Err(error);
                }
            }
            Ok(())
        }

        fn direct_wake_observation(&self) -> (BrowserExecutionWakePlan, f64) {
            let direct = &self.source;
            let plan = if self.direct_paused {
                direct.paused_wake_plan()
            } else {
                direct.wake_plan()
            };
            (plan, direct.frame().time)
        }

        fn direct_scene_time_at(&self, wall_time_ms: f64) -> Result<f64, JsValue> {
            self.direct_wake_clock
                .scene_time_at(wall_time_ms)
                .ok_or_else(|| js_message("direct execution wake clock has no active time anchor"))
        }

        async fn create_with_source(
            canvas: OffscreenCanvas,
            source: DirectExecutionSource,
            camera_center: Vec2,
            camera_height: f32,
        ) -> Result<Self, JsValue> {
            let has_audio = source.has_audio();
            let has_controls = source.has_playback_controls();
            if (has_audio || has_controls)
                && (!matches!(source.authority, DirectSourceAuthority::Session { .. })
                    || source.authored_session()?.has_required_callbacks()
                    || source.authored_session()?.replay_scope_active())
            {
                return Err(js_message(
                    "direct audio and scene controls require a finite pre-authored session without callbacks or retained source history",
                ));
            }
            let finite_transport_end = if has_audio || has_controls {
                if source.frame().time < 0.0 {
                    return Err(js_message(
                        "direct controlled playback requires a nonnegative initial scene time",
                    ));
                }
                Some(source.authored_session()?.finite_timeline_end_time().ok_or_else(|| {
                    js_message("direct audio and scene controls require a finite immutable execution timeline")
                })?)
            } else {
                None
            };
            let width = canvas.width().max(1);
            let height = canvas.height().max(1);
            let InitializedGpu {
                instance,
                surface,
                device,
                queue,
                backend,
                config,
                view_output,
                timestamp_query_supported,
            } = initialize_gpu(&canvas, width, height).await?;
            let gpu_generation = 1;
            let gpu_diagnostics = GpuDiagnosticMailbox::default();
            install_wgpu_error_handler(&device, gpu_generation, backend, gpu_diagnostics.clone());
            let renderer = GpuRenderer::new(&device, &queue, config.format);
            let direct_text_gpu = renderer.create_retained_text_state(&device, &queue);
            let webgl_context_lifecycle =
                crate::webgl_context_lifecycle::WebGlContextLifecycle::install(&canvas, backend)?;

            let mut result = Self {
                instance,
                surface,
                device,
                queue,
                backend,
                canvas,
                config,
                drawable: true,
                source,
                direct_wake_clock: BrowserExecutionWakeClock::default(),
                section_navigation: noon::SceneSectionNavigation::default(),
                direct_paused: has_audio || has_controls,
                finite_transport_end,
                audio_controls: ViewerAudioControls::default(),
                audio_output: None,
                pending_scene_control: None,
                sampled_scene_target: None,
                direct_preparer: RetainedFramePreparer::new(),
                renderer,
                effect_program_task: EffectProgramTask::default(),
                prepared_effect_modules: None,
                view_output,
                working_profile: noon_core::ViewColorProfile::Compatibility,
                direct_text_gpu,
                timestamp_query_supported,
                timestamp_profiler: None,
                camera_center,
                camera_height,
                clear_color: MANIM_DEFAULT_CLEAR_COLOR,
                last_draw_calls: 0,
                last_text_draw_calls: 0,
                last_instances_drawn: 0,
                last_bytes_uploaded: 0,
                last_geometry_cache_misses: 0,
                gpu_generation,
                gpu_diagnostics,
                webgl_context_lifecycle,
                surface_frame_pending: false,
                pointer_presentation: DirectPointerPresentation::default(),
                selection_overlay: OverlayGpuState::default(),
                last_selection_presentation: None,
            };
            result.update_camera()?;
            {
                let publication = result.source.resource_publication();
                let work = result
                    .renderer
                    .prepare_effect_programs(&result.device, &publication)
                    .await
                    .map_err(js_error)?;
                result.effect_program_task.record(work);
            }
            Ok(result)
        }

        // A cold module is one owned device job. Dirty source state stays pending
        // while compilation awaits; input and time still use the existing source.
        // If that publication advances, reuse successful immutable modules while
        // replanning its current delta instead of installing stale row bindings.
        fn prepare_direct_effect_programs(&mut self) -> Result<bool, JsValue> {
            if let Some(programs) = self.source.pending_effect_programs() {
                let Some(prepared) = self
                    .effect_program_task
                    .poll_modules(&mut self.renderer, &self.device, programs)
                    .map_err(js_error)?
                else {
                    return Ok(false);
                };
                self.source.publish_prepared_effects()?;
                self.prepared_effect_modules = Some(prepared);
            }
            let insets = !self.source.inset_2d_views()?.is_empty();
            let publication = self.source.resource_publication();
            if prepare_working_profile(
                &self.device,
                &self.queue,
                &self.config,
                self.pointer_presentation.viewport().unwrap_or(Vec2::new(
                    self.config.width as f32,
                    self.config.height as f32,
                )),
                &publication,
                insets,
                &mut self.view_output,
                &mut self.working_profile,
                &mut self.renderer,
                &mut self.direct_text_gpu,
                &mut self.direct_preparer,
            )? {
                self.effect_program_task.cancel();
            }
            if !self.effect_program_task.is_pending()
                && self
                    .renderer
                    .effect_programs_current(&self.device, self.source.publication_context())
            {
                return Ok(true);
            }
            let ready = self
                .effect_program_task
                .poll(&mut self.renderer, &self.device, &publication)
                .map_err(js_error)?;
            if ready {
                self.prepared_effect_modules = None;
            }
            Ok(ready)
        }

        /// Keep one exact endpoint in the production retained GPU renderer
        /// before resuming authoring, without a physical present/pointer receipt.
        /// This is invoked only after the browser surface has been acquired.
        fn retain_direct_endpoint(
            &mut self,
            expected: noon_core::PublicationContext,
        ) -> Result<(usize, usize), JsValue> {
            let camera = self.renderer.camera();
            let metrics = TextDeviceMetrics::new(Vec2::new(
                self.config.width as f32 / camera.world_size.x,
                self.config.height as f32 / camera.world_size.y,
            ))
            .and_then(|metrics| {
                metrics.with_world_origin_pixels(Vec2::new(
                    self.config.width as f32 * 0.5 - camera.center.x * metrics.pixels_per_world.x,
                    self.config.height as f32 * 0.5 + camera.center.y * metrics.pixels_per_world.y,
                ))
            })
            .map_err(js_error)?;
            let half_extent = camera.world_size * 0.5;
            let direct = &mut self.source;
            let inset_views = direct.inset_2d_views()?;
            let mut view_bounds = vec![Rect::new(
                camera.center - half_extent,
                camera.center + half_extent,
            )];
            view_bounds.extend(
                inset_views
                    .iter()
                    .copied()
                    .filter_map(noon_core::Inset2DViewState::camera_bounds),
            );
            let visibility = direct.query_viewports(&view_bounds);
            let publication = direct.take_renderer_publication();
            if publication.context() != expected {
                return Err(js_message(
                    "intermediate direct endpoint changed during retained preparation",
                ));
            }
            self.direct_preparer
                .set_inset_views_active(!inset_views.is_empty());
            self.renderer
                .set_inset_2d_views(
                    &self.device,
                    &self.queue,
                    &mut self.direct_text_gpu,
                    &inset_views,
                )
                .map_err(js_error)?;
            let spatial_upload = self
                .renderer
                .prepare_spatial(&self.device, &self.queue, &publication)
                .map_err(js_error)?;
            let derived = self
                .direct_preparer
                .prepare_transient_presentations_visible(&publication, visibility.object_indices())
                .map_err(js_error)?;
            // Retain glow source dirtiness across endpoint publications just as
            // the native host does. Capture/filter work remains deferred until
            // the final presented frame, after all endpoint drains have settled.
            let glow_visible = self
                .renderer
                .effect_source_visibility(&publication, visibility.object_indices())
                .map_err(js_error)?;
            let prepared = self
                .direct_preparer
                .prepare_planned_publication_visible(
                    &self.device,
                    &publication,
                    glow_visible,
                    metrics,
                )
                .map_err(js_error)?;
            let upload = self.renderer.upload_retained(
                &self.device,
                &self.queue,
                &prepared,
                &mut self.direct_text_gpu,
            );
            let derived_bytes = if !derived.slots.is_empty() {
                self.renderer
                    .upload_derived(&self.device, &self.queue, &derived)
                    .bytes_uploaded
            } else {
                0
            };
            let misses = prepared.geometry_stats().geometry_cache_misses;
            let bytes = upload
                .bytes_uploaded()
                .saturating_add(spatial_upload.bytes_uploaded())
                .saturating_add(derived_bytes);
            Ok((bytes, misses))
        }

        fn render_direct(
            &mut self,
            surface_texture: wgpu::SurfaceTexture,
            reconfigure_after_present: bool,
        ) -> Result<bool, JsValue> {
            // Retain every required GPU publication, but coalesce obsolete
            // physical images. Bounded work retains leftover elapsed-time debt.
            let mut retained_bytes = 0_usize;
            let mut retained_misses = 0_usize;
            if let Some(target) = self.sampled_scene_target {
                const MAX_RETAINED_ENDPOINTS: usize = 64;
                for _ in 0..MAX_RETAINED_ENDPOINTS {
                    let Some(expected) = self.source.pending_endpoint() else {
                        break;
                    };
                    if !self.prepare_direct_effect_programs()? {
                        return Ok(false);
                    }
                    let (bytes, misses) = self.retain_direct_endpoint(expected)?;
                    retained_bytes = retained_bytes.saturating_add(bytes);
                    retained_misses = retained_misses.saturating_add(misses);
                    self.source.admit_rendered_publication(expected)?;
                    // An endpoint exactly at this browser wake is already
                    // settled. Re-driving a freshly resumed segment at that
                    // identical timestamp replays live callbacks (e.g. the
                    // sparse value-tracker updater at t=1.25) and can silently
                    // consume a required zero-duration continuation barrier.
                    // Only late frames have outstanding authored-time debt.
                    if self.source.source_active() && self.source.frame().time < target {
                        self.source.drive_to(target)?;
                    }
                    let camera = self.source.inspection_camera().map_err(js_error)?;
                    self.sync_camera(camera)?;
                }
            }
            if !self.prepare_direct_effect_programs()? {
                return Ok(false);
            }
            let metrics = {
                let camera = self.renderer.camera();
                TextDeviceMetrics::new(Vec2::new(
                    self.config.width as f32 / camera.world_size.x,
                    self.config.height as f32 / camera.world_size.y,
                ))
                .and_then(|metrics| {
                    metrics.with_world_origin_pixels(Vec2::new(
                        self.config.width as f32 * 0.5
                            - camera.center.x * metrics.pixels_per_world.x,
                        self.config.height as f32 * 0.5
                            + camera.center.y * metrics.pixels_per_world.y,
                    ))
                })
                .map_err(js_error)?
            };
            let camera = self.renderer.camera();
            let pointer_frame = self.source.capture_pointer_presentation(
                &self.pointer_presentation,
                Camera2DState {
                    center: camera.center,
                    height: camera.world_size.y,
                },
            )?;
            let half_extent = camera.world_size * 0.5;
            let presentation = self.source.pointer_selection_presentation();
            let overlay = presentation
                .as_ref()
                .map(|value| AnalyticOverlay::new(&value.geometry, value.transform, value.color))
                .transpose()
                .map_err(js_error)?;
            let overlay_upload = self
                .selection_overlay
                .update(&self.device, &self.queue, overlay);
            let publication_context;
            let draw = {
                let direct = &mut self.source;
                let inset_views = direct.inset_2d_views()?;
                let mut view_bounds = vec![Rect::new(
                    camera.center - half_extent,
                    camera.center + half_extent,
                )];
                view_bounds.extend(
                    inset_views
                        .iter()
                        .copied()
                        .filter_map(noon_core::Inset2DViewState::camera_bounds),
                );
                let visibility = direct.query_viewports(&view_bounds);
                let publication = direct.take_renderer_publication();
                publication_context = publication.context();
                self.direct_preparer
                    .set_inset_views_active(!inset_views.is_empty());
                self.renderer
                    .set_inset_2d_views(
                        &self.device,
                        &self.queue,
                        &mut self.direct_text_gpu,
                        &inset_views,
                    )
                    .map_err(js_error)?;
                let spatial_upload = self
                    .renderer
                    .prepare_spatial(&self.device, &self.queue, &publication)
                    .map_err(js_error)?;
                let derived = self
                    .direct_preparer
                    .prepare_transient_presentations_visible(
                        &publication,
                        visibility.object_indices(),
                    )
                    .map_err(js_error)?;
                let glow_visible = self
                    .renderer
                    .effect_source_visibility(&publication, visibility.object_indices())
                    .map_err(js_error)?;
                let prepared = self
                    .direct_preparer
                    .prepare_planned_publication_visible(
                        &self.device,
                        &publication,
                        glow_visible,
                        metrics,
                    )
                    .map_err(js_error)?;
                let upload = self.renderer.upload_retained(
                    &self.device,
                    &self.queue,
                    &prepared,
                    &mut self.direct_text_gpu,
                );
                let derived_upload = (!derived.slots.is_empty()).then(|| {
                    self.renderer
                        .upload_derived(&self.device, &self.queue, &derived)
                });
                self.last_geometry_cache_misses =
                    retained_misses.saturating_add(prepared.geometry_stats().geometry_cache_misses);
                self.last_bytes_uploaded = retained_bytes
                    .saturating_add(upload.bytes_uploaded())
                    .saturating_add(spatial_upload.bytes_uploaded())
                    .saturating_add(derived_upload.map_or(0, |stats| stats.bytes_uploaded))
                    .saturating_add(overlay_upload.bytes_uploaded);

                let view = surface_texture
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default());
                let clear = noon_render_wgpu::authored_clear_color(
                    self.clear_color,
                    publication.color_profile(),
                );
                let no_overlay = OverlayGpuState::default();
                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("Noon direct execution render frame"),
                        });
                let glow_work = self
                    .renderer
                    .prepare_retained_effects(
                        &self.device,
                        &self.queue,
                        &mut encoder,
                        &prepared,
                        &self.direct_text_gpu,
                        &publication,
                        clear,
                        noon_render_wgpu::DEFAULT_EFFECT_TEXTURE_BUDGET,
                    )
                    .map_err(js_error)?;
                self.last_bytes_uploaded = self
                    .last_bytes_uploaded
                    .saturating_add(glow_work.bytes_uploaded);
                let timestamp_slot = self
                    .timestamp_profiler
                    .as_mut()
                    .and_then(GpuTimestampProfiler::reserve_slot);
                let profiler = self.timestamp_profiler.as_ref();
                let query_set =
                    timestamp_slot.map(|slot| profiler.expect("reserved profiler").query_set(slot));
                let strength = publication.playback_motion_blur();
                let motion_time = (strength > 0.0).then(|| {
                    web_sys::window()
                        .and_then(|window| window.performance())
                        .map_or_else(js_sys::Date::now, |clock| clock.now())
                });
                self.renderer.prepare_playback_motion_blur(
                    &self.device,
                    &self.queue,
                    motion_time,
                    publication.frame().time,
                    strength,
                );
                let draw = self
                    .renderer
                    .encode_retained_with_transient_presentations_and_overlay(
                        &mut encoder,
                        self.view_output.scene_view(&view),
                        InteractiveRetainedFrame {
                            prepared: &prepared,
                            text: &self.direct_text_gpu,
                            transient: Some(&derived),
                            overlay: if self.view_output.is_hdr() {
                                &no_overlay
                            } else {
                                &self.selection_overlay
                            },
                        },
                        clear,
                        query_set,
                    )
                    .map_err(js_error)
                    .and_then(|draw| {
                        let work = self
                            .view_output
                            .resolve(
                                &self.device,
                                &self.queue,
                                &mut encoder,
                                &mut self.renderer,
                                &publication,
                                f64::from(camera.world_size.y),
                                &self.selection_overlay,
                                &surface_texture.texture,
                            )
                            .map_err(js_error)?;
                        self.last_bytes_uploaded =
                            self.last_bytes_uploaded.saturating_add(work.bytes_uploaded);
                        Ok(draw)
                    });
                let draw = match draw {
                    Ok(draw) => draw,
                    Err(error) => {
                        self.renderer.invalidate_effect_captures();
                        self.view_output.invalidate();
                        if let Some(slot) = timestamp_slot {
                            profiler.expect("reserved profiler").cancel_slot(slot);
                        }
                        return Err(error);
                    }
                };
                if let Some(slot) = timestamp_slot {
                    profiler
                        .expect("reserved profiler")
                        .resolve(&mut encoder, slot);
                }
                self.queue.submit(Some(encoder.finish()));
                if let Some(slot) = timestamp_slot {
                    profiler.expect("reserved profiler").map_after_submit(slot);
                }
                draw
            };
            self.queue.present(surface_texture);
            if let Some(frame) = pointer_frame.as_ref() {
                self.source
                    .pointer_target()
                    .validate_pointer_frame(
                        frame,
                        frame.view(),
                        browser_pointer_input::PointerFrameValidation::Presentation,
                    )
                    .map_err(js_error)?;
                self.source.refresh_pointer_hover(frame)?;
            }
            self.pointer_presentation.did_present(pointer_frame);
            self.surface_frame_pending = false;
            self.last_selection_presentation = presentation;
            self.last_draw_calls = draw.draw_calls();
            self.last_text_draw_calls = draw.text.draw_calls;
            self.last_instances_drawn = draw.instances_drawn();
            if reconfigure_after_present {
                self.invalidate_pointer_surface()?;
                self.surface_frame_pending = true;
                self.surface.configure(&self.device, &self.config);
            }
            // A valid renderer receipt may release a continuation, but the
            // original source epoch remains active until genuine completion.
            self.source
                .admit_rendered_publication(publication_context)?;
            self.sampled_scene_target = None;
            Ok(true)
        }

        /// A surface transition ends a held gesture even when no DOM event is
        /// delivered before the replacement frame. Keep the physical source so
        /// its real release remains harmless instead of faulting the collector.
        fn invalidate_pointer_surface(&mut self) -> Result<(), JsValue> {
            self.pending_scene_control = None;
            self.pointer_presentation.invalidate();
            self.apply_direct_native_input(|source| source.cancel_browser_pointer(false))?;
            Ok(())
        }

        fn sync_camera(&mut self, camera: Camera2DState) -> Result<(), JsValue> {
            if camera.center == self.camera_center && camera.height == self.camera_height {
                return Ok(());
            }
            self.camera_center = camera.center;
            self.camera_height = camera.height;
            self.update_camera()
        }

        fn update_camera(&mut self) -> Result<(), JsValue> {
            self.pointer_presentation.invalidate();
            if !self.drawable {
                return Ok(());
            }
            let logical = self.pointer_presentation.viewport().unwrap_or(Vec2::new(
                self.config.width as f32,
                self.config.height as f32,
            ));
            let aspect = logical.x / logical.y;
            let camera = Camera2D::new(
                self.camera_center,
                Vec2::new(self.camera_height * aspect, self.camera_height),
            )
            .map_err(js_error)?;
            self.renderer
                .set_viewport_with_logical_size(
                    &self.device,
                    &self.queue,
                    self.config.width,
                    self.config.height,
                    logical,
                )
                .map_err(js_error)?;
            self.renderer.set_camera(&self.queue, camera);
            // Surface/camera invalidation is platform state, not a semantic revision.
            self.surface_frame_pending = true;
            Ok(())
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_working_profile(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        config: &wgpu::SurfaceConfiguration,
        logical: Vec2,
        publication: &RendererPublication<'_>,
        insets: bool,
        output: &mut AuthoredViewOutput,
        working_profile: &mut noon_core::ViewColorProfile,
        renderer: &mut GpuRenderer,
        text: &mut RetainedTextGpuState,
        preparer: &mut RetainedFramePreparer,
    ) -> Result<bool, JsValue> {
        let profile = output
            .prepare(device, publication, insets, [config.width, config.height])
            .map_err(js_error)?;
        let changed = profile != *working_profile;
        if changed {
            let camera = renderer.camera();
            let format = if profile == noon_core::ViewColorProfile::LinearHdr {
                wgpu::TextureFormat::Rgba16Float
            } else {
                config.format
            };
            let mut replacement = GpuRenderer::new(device, queue, format);
            replacement.copy_effect_program_cache_from(device, renderer);
            replacement
                .set_viewport_with_logical_size(device, queue, config.width, config.height, logical)
                .map_err(js_error)?;
            replacement.set_camera(queue, camera);
            *text = replacement.create_retained_text_state(device, queue);
            *renderer = replacement;
            *preparer = RetainedFramePreparer::new();
            *working_profile = profile;
        }
        Ok(changed)
    }

    async fn initialize_gpu(
        canvas: &OffscreenCanvas,
        width: u32,
        height: u32,
    ) -> Result<InitializedGpu, JsValue> {
        let webgpu_error = if wgpu::util::is_browser_webgpu_supported().await {
            match initialize_webgpu(canvas, width, height).await {
                Ok(initialized) => return Ok(initialized),
                Err(error) => Some(error),
            }
        } else {
            None
        };

        initialize_webgl(canvas, width, height)
            .await
            .map_err(|webgl_error| {
                if let Some(webgpu_error) = webgpu_error {
                    js_message(&format!(
                        "WebGPU initialization failed: {webgpu_error}; WebGL2 fallback failed: {webgl_error}"
                    ))
                } else {
                    js_message(&format!("WebGL2 initialization failed: {webgl_error}"))
                }
            })
    }

    async fn initialize_webgpu(
        canvas: &OffscreenCanvas,
        width: u32,
        height: u32,
    ) -> Result<InitializedGpu, String> {
        let instance = create_instance(wgpu::Backends::BROWSER_WEBGPU);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|error| error.to_string())?;
        let backend = adapter.get_info().backend;
        let (device, queue, timestamp_query_supported) = request_device(&adapter, backend).await?;

        // Do not claim a canvas context until WebGPU has a usable device. Once a
        // canvas is bound to WebGPU, browsers cannot reliably create WebGL2 from
        // that same canvas for fallback.
        let surface = create_surface(&instance, canvas).map_err(js_value_message)?;
        let config = default_surface_config(&surface, &adapter, width, height)?;
        surface.configure(&device, &config);
        let view_output = AuthoredViewOutput::new(
            &adapter,
            &device,
            config.format,
            if backend == wgpu::Backend::Gl {
                noon_render_wgpu::OutputTransfer::SrgbStore
            } else {
                noon_render_wgpu::OutputTransfer::Direct
            },
        );
        Ok(InitializedGpu {
            instance,
            surface,
            device,
            queue,
            backend,
            config,
            view_output,
            timestamp_query_supported,
        })
    }

    async fn initialize_webgl(
        canvas: &OffscreenCanvas,
        width: u32,
        height: u32,
    ) -> Result<InitializedGpu, String> {
        prepare_main_thread_webgl_context(canvas).map_err(js_value_message)?;
        let instance = create_instance(wgpu::Backends::GL);
        let surface = create_surface(&instance, canvas).map_err(js_value_message)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: Some(&surface),
                apply_limit_buckets: false,
            })
            .await
            .map_err(|error| error.to_string())?;
        let backend = adapter.get_info().backend;
        let (device, queue, timestamp_query_supported) = request_device(&adapter, backend).await?;
        let config = default_surface_config(&surface, &adapter, width, height)?;
        surface.configure(&device, &config);
        let view_output = AuthoredViewOutput::new(
            &adapter,
            &device,
            config.format,
            if backend == wgpu::Backend::Gl {
                noon_render_wgpu::OutputTransfer::SrgbStore
            } else {
                noon_render_wgpu::OutputTransfer::Direct
            },
        );
        Ok(InitializedGpu {
            instance,
            surface,
            device,
            queue,
            backend,
            config,
            view_output,
            timestamp_query_supported,
        })
    }

    fn create_instance(backends: wgpu::Backends) -> wgpu::Instance {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backends;
        descriptor.display = Some(Box::new(WebDisplaySource));
        wgpu::Instance::new(descriptor)
    }

    async fn request_device(
        adapter: &wgpu::Adapter,
        backend: wgpu::Backend,
    ) -> Result<(wgpu::Device, wgpu::Queue, bool), String> {
        let required_limits = if backend == wgpu::Backend::Gl {
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits())
        } else {
            wgpu::Limits::default()
        };
        let timestamp_query_supported = backend == wgpu::Backend::BrowserWebGpu
            && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let required_features = if timestamp_query_supported {
            wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        };
        adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Noon execution render worker GPU device"),
                required_features,
                required_limits,
                ..Default::default()
            })
            .await
            .map(|(device, queue)| (device, queue, timestamp_query_supported))
            .map_err(|error| error.to_string())
    }

    fn default_surface_config(
        surface: &wgpu::Surface<'_>,
        adapter: &wgpu::Adapter,
        width: u32,
        height: u32,
    ) -> Result<wgpu::SurfaceConfiguration, String> {
        surface
            .get_default_config(adapter, width, height)
            .ok_or_else(|| "GPU adapter cannot present to this OffscreenCanvas".to_owned())
    }

    fn create_surface(
        instance: &wgpu::Instance,
        canvas: &OffscreenCanvas,
    ) -> Result<wgpu::Surface<'static>, JsValue> {
        instance
            .create_surface(wgpu::SurfaceTarget::OffscreenCanvas(canvas.clone()))
            .map_err(js_error)
    }

    fn js_value_message(value: JsValue) -> String {
        value.as_string().unwrap_or_else(|| format!("{value:?}"))
    }

    fn validate_native_name(kind: &str, value: &str) -> Result<(), JsValue> {
        if value.trim().is_empty() {
            return Err(js_message(&format!("{kind} must be a non-empty string")));
        }
        Ok(())
    }

    impl Drop for WasmExecutionCanvasRenderer {
        fn drop(&mut self) {
            // wgpu's WebGPU backend deliberately leaves GPUDevice alive on Rust
            // drop. A renderer owns its browser device, so retire it explicitly.
            if self.backend == wgpu::Backend::BrowserWebGpu {
                self.device.destroy();
            }
        }
    }

    fn js_error(error: impl std::fmt::Display) -> JsValue {
        JsValue::from_str(&error.to_string())
    }

    fn js_message(message: &str) -> JsValue {
        JsValue::from_str(message)
    }
}

#[cfg(target_arch = "wasm32")]
pub use wasm::*;

#[cfg(test)]
mod tests {
    use super::MANIM_DEFAULT_CAMERA_HEIGHT;

    #[test]
    fn default_camera_matches_manim_frame_height() {
        assert_eq!(MANIM_DEFAULT_CAMERA_HEIGHT, 8.0);
    }
}
