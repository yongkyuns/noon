//! A retained triangulated sheet deforms into a saddle under an ordinary Transform.
use super::SinglePlay;
use crate::{
    AnimationOptions, LiveProgram, MeshOptions, RateFunction, Scene, ScriptError, SemanticVec3,
    SurfaceSample, UvSurfacePlan,
};
use noon_core::ManimCamera3DProfile;

pub fn program() -> Result<LiveProgram<SinglePlay>, ScriptError> {
    let mut scene = Scene::new();
    scene.camera_3d_profile(
        ManimCamera3DProfile {
            phi: 0.64,
            theta: -1.12,
            gamma: 0.,
            focal_distance: 10.,
            zoom: 1.65,
            frame_height: 8.,
            frame_center: SemanticVec3::ZERO,
        },
        0.1,
        100.,
    )?;
    let surface = |height| {
        UvSurfacePlan::new([-1.5, 1.5], [-1., 1.], [12, 8])
            .and_then(|plan| {
                plan.sample(|u, v| SurfaceSample::position(SemanticVec3::new(u, v, height * u * v)))
            })
            .and_then(|sample| sample.into_mesh_resource())
            .expect("finite sampled surface")
    };
    let flat = scene.mesh(MeshOptions::new(surface(0.)))?;
    let saddle = scene.mesh(MeshOptions::new(surface(1.)))?;
    scene.add(&flat)?;
    let movement = scene.declare_transform_to(
        &flat,
        &saddle,
        AnimationOptions::new()
            .run_time(2.5)
            .rate_func(RateFunction::Linear),
    )?;
    Ok(scene.into_live_program(SinglePlay::new(movement))?)
}

#[cfg(all(test, feature = "prepared-prefix"))]
#[test]
fn ordinary_mesh_transform_replays_scalar_samples_and_reconciles_its_target() {
    let mut player = program().unwrap().into_playback().unwrap();
    let mut callbacks = crate::RustHostCallbackTable::new();
    while player.prepare_until(&mut callbacks, 3.1).unwrap() {}
    assert_eq!(player.end_time(), Some(3.));
    let sample = |player: &crate::PlaybackProgram<_>| {
        let frame = player.session().unwrap().frame();
        let i = frame
            .objects
            .iter()
            .position(|o| {
                o.spatial
                    .as_deref()
                    .is_some_and(|s| s.supports_mesh_morph())
            })
            .unwrap();
        (
            frame.objects[i].content.clone(),
            frame.render_geometries[i].clone(),
            frame.morph(i),
        )
    };
    player.seek(0.).unwrap();
    let start = sample(&player);
    player.seek(1.5).unwrap();
    let mid = sample(&player);
    assert_eq!(mid.2, 0.5);
    assert!(matches!(
        mid.1.as_deref(),
        Some(noon_core::GeometryRef::MeshMorph(_))
    ));
    player.seek(2.9).unwrap();
    let end = sample(&player);
    assert_ne!(start.0, end.0);
    player.seek(1.5).unwrap();
    let rewind = sample(&player);
    assert_eq!(mid.2, rewind.2);
    assert!(std::sync::Arc::ptr_eq(
        mid.1.as_ref().unwrap(),
        rewind.1.as_ref().unwrap()
    ));
}
