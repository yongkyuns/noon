//! A lit saddle revealed along its U coordinate as the camera orbits a foreground panel.
use crate::{
    AnimationCompositionRequest as Animation, AnimationOptions, Color, ContinuationEffects,
    ContinuationScene, ContinuationStep, LiveContinuation, LiveProgram, Mobject, MobjectFamily,
    RateFunction, Scene, ScriptError, SemanticAnimationCompositionKind, SemanticSpatialMaterial,
    SemanticVec3, SemanticWorldTransform3D, StyleUpdate, SurfaceOptions, UvSurfacePlan,
};
use noon_core::ManimCamera3DProfile;

pub(super) enum CreateTargets {
    Objects(Vec<Mobject>),
    Surface(MobjectFamily),
}

pub struct CreateOrbit {
    camera: Mobject,
    endpoint: ManimCamera3DProfile,
    targets: CreateTargets,
    step: u8,
}
impl CreateOrbit {
    pub(super) fn program(
        scene: Scene,
        camera: Mobject,
        endpoint: ManimCamera3DProfile,
        targets: CreateTargets,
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
                match &self.targets {
                    CreateTargets::Objects(objects) => children.extend(
                        objects
                            .iter()
                            .map(|target| Animation::Create { target, options }),
                    ),
                    CreateTargets::Surface(target) => children.push(Animation::FamilyReveal {
                        target,
                        reverse: false,
                        options: options.rate_func(RateFunction::Linear),
                    }),
                }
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
    let grid = UvSurfacePlan::new([-2.4, 2.4], [-1.45, 1.45], [16, 10])
        .and_then(|p| p.sample_cairo(|u, v| SemanticVec3::new(u, v, 0.42 * u * v)))
        .expect("finite saddle");
    let surface = scene.surface_cairo_family(
        grid,
        SurfaceOptions {
            material: SemanticSpatialMaterial::CairoSurface,
            ..SurfaceOptions::default()
        },
    )?;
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
        CreateTargets::Surface(surface.into_family()),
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
    let cells = start
        .objects
        .iter()
        .enumerate()
        .filter_map(|(i, o)| {
            o.spatial
                .as_deref()
                .is_some_and(|s| s.material == SemanticSpatialMaterial::CairoSurface)
                .then_some(i)
        })
        .collect::<Vec<_>>();
    assert_eq!(cells.len(), 160);
    assert!(cells.iter().all(|&i| !start.is_drawable(i)));
    let camera =
        |f: &noon_runtime::FrameState| f.objects.iter().find_map(|o| o.camera_profile()).unwrap();
    // Halfway through U column 6, every V cell in that column shares one perimeter fraction.
    let t = 2.6 * 6.5 / 16.;
    player.advance_to(&mut callbacks, t).unwrap();
    let mid = frame(&player);
    for (column, row) in cells.as_chunks::<10>().0.iter().enumerate() {
        for &i in row {
            assert_eq!(
                mid.is_drawable(i),
                column <= 6,
                "column {column} object {i}, morph {}",
                mid.morph(i)
            );
            if column == 6 {
                assert!((mid.morph(i) - 0.5).abs() < 1e-5);
            }
        }
    }
    assert_ne!(camera(&mid), camera(&start));
    player.advance_to(&mut callbacks, 3.).unwrap();
    let end = frame(&player);
    assert!(cells.iter().all(|&i| end.is_drawable(i)));
    player.seek(t).unwrap();
    assert_eq!(frame(&player), mid);
}
