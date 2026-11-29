//! Four texels follow the parameter coordinates of a saddle throughout a camera orbit.
use super::cube_sketch_wireframe::{orbit_scene, CubeOrbit};
use crate::{
    ImagePaintOptions, LiveProgram, MeshOptions, RasterImageSampling, ScriptError, SemanticVec3,
    SurfaceSample, UvSurfacePlan,
};

pub fn program() -> Result<LiveProgram<CubeOrbit>, ScriptError> {
    orbit_scene([0.64, -1.12], [1.1, 0.67], |scene| {
        let mesh = UvSurfacePlan::new([-1.5, 1.5], [-1., 1.], [12, 8])
            .and_then(|plan| {
                plan.sample(|u, v| SurfaceSample::position(SemanticVec3::new(u, v, 0.45 * u * v)))
            })
            .and_then(|surface| surface.into_mesh_resource())
            .expect("finite saddle");
        let mut face = scene.mesh(MeshOptions::new(mesh))?;
        let mut texture = ImagePaintOptions::rgba8(
            2,
            2,
            [
                255, 64, 16, 255, 255, 224, 32, 255, 16, 96, 255, 255, 32, 208, 96, 255,
            ],
        )?;
        texture.set_sampling(RasterImageSampling::Nearest);
        face.set_fill_image(texture, Some(1.))?;
        scene.add(&face)?;
        Ok(())
    })
}
