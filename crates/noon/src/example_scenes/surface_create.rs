//! A lit saddle revealed along its U coordinate as the camera orbits a foreground panel.
use crate::{
    AnimationCompositionRequest as Animation, AnimationOptions, Color, ContinuationEffects,
    ContinuationScene, ContinuationStep, LiveContinuation, LiveProgram, MeshOptions, Mobject,
    RateFunction, Scene, ScriptError, SemanticAnimationCompositionKind, SemanticSpatialMaterial,
    SemanticVec3, SemanticWorldTransform3D, StyleUpdate, SurfaceSample, UvSurfacePlan,
};
use noon_core::ManimCamera3DProfile;

pub struct CreateOrbit {
    camera: Mobject,
    endpoint: ManimCamera3DProfile,
    targets: Vec<Mobject>,
    step: u8,
}
impl CreateOrbit {
    pub(super) fn program(
        scene: Scene,
        camera: Mobject,
        endpoint: ManimCamera3DProfile,
        targets: Vec<Mobject>,
    ) -> Result<LiveProgram<Self>, ScriptError> {
        Ok(scene.into_live_program(Self {
            camera,
            endpoint,
            targets,
            step: 0,
        })?)
    }
}
impl LiveContinuation for CreateOrbit {
    const EFFECTS: ContinuationEffects = ContinuationEffects::SceneOnly;
    type Error = ScriptError;
    fn resume(&mut self, scene: &mut ContinuationScene) -> Result<ContinuationStep, ScriptError> {
        let segment = match self.step {
            0 => {
                let options = AnimationOptions::new();
                let mut children = vec![Animation::CameraProfile {
                    target: &self.camera,
                    profile: self.endpoint,
                    options,
                }];
                children.extend(
                    self.targets
                        .iter()
                        .map(|target| Animation::Create { target, options }),
                );
                scene.live().declare_and_activate_composition(
                    &Animation::Composition {
                        kind: SemanticAnimationCompositionKind::Parallel,
                        children,
                        options,
                    },
                    options.run_time(2.6).rate_func(RateFunction::Linear),
                )?
            }
            1 => scene.live().wait_segment(0.4)?,
            _ => return Ok(ContinuationStep::Finished),
        };
        self.step += 1;
        Ok(ContinuationStep::Await(segment))
    }
}

pub fn program() -> Result<LiveProgram<CreateOrbit>, ScriptError> {
    let mut scene = Scene::new();
    let start = ManimCamera3DProfile {
        phi: 0.62,
        theta: -1.85,
        gamma: 0.,
        focal_distance: 10.,
        zoom: 1.55,
        frame_height: 8.,
        frame_center: SemanticVec3::ZERO,
    };
    let camera = scene.camera_3d_profile(start, 0.1, 100.)?;
    let mesh = UvSurfacePlan::new([-2.4, 2.4], [-1.45, 1.45], [16, 10])
        .and_then(|p| {
            p.sample(|u, v| SurfaceSample::position(SemanticVec3::new(u, v, 0.42 * u * v)))
        })
        .and_then(|grid| grid.into_mesh_resource())
        .expect("finite saddle");
    let mut options = MeshOptions::new(mesh).with_material(SemanticSpatialMaterial::PointLit);
    options.style.fill = Some(noon_core::SemanticPaint::Solid(Color::BLUE_D));
    let surface = scene.mesh(options)?;
    let light = scene.point_light_3d(SemanticVec3::new(-3., -4., 5.), Color::WHITE, 0.72)?;
    scene.add(&light)?;
    let panel = scene.rectangle(0.72, 1.5)?;
    scene.set_style(
        &panel,
        StyleUpdate {
            fill_color: Some(Color::from_hex(0xCF5044)),
            fill_opacity: Some(1.),
            stroke_width: Some(0.),
            ..Default::default()
        },
    )?;
    scene.set_world_transform(
        &panel,
        SemanticWorldTransform3D {
            translation: SemanticVec3::new(-0.2, 0., 0.45),
            ..SemanticWorldTransform3D::IDENTITY
        },
    )?;
    scene.add(&panel)?;
    CreateOrbit::program(
        scene,
        camera,
        ManimCamera3DProfile {
            phi: 0.90,
            theta: -0.8,
            ..start
        },
        vec![surface],
    )
}

#[cfg(all(test, feature = "prepared-prefix"))]
#[test]
fn orbit_and_surface_reveal_seek_together() {
    let mut player = program().unwrap().into_playback().unwrap();
    let mut callbacks = crate::RustHostCallbackTable::new();
    while player.prepare_until(&mut callbacks, 3.1).unwrap() {}
    assert_eq!(player.end_time(), Some(3.));
    let frame = |p: &crate::PlaybackProgram<_>| p.session().unwrap().frame().clone();
    let start = frame(&player);
    let surface = start
        .objects
        .iter()
        .position(|o| {
            o.spatial
                .as_deref()
                .is_some_and(|s| s.draw_kind == noon_compile::CompiledSpatialDrawKind::SurfaceGrid)
        })
        .unwrap();
    let camera =
        |f: &noon_runtime::FrameState| f.objects.iter().find_map(|o| o.camera_profile()).unwrap();
    assert_eq!(start.reveal(surface), 0.);
    player.advance_to(&mut callbacks, 1.3).unwrap();
    let mid = frame(&player);
    assert_eq!(mid.reveal(surface), 0.5);
    assert_eq!(mid.objects[surface].content, start.objects[surface].content);
    assert_ne!(camera(&mid), camera(&start));
    player.advance_to(&mut callbacks, 3.).unwrap();
    assert_eq!(frame(&player).reveal(surface), 1.);
    player.seek(1.3).unwrap();
    assert_eq!(frame(&player), mid);
}
