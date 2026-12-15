//! Direct Rust authoring and coherent live execution for Noon.
//!
//! [`BlockingScene`] also supports ordinary synchronous helper functions through
//! a platform runner. Its `play` and `wait` return only after logical completion
//! and publication admission while the host continues rendering and input.
//! The native desktop prototype is `noon_native::run_scene`; direct WASM support
//! is opt-in through the browser host's experimental `blocking-scene` feature.
//!
//! Start with [`Scene::script`] for sequential animation authoring:
//!
//! ```no_run
//! use noon::{Color, Create, LiveProgram, Scene, SceneScript, ScriptError, Vec2};
//!
//! fn lesson() -> Result<LiveProgram<SceneScript>, ScriptError> {
//!     Scene::script(|scene| async move {
//!         let circle = scene.circle(0.6)?;
//!         scene.set_fill(&circle, Color::BLUE, 1.0)?;
//!         scene.play(Create::new(&circle)).await?;
//!         scene.play(circle.animate().shift(Vec2::new(2.0, 0.0))).await?;
//!         scene.wait(0.5).await?;
//!         Ok(())
//!     })
//! }
//! ```
//!
//! Pass the returned program to a native or direct Rust/WASM host. Scene setup
//! runs through the first await during construction; subsequent source code runs
//! after each exact completion/publication boundary. [`ScriptScene`] exposes
//! short authoring operations without holding a scene borrow across an await.
//! Owned animation requests capture effective state when play starts. Tuples,
//! arrays and vectors compose simultaneous animations in one play.
//!
//! Families use the same capability before and after a boundary:
//!
//! ```no_run
//! use noon::{FamilyArrangeOptions, FamilyGridOptions, Scene};
//! # fn example() -> Result<(), noon::ScriptError> {
//! let program = Scene::script(|scene| async move {
//!     let first = scene.circle(0.4)?;
//!     let second = scene.square(0.8)?;
//!     let group = scene.family([&first, &second])?;
//!     scene.arrange_family_with_options(
//!         &group,
//!         &FamilyArrangeOptions::new(1.0, 0.0, 0.3, true),
//!     )?;
//!     scene.add(&group)?;
//!     scene.wait(0.5).await?;
//!     let third = scene.circle(0.3)?;
//!     scene.add_family_members(&group, [&third])?;
//!     scene.arrange_family_in_grid_with_options(
//!         &group,
//!         &FamilyGridOptions { columns: Some(2), ..Default::default() },
//!     )?;
//!     scene.wait(0.5).await?;
//!     Ok(())
//! })?;
//! # Ok(())
//! # }
//! ```
//!
//! Mixed groups accept [`MobjectTarget::Object`] and [`MobjectTarget::Family`].
//! Membership edits preserve handles and use one atomic publication. Layout
//! observes authored bounds during setup and effective bounds during execution.
//! [`ScriptScene::effective_layout`] and [`ScriptScene::effective_family_layout`]
//! explicitly query the current publication. Fluent animation requests support
//! individual planar objects and independent ordinary vector families in one play.
//! Animating shared members through separate requests in the same play is
//! rejected atomically. Nested or content-owning groups and effect-bearing
//! families are outside this method-target profile; see [`Animate`].
//!
//! [`ScriptScene`] also constructs images and coordinate families through the
//! shared Scene operations. With their provider features enabled, `text`, `typst`,
//! `math_typst`, and `code` construct ordinary retained content through the same
//! capability. [`BlockingScene`] exposes those short operations as well, so a
//! synchronous helper can construct a title or equation after a completed play
//! without borrowing raw scene storage. Constructors leave content detached;
//! use `add` (or a supported introducer animation) to display it.
//!
//! [`Scene`] and [`Mobject`] also support explicit authoring. Scene-owned operations such as
//! geometry/family creation, membership, paint edits, translation and linear/grid arrangement use
//! the same route before and after execution bootstrap. [`ScriptScene`] delegates
//! its persistent edits to these Scene-owned operations. Raw handle edits remain authored
//! operations; they do not publish to an already running execution.
//!
//! [`Scene::into_execution`] keeps authoring and execution together. Borrow
//! [`SceneExecution::live`] or [`ContinuationScene::live`] for segment control.
//! Scene scripts manage segments and callback phases internally. Hosts that
//! configure a runtime before installation use [`integration::scene_execution`].
//!
//! # Public surface
//!
//! - The crate root and [`prelude`] contain explicit authoring values, handles,
//!   live operations, logical completion, and their errors.
//! - [`integration`] contains raw arena access types, host/callback plumbing and
//!   renderer observations. Host-managed runtimes use
//!   [`integration::scene_execution::ExecutionSession`].
//! - `diagnostics` (feature gated) provides explicit debug/export observations.
//!
//! Use [`Scene::authored`] for base state and [`Scene::effective`] for the current
//! published value; a cold scene has no effective observation. Script awaits use
//! the shared logical completion contract automatically. Explicit integrations
//! complete their segments with [`LiveSession::complete_segment`]. Completion is
//! not a GPU-retirement fence. See the `shared_authoring` example.
//!
//! A glob import cannot accidentally expose raw semantic storage or frame plumbing:
//!
//! ```compile_fail,E0433
//! use noon::*;
//! let _ = SemanticStore::new();
//! ```
//!
//! ```compile_fail,E0432
//! use noon::FrameState;
//! ```
//!
//! ```compile_fail,E0603
//! use noon::ExecutionSession;
//! ```
//!
//! Implementation modules are not an alternative public facade:
//!
//! ```compile_fail,E0603
//! use noon::semantic_mobject::Mobject;
//! ```
//!
//! Raw mutable storage requires the explicitly named integration accessors:
//!
//! ```compile_fail,E0599
//! let _ = noon::Scene::new().store();
//! ```
//!
//! ```compile_fail,E0599
//! fn raw(object: &noon::Mobject) { let _ = object.store(); }
//! ```
//!
//! ```compile_fail,E0599
//! fn raw(family: &noon::MobjectFamily) { let _ = family.store(); }
//! ```

#![forbid(unsafe_code)]

mod angle_authoring;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod animated_number_line_example;
mod animation_authoring;
mod animation_request;
mod arc_authoring;
pub use angle_authoring::ManimAngleOptions;
pub mod angle_example;
mod arrow_authoring;
mod arrow_endpoints;
mod arrow_queries;
mod arrow_scale;
mod authoring_error;
mod binding_error;
mod binding_options;
mod boolean_authoring;
mod brace_authoring;
mod camera_authoring;
mod camera_motion_authoring;
mod camera_profile_authoring;
mod click_action;
mod compact_value_authoring;
mod composite_entry;
mod coordinate_authoring;
/// Paired plotting scene shared by native and direct WASM qualification.
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod coordinate_plotting_example;
mod cyclic_replace;
mod dashed_line_authoring;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
mod dimension_fit;
mod effect_authoring;
mod effective_capture;
pub mod number_line_example;

/// Checked appearance definitions using shared semantic identity and ordinary
/// animation channels. Source roles and host capabilities have explicit admission.
pub mod effects {
    pub use crate::effect_authoring::{geometry_clip, EffectHandle, EffectSelector};
    pub use noon_core::{
        BackdropBlur, Bloom, Blur, DissolveDirection, DissolveStyle, EffectDefinition,
        EffectOffset, EffectParameterError, EffectRadius, EffectUpdate, Glow, GlowSource,
        NoiseDissolve, NoiseDissolveError, Pixelate, Pixels, ShaderCoordinates, ShaderDependencies,
        ShaderEffect, ShaderParameterDefinition, ShaderParameterKey, ShaderParameterType,
        ShaderProfile, ShaderProgramError, ShaderSchema, ShaderUnit, ShaderValue, Shadow,
        WgslEffectProgram,
    };
}
mod drawing;
mod elbow_authoring;
pub mod example_scenes;
mod execution_segment;
mod execution_session;
pub use execution_session::{AuthoringPreviewError, AuthoringPreviewStatus};
mod family_affine;
mod family_arrangement;
mod family_authoring;
mod family_callback_layout;
mod family_callback_paint;
mod family_callback_translation;
mod family_copy;
mod family_gradient;
mod family_grid;
mod family_layout;
#[cfg(test)]
mod family_layout_migration_tests;
mod family_points;
mod family_queries;
pub use family_queries::{FamilyIterator, FamilyMemberView};
mod family_slicing;
pub use family_slicing::FamilySlicePlan;
mod family_style;
#[cfg(test)]
mod family_transform_renderer_publication_tests;
mod focus_on_authoring;
mod geometry_authoring;
mod graph_authoring;
mod integer_index;
mod polygon_authoring;
pub mod polygon_example;
mod spatial_authoring;
mod spatial_composition;
pub mod triangle_example;
mod world_affine;
pub use graph_authoring::{
    ConnectionKind, ConnectionStyle, DiGraph, Graph, GraphAuthoringError, GraphEdgeMobject,
    GraphEndpoint, GraphLayout, GraphLayoutOptions, GraphMutationResult, GraphOptions,
    DEFAULT_GRAPH_EDGE_STROKE_WIDTH, DEFAULT_GRAPH_VERTEX_RADIUS,
    DEFAULT_GRAPH_VERTEX_STROKE_WIDTH,
};
pub use spatial_composition::SpatialCompositionError;
mod implicit_plotting;
pub use implicit_plotting::ImplicitPlotOptions;
#[cfg(feature = "code")]
mod code_display;
mod host_callbacks;
mod image_authoring;
#[cfg(feature = "image-decode")]
mod image_decode;
#[cfg(all(feature = "video-decode", not(target_arch = "wasm32")))]
mod video_decode;
#[cfg(all(feature = "video-decode", not(target_arch = "wasm32")))]
pub use video_decode::{NativeVideoAsset, NativeVideoCache, NativeVideoFrames};
mod inspection_view;
pub mod integration;
#[cfg(feature = "latex")]
mod latex_authoring;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod live_coordinate_plotting_example;
mod live_program;
mod live_session;
mod matrix_authoring;
#[cfg(feature = "latex")]
mod matrix_display;
mod narration;
mod native_signal_authoring;
#[cfg(feature = "latex")]
mod numeric_authoring;
mod path_alignment;
mod path_editing;
mod path_queries;
mod path_smoothing;
mod plot_authoring;
pub mod plot_presentation;
mod point_matching;
mod point_promotion;
pub use point_promotion::{PointAlignment, PointAlignmentSide};
mod rig_2d;
mod rotation_authoring;
mod rounded_rectangle_authoring;
mod sample_space;
mod scalar_authoring;
mod scene;
mod scene_edit;
#[cfg(feature = "authoring-files")]
mod scene_file;
pub use scene_edit::{MobjectEditingState, PlanarAnimation, SceneEditError, SceneEditReceipt};
#[cfg(feature = "authoring-files")]
pub use scene_file::SceneFileError;
mod scene_membership;
mod scene_ordering;
mod scene_script;
mod sector_authoring;
mod semantic_mobject;
mod source_reconciliation;
mod state_replacement;
mod svg_authoring;
mod svg_default_style;
pub mod synchronized_plot_presentation;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod synchronized_plotting_example;
#[cfg(any(feature = "native-text", feature = "latex"))]
mod table_display;
mod tangent_line_authoring;
#[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
mod text_authoring;
#[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
mod text_part_authoring;
#[cfg(all(feature = "native-text", feature = "bundled-fonts"))]
pub mod time_series_plotting_example;
#[cfg(feature = "latex")]
mod variable_authoring;
mod vector_field_authoring;
mod vector_field_options;
mod vector_space_authoring;
mod z_index;
mod zoomed_scene;

pub use animation_authoring::DeclaredAnimation;
pub use animation_request::{
    parallel, Animate, AnimationRequest, Create, FadeOut, IntoAnimationRequest,
};
pub use arc_authoring::ArcAuthoringError;
pub use arrow_authoring::{
    ManimArrow, ManimArrowOptions, DEFAULT_ARROW_STROKE_WIDTH, DEFAULT_ARROW_STROKE_WIDTH_RATIO,
    DEFAULT_ARROW_TIP_LENGTH, DEFAULT_ARROW_TIP_LENGTH_RATIO,
};
pub use arrow_endpoints::{
    manim_arrow_endpoints_from_mobject, manim_arrow_endpoints_from_mobjects,
    manim_arrow_endpoints_to_mobject,
};
pub use arrow_scale::ArrowScaleError;
pub use authoring_error::{AuthoringError, UnsupportedAuthoringOperation};
pub use boolean_authoring::{BooleanOperation, BooleanPathError};
pub use brace_authoring::{Brace, BraceLabel, BraceOptions, BraceText};
pub use camera_authoring::CameraAutoFrame;
#[cfg(feature = "code")]
pub use code_display::{
    Code, CodeAuthoringError, CodeBackground, CodeBackgroundConfig, CodeOptions,
    CodeParagraphConfig,
};
pub use composite_entry::CompositeEntryHandle;
#[cfg(all(feature = "native-text", feature = "latex"))]
pub use coordinate_authoring::BarLabelOptions;
pub use coordinate_authoring::{
    CoordinateAuthoringError, CoordinateTicks, ManimAxes, ManimAxesOptions, ManimBarChart,
    ManimBarChartOptions, ManimNumberLine, ManimNumberLineOptions, ManimNumberPlane,
    ManimNumberPlaneOptions, ManimPolarPlane, ManimPolarPlaneOptions, ManimThreeDAxes,
    ManimThreeDAxesFrame, ManimThreeDAxesOptions, ManimThreeDAxisOverrides, PolarAzimuthDirection,
    RiemannRectangleOptions, RiemannRectanglePlan, RiemannSample,
};
pub use dashed_line_authoring::DashedLineAuthoringError;
pub use dimension_fit::LayoutDimension;
pub use elbow_authoring::ElbowAuthoringError;
pub use execution_segment::{
    ExecutionSegment, ExecutionSegmentAdvanceError, ExecutionSegmentError, ExecutionSegmentState,
};
use execution_session::ExecutionSession;
pub use execution_session::{
    ExecutionSegmentCompletionError, ExecutionSessionAnimationError, ExecutionSessionCallbackError,
    ExecutionSessionCallbackReadError, ExecutionSessionCameraError, ExecutionSessionContentError,
    ExecutionSessionCreateError, ExecutionSessionFadeError, ExecutionSessionInputError,
    ExecutionSessionInset2DError, ExecutionSessionMaintenanceError,
    ExecutionSessionPublicationError, InspectionNavigationError, PointerHoverTransition,
    SignalTimelineAppendError, StagedEffectPublication, TranslationDragError,
    TranslationDragReceipt, TranslationDragUndo,
};
pub use execution_session::{
    PlanarPickCache, PlanarPickFrame, PlanarViewerPointer, SpatialPickCache, SpatialPickFrame,
    SpatialPointerInput, SpatialPointerPhase, ViewerIndication,
};
pub use family_arrangement::FamilyArrangeOptions;
pub use family_authoring::{MobjectFamily, MobjectTarget};
pub use family_callback_layout::{
    prepare_callback_layout_replace, CallbackLayoutChange, CallbackLayoutError,
};
pub use family_callback_paint::{FamilyCallbackPaintError, FamilyPaint};
pub use family_callback_translation::{CallbackFamilyTranslation, FamilyCallbackTranslationError};
pub use family_copy::{FamilyCopy, MobjectCopy, SemanticCopy};
pub use family_grid::{FamilyGridOptions, GridFlow};
pub use family_layout::{FamilyLayout, FamilyLayoutTarget, LayoutAnchor, LayoutTarget};
pub use family_style::StyleUpdate;
pub use focus_on_authoring::FocusOnOptions;
pub use host_callbacks::{RustHostCallbackContext, RustHostCallbackError, RustHostCallbackTable};
pub use image_authoring::{
    ImageMobjectOptions, ImagePaintOptions, DEFAULT_IMAGE_SCALE_TO_RESOLUTION,
};
#[cfg(feature = "image-decode")]
pub use image_decode::{ImageDecodeError, ImageDecodeLimits};
pub use inspection_view::{InspectionView2D, InspectionViewError, SpatialInspectionMotion};
pub use integer_index::IntegerIndex;
#[cfg(feature = "latex")]
pub use latex_authoring::{
    DviFontResource, LatexBackend, LatexDocument, LatexFormat, LatexParts, MathTex, Tex,
    DEFAULT_LATEX_FONT_SIZE, LATEX_POINT_TO_SCENE_SCALE,
};
pub use live_program::{
    ContinuationEffects, ContinuationScene, ContinuationStep, LiveContinuation, LiveProgram,
    LiveProgramError, LiveProgramStatus,
};
#[cfg(feature = "prepared-prefix")]
pub use live_program::{
    PlaybackProgram, PlaybackProgramError, PreparedSource, PreparedSourceError,
    PreparedSourceStatus,
};
pub use live_session::{
    AffineLifecycleDirection, AffineLifecycleEndpoint, AnimationCompositionRequest,
    DrawBorderThenFillOptions, FadeEndpoint, FadeTranslation, IndicateOptions, LiveSession,
    LiveSessionError, SubsetDisplayMode, TransformToRequest,
};
#[cfg(feature = "latex")]
pub use matrix_display::{
    DecimalMatrix, IntegerMatrix, Matrix, MatrixAuthoringError, MatrixOptions, MobjectMatrix,
    DEFAULT_MATRIX_BRACKET_H_BUFF, DEFAULT_MATRIX_BRACKET_V_BUFF, DEFAULT_MATRIX_H_BUFF,
    DEFAULT_MATRIX_V_BUFF,
};
pub use native_signal_authoring::{NativeBoolSignal, NativeVectorSignal};
pub use noon_core::SemanticNumberLineScale;
#[cfg(feature = "latex")]
pub use noon_core::{format_decimal, DecimalFormat, NumericFormatError};
pub use noon_core::{
    AnimationOptions, Bounds2D64, Color, DRect, DVec2, ExecutionRevision, FrameEpoch, GeometryRef,
    GraphEdge, GraphEdgeId, GraphTopology, GraphTopologyError, GraphVertexId, PathCommand,
    PublicationContext, RateFunction, Rect, SceneRevision, SemanticAnimationCompositionKind,
    SemanticFadeDirection, SemanticFunctionPlotRole, SemanticGraphDeclaration,
    SemanticGraphEdgeBinding, SemanticNodeId, SemanticObjectProperty, SemanticObjectState,
    SemanticPaint, SemanticPathSegment, SemanticSheenDirection, SemanticSignalValue, SemanticStyle,
    SemanticTransform2_5D, SemanticTransformInterpolation, SemanticVec3, SourceIdentity,
    StoredGeometry, StrokeCap, StrokeJoin, StrokeWidthMode, Style, TextPart, TextPartQueryError,
    TextSourceFill, TextSourceSpan, TextSourceStyleError, TrackTiming, Transform2D, Vec2,
    VectorPath, BLACK, BLUE, BLUE_A, BLUE_B, BLUE_C, BLUE_D, BLUE_E, DEFAULT_FRAME_HEIGHT,
    DEFAULT_FRAME_WIDTH, DEFAULT_MOBJECT_TO_EDGE_BUFFER, DEFAULT_MOBJECT_TO_MOBJECT_BUFFER,
    DEGREES, DL, DOWN, DR, GOLD, GRAY, GREEN, GREEN_A, GREEN_B, GREEN_C, GREEN_D, GREEN_E, GREY,
    LARGE_BUFF, LEFT, LIGHT_PINK, MAROON, MED_LARGE_BUFF, MED_SMALL_BUFF, ORANGE, ORIGIN, PI, PINK,
    PURPLE, PURPLE_A, PURPLE_B, PURPLE_C, PURPLE_D, PURPLE_E, RED, RED_A, RED_B, RED_C, RED_D,
    RED_E, RIGHT, SMALL_BUFF, TAU, TEAL, TEAL_A, TEAL_B, TEAL_C, TEAL_D, TEAL_E, UL, UP, UR, WHITE,
    YELLOW, YELLOW_A, YELLOW_B, YELLOW_C, YELLOW_D, YELLOW_E,
};
pub use noon_core::{
    AudioClipDefinition, AudioClipError, AudioClipOptions, AudioResource, AudioResourceError,
    AudioResourceHandle, DEFAULT_AUDIO_RESOURCE_BYTE_BUDGET,
};
pub use noon_core::{
    CameraAngularMotion, CameraRotationAxis, ManimCamera3DProfile, MeshResource, SemanticCamera3D,
    SemanticProjection3D, SemanticRotation3D, SemanticSpatialCompositionDomain,
    SemanticSpatialMaterial, SemanticWorldTransform3D,
};
pub use noon_core::{Emission, EmissionError};
pub use noon_core::{
    GradientError, GradientStop, LinearGradient, PaintTransitionError, RadialGradient,
};
pub use noon_core::{HatchPaint, HatchPaintError, HatchPaintOptions};
pub use noon_core::{ImageAddressMode, ImageFit, ImageMapping, ImagePaintError, ImageUvTransform};
pub use noon_core::{NoisePaint, NoisePaintError};
pub use noon_core::{PlaybackControl, PointArrayShape, PointArrayShapeError, RasterImageSampling};
pub use scene_script::{
    BlockingScene, SceneScript, ScriptBoundary, ScriptError, ScriptScene, UpdaterFrame,
    UpdaterRegistration, UpdaterTarget,
};
#[cfg(test)]
mod gradient_authoring_tests;
#[cfg(test)]
mod hatch_authoring_tests;
#[cfg(test)]
mod image_paint_authoring_tests;
#[cfg(test)]
mod noise_authoring_tests;
#[cfg(test)]
mod radial_authoring_tests;
pub use narration::{NarrationCue, NarrationError, PreparedNarration};
pub use noon_core::SketchStroke;
pub use noon_geometry::manim_default_vector_field_ranges_2d;
pub use noon_geometry::{
    arrow_3d_mesh, cone_mesh, cube_mesh, cylinder_mesh, line_3d_mesh, prism_mesh, sphere_mesh,
    surface_mesh, torus_mesh, triangular_polyhedron_mesh, CairoSurfaceGrid, SurfaceError,
    SurfaceGrid, SurfaceSample, UvSurfacePlan,
};
pub use noon_geometry::{AxesFrame, CoordinateError, NumberLineFrame, PolarFrame};
pub use noon_geometry::{
    PlotPreparationError, PlotSamplingOptions, PlotSamplingPlan, StaticVectorFieldError,
    VectorFieldAxis, VectorFieldAxisRange, VectorFieldPoint, VectorFieldRanges2D,
    DEFAULT_VECTOR_FIELD_STEP,
};
pub use noon_runtime::{
    EffectiveContentError, EffectiveContentLease, EvaluationError,
    PreparedEffectiveContentReplacement,
};
#[cfg(feature = "latex")]
pub use numeric_authoring::{integer_value, DecimalNumber, Integer, NumericAuthoringError};
pub use path_queries::{
    manim_cubic_bezier_point_ranges, manim_points_2d_close, manim_points_allclose,
    manim_subpath_ranges, manim_subpath_split_indices, reduce_point_boundary,
    reduce_point_extremum, PathQuery, PointArrayObservation, PointReductionTree,
};
pub use plot_authoring::PlotAuthoringError;
pub use rig_2d::{
    Joint2d, JointAttachment2d, JointMapping2d, JointTrack2d, LookAndPoint2d, RetargetedRig2d,
    RigArtwork2d, RigArtworkTarget2d, RigPose2d,
};
pub use rotation_authoring::ManimRotationPivot;
pub use rounded_rectangle_authoring::RoundedRectangleAuthoringError;
pub use sample_space::{SampleSpace, SampleSpaceError, SampleSpaceOptions};
pub use scalar_authoring::{TrackerPosition, ValueTracker, ValueTrackerPlay};
pub use scene::{
    AuthoredLayoutCenter, EffectiveMobjectLayout, EffectiveMobjectState, MobjectLayout,
    NarrationHandle, Scene, SceneExecution, SceneExecutionError, SceneSection,
    SceneSectionNavigation, SectionNavigation, SectionType,
};
pub use scene_membership::SceneMembershipRequest;
pub use semantic_mobject::{ManimGeometryOptions, ManimLineEndpoints, ManimNextToArgs, Mobject};
pub use source_reconciliation::{
    SourceCandidate, SourceCandidateError, SourceGeneration, SourceObjectDeclaration,
    SourceReconciler, SourceReconciliationError, SourceReconciliationResult,
};
pub use spatial_authoring::{
    MeshOptions, SpatialPathOptions, SurfaceColorScale, SurfaceFamily, SurfaceOptions,
};
pub use state_replacement::ManimBecomeOptions;
pub use svg_authoring::{SvgAuthoringError, SvgImportOptions, SvgUnsupportedFeature};
pub use svg_default_style::SvgDefaultStyle;
#[cfg(feature = "latex")]
pub use table_display::{DecimalTable, IntegerTable, MathTable};
#[cfg(any(feature = "native-text", feature = "latex"))]
pub use table_display::{
    MobjectTable, Table, TableAuthoringError, TableCellColumns, TableCellRows, TableEntry,
    TableEntrySelection, TableOptions, DEFAULT_TABLE_H_BUFF, DEFAULT_TABLE_LABEL_BUFF,
    DEFAULT_TABLE_V_BUFF,
};
#[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
pub use text_authoring::TextAuthoringError;
#[cfg(feature = "native-text")]
pub use text_authoring::{
    bundled_native_font_face, MarkupText, NativeFontFace, NativeFontMetricsProfile, Text,
    DEFAULT_NATIVE_TEXT_FONT_FAMILY, DEFAULT_NATIVE_TEXT_FONT_SIZE,
};
#[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
pub use text_authoring::{compiler::text_compiler_diagnostics, TextCompilerDiagnostics};
#[cfg(feature = "typst")]
pub use text_authoring::{MathTypst, Typst, TypstBackendError, DEFAULT_TYPST_FONT_SIZE};
#[cfg(any(feature = "native-text", feature = "typst", feature = "latex"))]
pub use text_part_authoring::TextPartAuthoringError;
#[cfg(feature = "latex")]
pub use variable_authoring::{Variable, VariableAuthoringError};
pub use vector_field_authoring::{ArrowVectorFieldAuthoringError, ManimArrowVectorField};
pub use vector_field_options::ArrowVectorFieldOptions;
pub use vector_space_authoring::{
    linear_transformation_path_arc, LinearTransformationAuthoring, LinearTransformationOptions,
};
pub use world_affine::WorldAffineEdit;
pub use zoomed_scene::{ZoomedSceneOptions, ZoomedView};

/// Common imports for direct typed semantic authoring and live publication.
/// Host integration and mutable arena access must be imported explicitly.
pub mod prelude {
    pub use crate::WorldAffineEdit;
    pub use crate::{
        cone_mesh, cube_mesh, cylinder_mesh, prism_mesh, sphere_mesh, surface_mesh, torus_mesh,
        CairoSurfaceGrid, CameraAngularMotion, CameraRotationAxis, ManimCamera3DProfile,
        MeshOptions, MeshResource, SemanticCamera3D, SemanticProjection3D, SemanticRotation3D,
        SemanticSpatialCompositionDomain, SemanticSpatialMaterial, SemanticVec3,
        SemanticWorldTransform3D, SurfaceFamily, SurfaceGrid, SurfaceOptions, SurfaceSample,
        UvSurfacePlan,
    };
    pub use crate::{
        parallel, Animate, AnimationRequest, BlockingScene, Create, FadeOut, IntoAnimationRequest,
        SceneScript, ScriptBoundary, ScriptError, ScriptScene, UpdaterFrame, UpdaterRegistration,
        UpdaterTarget,
    };
    pub use crate::{
        AnimationOptions, ArrowScaleError, ArrowVectorFieldAuthoringError, AuthoringError,
        BooleanOperation, Color, ContinuationEffects, ContinuationScene, ContinuationStep,
        DeclaredAnimation, DiGraph, DrawBorderThenFillOptions, EffectiveMobjectState, FadeEndpoint,
        FadeTranslation, Graph, GraphAuthoringError, GraphEdgeMobject, GraphOptions,
        LiveContinuation, LiveProgram, LiveSession, LiveSessionError, ManimArrow,
        ManimArrowOptions, ManimArrowVectorField, Mobject, MobjectFamily, MobjectTarget,
        NativeBoolSignal, NativeVectorSignal, PlotAuthoringError, PlotSamplingOptions,
        RateFunction, Scene, SceneSection, SceneSectionNavigation, SectionNavigation, SectionType,
        SemanticObjectState, SemanticStyle, SpatialCompositionError, StoredGeometry, StyleUpdate,
        SvgAuthoringError, SvgDefaultStyle, SvgImportOptions, SvgUnsupportedFeature,
        TrackerPosition, ValueTracker, Vec2, VectorFieldAxisRange, VectorFieldPoint,
        VectorFieldRanges2D, VectorPath,
    };
    pub use crate::{
        AudioClipOptions, AudioResource, PlaybackControl, DEFAULT_AUDIO_RESOURCE_BYTE_BUDGET,
    };
    #[cfg(feature = "code")]
    pub use crate::{
        Code, CodeAuthoringError, CodeBackground, CodeBackgroundConfig, CodeOptions,
        CodeParagraphConfig,
    };
    pub use crate::{
        CoordinateAuthoringError, CoordinateTicks, ManimAxes, ManimAxesOptions, ManimNumberLine,
        ManimNumberLineOptions, SemanticNumberLineScale,
    };
    #[cfg(feature = "image-decode")]
    pub use crate::{ImageDecodeError, ImageDecodeLimits};
    pub use crate::{ImageMobjectOptions, RasterImageSampling, DEFAULT_IMAGE_SCALE_TO_RESOLUTION};
    pub use crate::{Joint2d, JointAttachment2d, JointTrack2d};
}

pub use family_gradient::color_gradient;

#[cfg(feature = "prepared-prefix")]
pub use execution_session::PrefixReader;
pub use execution_session::SourceExecutionRequirement;
#[cfg(feature = "prepared-prefix")]
pub use noon_runtime::{PrefixBatch, PrefixBatchStats, PrefixError, PrefixPublisher};

#[cfg(all(test, feature = "diagnostics"))]
mod object_member_queries;

mod object_membership;
