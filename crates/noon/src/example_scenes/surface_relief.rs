//! A saddle colored by its height in a ThreeDAxes frame.
use super::cube_sketch_wireframe::{orbit_scene, CubeOrbit};
use crate::{
    Color, LiveProgram, ManimThreeDAxesOptions, ScriptError, SemanticSpatialMaterial, SemanticVec3,
    SurfaceColorScale, SurfaceOptions, UvSurfacePlan,
};

pub fn program() -> Result<LiveProgram<CubeOrbit>, ScriptError> {
    orbit_scene([0.64, -1.12], [1.1, 0.67], |scene| {
        let axes = scene.three_d_axes(&ManimThreeDAxesOptions::default())?;
        let grid = UvSurfacePlan::new([-1.5, 1.5], [-1.0, 1.0], [12, 8])
            .and_then(|p| p.sample_cairo(|u, v| SemanticVec3::new(u, v, u * v)))
            .expect("finite saddle");
        let surface = scene.surface_cairo_family(
            grid,
            SurfaceOptions {
                stroke_width: 0.0,
                material: SemanticSpatialMaterial::CairoSurface,
                ..SurfaceOptions::default()
            },
        )?;
        let scale = SurfaceColorScale::new(
            axes.authored_frame()?,
            2,
            &[Color::BLUE, Color::WHITE, Color::ORANGE],
            Some(&[-1.0, 0.0, 1.0]),
        )?;
        scene.set_surface_fill_by_value(&surface, &scale)?;
        let wire =
            scene.surface_mesh(surface.family().into(), [7, 5], Color::GREY_A, 0.015, 0.015)?;
        scene.add_many(&[surface.family().into(), (&wire).into()])?;
        Ok(())
    })
}
