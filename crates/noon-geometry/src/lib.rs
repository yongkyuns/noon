//! Deterministic renderer-independent geometry for Noon.

#![forbid(unsafe_code)]

mod arrow;
pub use arrow::{arrow_tip_vertices, arrow_tip_vertices_with_width, ArrowGeometry};
mod boolean;
mod cairo_path;
pub use cairo_path::{cairo_path_control_points, cairo_path_geometry, CairoPathGeometry};
mod coordinates;
mod dashed_outline;
pub use dashed_outline::{dashed_outline_at_phase, DashedOutlineError};
mod flatten;
pub use boolean::{boolean_paths, BooleanOperation, BooleanPathError, BOOLEAN_FLATTEN_TOLERANCE};
mod geometry_proportion;
mod isoline;
mod morph;
mod outline;
mod sketch_stroke;
pub use sketch_stroke::{
    sketch_arrow_tip, sketch_outline, sketch_outset, sketch_outset_for_extent,
};
mod partial;
mod polygon_fill;
pub use polygon_fill::polygon_fill_contains;
mod plotting;
mod reverse;
mod smoothing;
mod solids;
mod surface;
mod surface_wire;
pub use reverse::reverse_path;
pub use smoothing::{
    change_path_anchor_mode, change_path_anchor_mode_with_boundary, smooth_curve_handles,
    SplineBoundary,
};
pub use surface_wire::surface_wire_mesh;
mod transparency;
pub use transparency::{TrianglePartition, TrianglePiece};
mod mesh_helpers;
pub use mesh_helpers::{line_3d_axis, line_3d_mesh, triangular_polyhedron_mesh};

pub use solids::{
    arrow_3d_mesh, cone_mesh, cone_mesh_range, cone_parts, cone_parts_range, cube_mesh,
    cylinder_mesh, cylinder_mesh_range, cylinder_parts, cylinder_parts_range, prism_faces,
    prism_faces_cairo, prism_mesh, sphere_mesh, sphere_mesh_range, surface_mesh, torus_mesh,
};
pub use surface::{
    surface_perimeter_midpoint, CairoSurfaceAppearance, CairoSurfaceCoordinates, CairoSurfaceGrid,
    SurfaceCell, SurfaceCoordinates, SurfaceError, SurfaceGrid, SurfaceSample, UvSurfacePlan,
    CAIRO_SURFACE_HANDLE_SCALE, MAX_CAIRO_SURFACE_SAMPLES, MAX_SURFACE_CELLS, MAX_SURFACE_VERTICES,
};
mod stroke_flow;
mod tessellation;
pub use stroke_flow::{
    validate_stroke_flow_geometry, StrokeFlowContour, StrokeFlowGeometry, StrokeFlowSegment,
};
mod vector_field;
mod vector_field_defaults;

pub use coordinates::*;
pub use flatten::{open_path_stroke_hit, point_near_stroke_segment};
pub use geometry_proportion::*;
pub use isoline::*;
pub use morph::*;
pub use outline::*;
pub use partial::*;
pub use plotting::*;
pub use tessellation::*;
pub use vector_field::*;
pub use vector_field_defaults::manim_default_vector_field_ranges_2d;
