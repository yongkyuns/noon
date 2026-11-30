//! Experimental sparse lifecycle/content prefix transfer. Uses the existing compiler
//! revision representation; no second scene, evaluator, or resource registry.
use super::{CompiledReplayRevision, CompiledScene, CompiledTrack, SavedRow};
use crate::{CompiledEffectStack, CompiledObject};
use noon_core::{Property, TrackId, TrackValues};
use std::collections::BTreeMap;

#[cfg(test)]
mod authored_view;
#[cfg(test)]
mod backdrop;
mod family;
mod order;
mod resources;
mod storage;
use order::SparseOrder;

fn local_property(property: Property) -> bool {
    matches!(
        property,
        Property::Presence
            | Property::ZIndex
            | Property::Transform
            | Property::Position
            | Property::Rotation
            | Property::Scale
            | Property::Fill
            | Property::Stroke
            | Property::StrokeWidth
            | Property::Emission
            | Property::StrokeFlow
            | Property::Opacity
            | Property::Appearance
            | Property::Reveal
            | Property::Morph
            | Property::EffectColor
            | Property::EffectRadius
            | Property::EffectIntensity
            | Property::EffectThreshold
            | Property::EffectProgress
            | Property::EffectSoftness
            | Property::EffectSeed
            | Property::EffectShader(_)
    )
}

/// Ordered Blur/Glow or BackdropBlur with optional owned visibility, or one
/// standalone immutable shader with no authored-time or seed dependency.
pub(super) fn local_effect_stack(stack: &CompiledEffectStack) -> bool {
    use noon_core::EffectDefinition::{BackdropBlur, Blur, Glow, NoiseDissolve, Shader};

    match (stack.definitions(), stack.visibility()) {
        ([], None) => true,
        ([BackdropBlur(_)], None) => true,
        ([Shader(shader)], None) => {
            !shader.program().schema().dependencies.authored_time
                && !shader.program().schema().dependencies.seed
        }
        ([Blur(_)], None) => true,
        ([Glow(_)], None) => true,
        ([Blur(_), Glow(_)], None) => true,
        ([NoiseDissolve(_)], Some(visibility))
        | ([Blur(_), NoiseDissolve(_)], Some(visibility))
        | ([Glow(_), NoiseDissolve(_)], Some(visibility))
        | ([Blur(_), Glow(_), NoiseDissolve(_)], Some(visibility))
        | ([BackdropBlur(_), NoiseDissolve(_)], Some(visibility)) => {
            stack.attachments().last() == Some(&visibility.attachment)
        }
        _ => false,
    }
}

fn local_track(track: Option<&CompiledTrack>) -> bool {
    track.is_none_or(|track| local_property(track.property))
}

fn camera_owner(object: &CompiledObject) -> bool {
    object.live
        && object.spatial.as_deref().is_some_and(|spatial| {
            spatial.camera_projection.is_some()
                && spatial.camera_profile.is_some()
                && !spatial.point_light
                && spatial.spatial_anchor_family.is_none()
                && spatial.fixed_orientation_center.is_none()
                && spatial.cairo_path_appearance.is_none()
        })
}

fn world_spatial_owner(object: &CompiledObject) -> bool {
    // A removed row still holds its immutable spatial role for historical seek.
    object.spatial.as_deref().is_some_and(|spatial| {
        spatial.camera_projection.is_none()
            && spatial.camera_profile.is_none()
            && spatial.camera_motions.is_none()
            && spatial.composition_domain == noon_core::SemanticSpatialCompositionDomain::World
            && spatial.spatial_anchor_family.is_none()
            && spatial.fixed_orientation_center.is_none()
            && spatial.cairo_path_appearance.is_none()
    })
}

fn fixed_frame_planar_owner(object: &CompiledObject) -> bool {
    object.spatial.as_deref().is_some_and(|spatial| {
        spatial.composition_domain == noon_core::SemanticSpatialCompositionDomain::FixedFrame
            && spatial.draw_kind == crate::CompiledSpatialDrawKind::Planar
            && spatial.camera_projection.is_none()
            && spatial.camera_profile.is_none()
            && spatial.camera_motions.is_none()
            && !spatial.point_light
            && spatial.spatial_anchor_family.is_none()
            && spatial.fixed_orientation_center.is_none()
            && spatial.cairo_path_appearance.is_none()
    })
}

fn same_planar_owner(before: &CompiledObject, after: &CompiledObject) -> bool {
    (before.spatial.is_none() && after.spatial.is_none())
        || (fixed_frame_planar_owner(before) && before.spatial == after.spatial)
}

fn spatial_history_owner(object: &CompiledObject) -> bool {
    camera_owner(object) || world_spatial_owner(object)
}

fn same_world_spatial_owner(before: &CompiledObject, after: &CompiledObject) -> bool {
    world_spatial_owner(before)
        && world_spatial_owner(after)
        && before
            .spatial
            .as_deref()
            .zip(after.spatial.as_deref())
            .is_some_and(|(before, after)| {
                before.material == after.material
                    && before.point_light == after.point_light
                    && before.draw_kind == after.draw_kind
            })
}

fn world_reveal_owner(object: &CompiledObject) -> bool {
    world_spatial_owner(object)
        && object.content.geometry().is_some()
        && object
            .spatial
            .as_deref()
            .is_some_and(crate::CompiledSpatialState::supports_reveal)
}

fn local_channel_for_objects(
    property: Property,
    before: &CompiledObject,
    after: &CompiledObject,
) -> bool {
    match property {
        Property::EffectThreshold => authored_bloom_owner(before) && authored_bloom_owner(after),
        Property::Reveal => {
            same_planar_owner(before, after)
                || (same_world_spatial_owner(before, after)
                    && world_reveal_owner(before)
                    && world_reveal_owner(after))
        }
        Property::Morph => {
            same_planar_owner(before, after)
                || (same_world_spatial_owner(before, after)
                    && before
                        .spatial
                        .as_deref()
                        .is_some_and(crate::CompiledSpatialState::supports_mesh_morph)
                    && after
                        .spatial
                        .as_deref()
                        .is_some_and(crate::CompiledSpatialState::supports_mesh_morph))
        }
        property if local_property(property) => same_planar_owner(before, after),
        Property::WorldTransform => {
            (camera_owner(before) && camera_owner(after)) || same_world_spatial_owner(before, after)
        }
        Property::CameraProfile => camera_owner(before) && camera_owner(after),
        _ => false,
    }
}

fn local_track_for_object(track: Option<&CompiledTrack>, object: Option<&CompiledObject>) -> bool {
    track.is_none_or(|track| {
        let typed_spatial_track = matches!(
            track.property,
            Property::WorldTransform | Property::CameraProfile | Property::Reveal | Property::Morph
        ) && object.is_some_and(|object| match track.property {
            Property::WorldTransform => spatial_history_owner(object),
            Property::CameraProfile => camera_owner(object),
            Property::Reveal => world_reveal_owner(object),
            Property::Morph => object
                .spatial
                .as_deref()
                .is_some_and(crate::CompiledSpatialState::supports_mesh_morph),
            _ => false,
        }) && object.is_some_and(|object| {
            crate::valid_compiled_track_for_spatial(
                track.property,
                &track.values,
                object.spatial.as_deref(),
                object.content.geometry().is_some(),
            )
        }) && match (&track.property, &track.values) {
            (Property::WorldTransform, TrackValues::WorldTransform { .. })
            | (Property::Reveal, TrackValues::Scalar { .. })
            | (
                Property::Morph,
                TrackValues::PreparedMorph {
                    geometry: noon_core::GeometryRef::MeshMorph(_),
                    ..
                },
            ) => true,
            (
                Property::CameraProfile,
                TrackValues::CameraProfile {
                    from,
                    to,
                    near,
                    far,
                },
            ) => from.camera(*near, *far).is_some() && to.camera(*near, *far).is_some(),
            _ => false,
        };
        if object
            .is_some_and(|object| object.spatial.is_some() && !fixed_frame_planar_owner(object))
        {
            typed_spatial_track
        } else {
            local_property(track.property)
        }
    })
}

fn local_effect_track(track: &CompiledTrack, object: Option<&CompiledObject>) -> bool {
    use noon_core::{EffectTrackValue, TrackValues};

    let property = track.property;
    if !matches!(
        property,
        Property::EffectColor
            | Property::EffectRadius
            | Property::EffectIntensity
            | Property::EffectThreshold
            | Property::EffectProgress
            | Property::EffectSoftness
            | Property::EffectSeed
            | Property::EffectShader(_)
    ) {
        return true;
    }
    let Some(object) = object else {
        return false;
    };
    let Some(stack) = object.effects.as_deref() else {
        return false;
    };
    if !local_effect_stack_for_object(object, stack) {
        return false;
    }
    let TrackValues::Effect {
        attachment,
        from,
        to,
        ..
    } = &track.values
    else {
        return false;
    };
    if from.property() != property || to.property() != property {
        return false;
    }
    let Some(effect) = stack.get(*attachment) else {
        return false;
    };
    match (property, from, to) {
        (Property::EffectColor, EffectTrackValue::Color(_), EffectTrackValue::Color(_)) => {
            effect.definition.as_glow().is_some()
        }
        (Property::EffectRadius, EffectTrackValue::Radius(_), EffectTrackValue::Radius(_)) => {
            effect.definition.as_blur().is_some()
                || effect.definition.as_glow().is_some()
                || effect.definition.as_backdrop_blur().is_some()
                || (authored_view_owner(object) && effect.definition.as_bloom().is_some())
        }
        (
            Property::EffectIntensity,
            EffectTrackValue::Intensity(_),
            EffectTrackValue::Intensity(_),
        ) => {
            effect.definition.as_glow().is_some()
                || (authored_view_owner(object) && effect.definition.as_bloom().is_some())
        }
        (
            Property::EffectThreshold,
            EffectTrackValue::Threshold(_),
            EffectTrackValue::Threshold(_),
        ) => authored_view_owner(object) && effect.definition.as_bloom().is_some(),
        (
            Property::EffectProgress | Property::EffectSoftness,
            EffectTrackValue::Progress(_) | EffectTrackValue::Softness(_),
            EffectTrackValue::Progress(_) | EffectTrackValue::Softness(_),
        ) => {
            stack
                .visibility()
                .is_some_and(|visibility| visibility.attachment == *attachment)
                && effect.definition.as_noise_dissolve().is_some()
        }
        (Property::EffectSeed, EffectTrackValue::Seed(_), EffectTrackValue::Seed(_)) => {
            stack
                .visibility()
                .is_some_and(|visibility| visibility.attachment == *attachment)
                && effect.definition.as_noise_dissolve().is_some()
        }
        (
            Property::EffectShader(index),
            EffectTrackValue::Shader {
                parameter: from_index,
                value: from,
            },
            EffectTrackValue::Shader {
                parameter: to_index,
                value: to,
            },
        ) => effect.definition.as_shader().is_some_and(|shader| {
            if *from_index != index || *to_index != index {
                return false;
            }
            let Some(parameter) = shader.program().schema().parameters.get(usize::from(index))
            else {
                return false;
            };
            parameter.kind.is_continuous()
                && parameter.kind.accepts(*from)
                && parameter.kind.accepts(*to)
        }),
        _ => false,
    }
}

fn authored_view_owner(object: &CompiledObject) -> bool {
    object.live
        && object.spatial.is_none()
        && object.view_color_profile == Some(noon_core::ViewColorProfile::LinearHdr)
}

fn authored_bloom_owner(object: &CompiledObject) -> bool {
    authored_view_owner(object)
        && object.effects.as_deref().is_some_and(|stack| {
            matches!(stack.definitions(), [noon_core::EffectDefinition::Bloom(_)])
                && stack.visibility().is_none()
                && stack.attachments().len() == 1
        })
}

fn local_effect_stack_for_object(object: &CompiledObject, stack: &CompiledEffectStack) -> bool {
    use noon_core::{EffectDefinition::Bloom, EffectInputRole};

    if stack
        .definitions()
        .iter()
        .any(|definition| definition.input_role() == EffectInputRole::AuthoredView)
    {
        authored_bloom_owner(object) && matches!(stack.definitions(), [Bloom(_)])
    } else {
        local_effect_stack(stack)
    }
}

fn local_object(object: &CompiledObject, physical: &CompiledObject) -> bool {
    object.live
        && object.id == physical.id
        && (same_planar_owner(object, physical)
            || (camera_owner(object) && camera_owner(physical))
            || same_world_spatial_owner(object, physical))
        && object
            .effects
            .as_ref()
            .is_none_or(|stack| local_effect_stack_for_object(object, stack))
}

impl CompiledReplayRevision {
    fn local_prefix_metadata(&self) -> bool {
        self.inset_2d_view.is_none()
            && self.rows.iter().filter(|row| row.order.is_some()).count() <= 1
    }

    /// Inset relations are retained by ordinary replay, but not yet presented
    /// by prepared readers. Bootstrap must inspect saved history as well as the
    /// current projection so a removed relation cannot disappear from admission.
    #[doc(hidden)]
    pub fn changes_inset_2d_view(&self) -> bool {
        self.inset_2d_view.is_some()
    }
}

impl CompiledScene {
    /// Necessary suffix-profile checks before advancing the canonical producer.
    /// Visits only saved payloads and their current counterparts, without cloning
    /// rows/tracks or reconstructing ordering. Complete extraction remains fallible.
    pub fn supports_prefix_revision(&self, old: &CompiledReplayRevision) -> bool {
        if !old.local_prefix_metadata() {
            return false;
        }
        if !old.channels.iter().all(|channel| {
            old.rows
                .iter()
                .find(|row| row.index == channel.object_index)
                .and_then(|row| row.object.as_ref())
                .zip(self.objects.get(channel.object_index as usize))
                .is_some_and(|(before, after)| {
                    local_channel_for_objects(channel.property, before, after)
                })
        }) {
            return false;
        }
        for saved in &old.rows {
            let Some(physical) = self.objects.get(saved.index as usize) else {
                return false;
            };
            for object in saved.object.iter().chain(physical.live.then_some(physical)) {
                if !local_object(object, physical) {
                    return false;
                }
            }
        }
        old.tracks.iter().all(|(id, before)| {
            let after = self.track(*id);
            let Some(index) = before
                .as_ref()
                .or(after)
                .map(|track| track.object_index as usize)
            else {
                return local_track(before.as_ref()) && local_track(after);
            };
            let physical = self.objects.get(index).filter(|object| object.live);
            let before_object = old
                .rows
                .iter()
                .find(|row| row.index as usize == index)
                .map_or(physical, |row| row.object.as_ref());
            let valid = local_track_for_object(before.as_ref(), before_object)
                && local_track_for_object(after, physical)
                && before
                    .as_ref()
                    .is_none_or(|track| local_effect_track(track, before_object))
                && after.is_none_or(|track| local_effect_track(track, physical));
            valid
        })
    }

    /// Recover the forward sides of a NEW suffix of inverse revisions without
    /// rewinding the producer or cloning its compiled scene/history.
    ///
    /// Reverse traversal keeps only touched rows/tracks in a scratch overlay.
    /// Capturing each revision from the latest scene directly would leak a later
    /// write into earlier timestamps when a row is changed more than once.
    ///
    /// Ordinary 2D lifecycle/content/property changes and typed profile history
    /// for camera and World-domain spatial owners are admitted. Family transforms,
    /// anchored composition and Cairo path bounds require separate qualification.
    /// Path-based position tracks retain their validated immutable path snapshots.
    /// Append-only glyph plans travel through the existing immutable plan table.
    /// Validated 2D transform/morph plans retain their existing immutable geometry.
    /// Rows may carry the bounded ordered Blur/Glow profile with optional
    /// trailing visibility NoiseDissolve, or BackdropBlur with optional trailing
    /// visibility and typed radius tracks. Authored-view Bloom requires its
    /// linear-HDR camera owner and typed channels. Standalone shaders admit
    /// typed continuous parameter tracks without time/seed dependencies.
    /// Ordering reconstruction visits only affected rows and their neighbours;
    /// it never clones/scans the full painter/family order.
    /// The caller must pass the complete, ordered suffix ending at this scene's
    /// current frontier and validate originating runtime/scope identity first.
    /// None leaves this scene unchanged and publishes nothing.
    pub fn forward_prefix_revisions(
        &self,
        inverse: &[&CompiledReplayRevision],
    ) -> Option<Vec<CompiledReplayRevision>> {
        let mut row_overlay = BTreeMap::new();
        let mut order = SparseOrder::new(self);
        let mut track_overlay: BTreeMap<TrackId, Option<CompiledTrack>> = BTreeMap::new();
        let mut output = Vec::with_capacity(inverse.len());
        for old in inverse.iter().rev() {
            // Empty revisions denote append-only glyph plans. Their immutable
            // table suffix is delivered separately; mapped starts gate activity.
            if !self.supports_prefix_revision(old) {
                return None;
            }
            let mut rows = Vec::with_capacity(old.rows.len());
            let mut after_objects = BTreeMap::new();
            for saved in &old.rows {
                let physical = self.objects.get(saved.index as usize)?;
                let current = row_overlay
                    .entry(saved.index)
                    .or_insert_with(|| physical.live.then(|| physical.clone()));
                for object in saved.object.iter().chain(current.iter()) {
                    if !local_object(object, physical) {
                        return None;
                    }
                }
                after_objects.insert(saved.index, current.clone());
                // Capture the actual opposite membership/order, then undo this
                // one local order change in the sparse scratch view.
                let forward_order = if let Some(before) = saved.order {
                    let after = order.successor(saved.index);
                    order.restore(saved.index, saved.object.is_some(), before)?;
                    Some(after)
                } else {
                    if saved.object.is_none() || current.is_none() {
                        return None;
                    }
                    None
                };
                rows.push(SavedRow {
                    index: saved.index,
                    object: current.clone(),
                    order: forward_order,
                });
                *current = saved.object.clone();
            }
            let mut tracks = Vec::with_capacity(old.tracks.len());
            for (id, before) in &old.tracks {
                let after = track_overlay
                    .entry(*id)
                    .or_insert_with(|| self.track(*id).cloned());
                let Some(index) = before
                    .as_ref()
                    .or(after.as_ref())
                    .map(|track| track.object_index as usize)
                else {
                    if !local_track(before.as_ref()) || !local_track(after.as_ref()) {
                        return None;
                    }
                    tracks.push((*id, after.clone()));
                    *after = before.clone();
                    continue;
                };
                let physical = self.objects.get(index)?;
                let before_object = old
                    .rows
                    .iter()
                    .find(|row| row.index as usize == index)
                    .and_then(|row| row.object.as_ref())
                    .or_else(|| physical.live.then_some(physical));
                if !local_track_for_object(before.as_ref(), before_object)
                    || !local_track_for_object(after.as_ref(), Some(physical))
                {
                    return None;
                }
                if let Some(index) = before
                    .as_ref()
                    .or(after.as_ref())
                    .map(|track| track.object_index)
                {
                    let physical = self
                        .objects
                        .get(index as usize)
                        .filter(|object| object.live);
                    let before_object = row_overlay.get(&index).map_or(physical, Option::as_ref);
                    let after_object = after_objects
                        .get(&index)
                        .map_or(before_object, Option::as_ref);
                    if before
                        .as_ref()
                        .is_some_and(|track| !local_effect_track(track, before_object))
                        || after
                            .as_ref()
                            .is_some_and(|track| !local_effect_track(track, after_object))
                    {
                        return None;
                    }
                }
                tracks.push((*id, after.clone()));
                *after = before.clone();
            }
            output.push(CompiledReplayRevision {
                rows,
                inset_2d_view: None,
                tracks,
                channels: old.channels.clone(),
                camera_motion_payloads: old.camera_motion_payloads,
                path_motion_commands: old.path_motion_commands,
                geometry_payload_bytes: old.geometry_payload_bytes,
                effect_payload_bytes: old.effect_payload_bytes,
                composed_payload_bytes: old.composed_payload_bytes,
            });
        }
        output.reverse();
        Some(output)
    }
}

#[cfg(test)]
mod camera_prefix_tests {
    use super::*;
    use crate::{CompiledObject, CompiledSpatialDrawKind, CompiledSpatialState};
    use noon_core::{
        GeometryRef, ManimCamera3DProfile, SemanticSpatialCompositionDomain,
        SemanticSpatialMaterial, SemanticVec3, SemanticWorldTransform3D, Style, Transform2D,
        WorldTransformTrackEndpoint,
    };

    fn object(camera: bool, point_light: bool) -> CompiledObject {
        let mut object = CompiledObject::new(
            noon_core::ObjectId::new(0),
            GeometryRef::circle(0.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        let profile = ManimCamera3DProfile {
            phi: 0.6,
            theta: -1.2,
            gamma: 0.0,
            focal_distance: 5.0,
            zoom: 1.0,
            frame_height: 8.0,
            frame_center: SemanticVec3::ZERO,
        };
        let camera_pose = profile.camera(0.1, 100.0).unwrap();
        object.spatial = Some(Box::new(CompiledSpatialState {
            world: SemanticWorldTransform3D::new(
                camera_pose.position,
                camera_pose.orientation,
                SemanticVec3::new(1.0, 1.0, 1.0),
            )
            .unwrap(),
            camera_projection: camera.then(|| {
                profile
                    .camera(0.1, 100.0)
                    .expect("test camera profile is valid")
                    .projection
            }),
            camera_profile: camera.then_some(profile),
            camera_motions: None,
            material: SemanticSpatialMaterial::Unlit,
            point_light,
            composition_domain: SemanticSpatialCompositionDomain::World,
            draw_kind: CompiledSpatialDrawKind::Planar,
            spatial_anchor_family: None,
            fixed_orientation_center: None,
            cairo_path_appearance: None,
        }));
        object
    }

    #[test]
    fn fixed_frame_planar_tracks_preserve_the_spatial_role() {
        use noon_core::SemanticSpatialCompositionDomain;

        let mut caption = object(false, false);
        caption.spatial.as_mut().unwrap().composition_domain =
            SemanticSpatialCompositionDomain::FixedFrame;
        assert!(local_object(&caption, &caption));
        assert!(local_channel_for_objects(
            Property::Opacity,
            &caption,
            &caption,
        ));

        let mut world = caption.clone();
        world.spatial.as_mut().unwrap().composition_domain =
            SemanticSpatialCompositionDomain::World;
        assert!(!local_object(&caption, &world));
        assert!(!local_channel_for_objects(
            Property::Opacity,
            &caption,
            &world
        ));
    }

    #[test]
    fn spatial_suffix_predicate_admits_world_objects_without_broadening_camera_roles() {
        let camera = object(true, false);
        let mesh = object(false, false);
        let light = object(false, true);
        assert!(camera_owner(&camera));
        assert!(!camera_owner(&mesh));
        assert!(!camera_owner(&light));
        assert!(local_object(&camera, &camera));
        assert!(world_spatial_owner(&mesh));
        assert!(world_spatial_owner(&light));
        assert!(local_object(&mesh, &mesh));
        assert!(local_object(&light, &light));
        let mut removed_mesh = mesh.clone();
        removed_mesh.live = false;
        assert!(local_object(&mesh, &removed_mesh));
        let mut changed_material = mesh.clone();
        changed_material.spatial.as_deref_mut().unwrap().material =
            SemanticSpatialMaterial::CairoSurface;
        assert!(!same_world_spatial_owner(&mesh, &changed_material));

        let mut anchored = mesh.clone();
        anchored.spatial.as_deref_mut().unwrap().composition_domain =
            SemanticSpatialCompositionDomain::FixedOrientation;
        assert!(!world_spatial_owner(&anchored));
        let mut cairo_path = mesh.clone();
        cairo_path
            .spatial
            .as_deref_mut()
            .unwrap()
            .cairo_path_appearance = Some(Box::new(crate::CompiledCairoPathAppearance {
            sheen_factor: 0.5,
            gradient_direction: None,
            world_family_bounds: None,
        }));
        assert!(!world_spatial_owner(&cairo_path));
        assert!(!local_object(&anchored, &anchored));
        assert!(!local_object(&cairo_path, &cairo_path));

        let camera_track = CompiledTrack {
            id: TrackId::new(1),
            object_index: 0,
            property: Property::WorldTransform,
            values: TrackValues::WorldTransform {
                from: WorldTransformTrackEndpoint::from_world(SemanticWorldTransform3D::IDENTITY),
                to: WorldTransformTrackEndpoint::from_world(SemanticWorldTransform3D::IDENTITY),
            },
            timing: noon_core::TrackTiming::new(0.0, 1.0, noon_core::RateFunction::Linear),
            time_map: noon_core::CompositionTimeMap::identity(),
            transform_geometry_plan: None,
            reconciled: false,
        };
        assert!(local_track_for_object(Some(&camera_track), Some(&camera)));
        assert!(local_track_for_object(Some(&camera_track), Some(&mesh)));
        assert!(local_track_for_object(Some(&camera_track), Some(&light)));

        let mut fill = camera_track.clone();
        fill.property = Property::Fill;
        fill.values = TrackValues::Color {
            from: Some(noon_core::Color::WHITE),
            to: Some(noon_core::Color::RED),
        };
        assert!(!local_track_for_object(Some(&fill), Some(&mesh)));
        assert!(!local_track_for_object(Some(&fill), Some(&light)));
        assert!(!local_channel_for_objects(Property::Fill, &light, &light));
        assert!(!local_track_for_object(
            Some(&camera_track),
            Some(&anchored)
        ));
        assert!(!local_track_for_object(
            Some(&camera_track),
            Some(&cairo_path)
        ));
    }

    #[test]
    fn camera_motion_entries_stay_charged_in_forward_revisions() {
        let id = noon_core::ObjectId::new(0);
        let mut camera = object(true, false);
        camera.id = id;
        let spatial = camera.spatial.as_deref().unwrap();
        let profile = spatial.camera_profile.unwrap();
        let first = noon_core::CameraAngularMotion::new(
            profile,
            noon_core::CameraRotationAxis::Theta,
            0.1,
            0.0,
            Some(0.5),
            0.1,
            100.0,
        )
        .unwrap();
        let second = noon_core::CameraAngularMotion::new(
            profile,
            noon_core::CameraRotationAxis::Theta,
            0.1,
            0.5,
            Some(1.0),
            0.1,
            100.0,
        )
        .unwrap();
        camera.spatial.as_deref_mut().unwrap().camera_motions = Some(std::sync::Arc::from([first]));
        let mut compiled = CompiledScene::compile_objects(vec![camera.clone()], &[]).unwrap();
        let mut next_spatial = camera.spatial.as_deref().unwrap().clone();
        next_spatial.camera_motions = Some(std::sync::Arc::from([first, second]));
        let patch = crate::ExecutionPatch::SetSpatialState {
            object: id,
            base_transform: camera.base_transform,
            spatial: Some(next_spatial),
        };
        let inverse = compiled.prepare_replay_revision(&patch).unwrap();
        compiled.apply_execution_patch(&patch).unwrap();

        assert_eq!(inverse.camera_motion_payloads, 3);
        assert!(compiled.supports_prefix_revision(&inverse));
        let forward = compiled.forward_prefix_revisions(&[&inverse]).unwrap();
        assert_eq!(forward[0].camera_motion_payloads, 3);
        assert_eq!(forward[0].retention_cost(), inverse.retention_cost());
    }
}

#[cfg(test)]
mod effect_profile_tests {
    use super::*;
    use crate::{CompiledEffect, CompiledObject};
    use noon_core::{
        Blur, CompositionTimeMap, EffectDefinition, EffectTrackEndBehavior, EffectTrackValue,
        GeometryRef, Glow, NoiseDissolve, ObjectId, RateFunction, SemanticNodeId,
        ShaderDependencies, ShaderEffect, ShaderParameterDefinition, ShaderParameterType,
        ShaderProfile, ShaderSchema, ShaderUnit, ShaderValue, Style, TrackDefinition, TrackTiming,
        TrackValues, Transform2D, WgslEffectProgram,
    };
    use std::sync::Arc;

    fn effect_track(
        property: Property,
        attachment: SemanticNodeId,
        from: EffectTrackValue,
        to: EffectTrackValue,
    ) -> CompiledTrack {
        CompiledTrack {
            id: TrackId::new(0),
            object_index: 0,
            property,
            values: TrackValues::Effect {
                attachment,
                from,
                to,
                end_behavior: EffectTrackEndBehavior::Sample,
            },
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
            transform_geometry_plan: None,
            reconciled: false,
        }
    }

    fn shader_program(authored_time: bool, seed: bool) -> WgslEffectProgram {
        let mut color = String::from("input.color.rgb * p.phase");
        if authored_time {
            color.push_str(" + vec3<f32>(input.time)");
        }
        if seed {
            color.push_str(" + vec3<f32>(f32(input.seed))");
        }
        WgslEffectProgram::prepare(
            ShaderSchema {
                profile: ShaderProfile::PaintedPointwiseV1,
                dependencies: ShaderDependencies {
                    coordinates: noon_core::ShaderCoordinates::LocalNormalized,
                    authored_time,
                    seed,
                },
                parameters: vec![ShaderParameterDefinition {
                    name: Arc::from("phase"),
                    kind: ShaderParameterType::Scalar {
                        range: 0.0..=1.0,
                        unit: ShaderUnit::Unitless,
                    },
                    default: ShaderValue::Scalar(0.0),
                }]
                .into_boxed_slice(),
            },
            format!("fn shade(input: NoonShaderInput, p: NoonShaderParameters) -> vec4<f32> {{ return vec4<f32>({color}, 1.0); }}"),
        )
        .unwrap()
    }

    fn shader_track(
        attachment: SemanticNodeId,
        parameter: u8,
        from: ShaderValue,
        to: ShaderValue,
    ) -> CompiledTrack {
        effect_track(
            Property::EffectShader(parameter),
            attachment,
            EffectTrackValue::Shader {
                parameter,
                value: from,
            },
            EffectTrackValue::Shader {
                parameter,
                value: to,
            },
        )
    }

    #[test]
    fn effect_tracks_are_limited_to_the_matching_profile_attachment() {
        let blur = SemanticNodeId::new(7, 1);
        let glow = SemanticNodeId::new(8, 1);
        let visibility = SemanticNodeId::new(9, 1);
        let mut object = CompiledObject::new(
            ObjectId::new(0),
            GeometryRef::circle(0.5),
            Transform2D::IDENTITY,
            Style::default(),
        );
        object.effects = Some(Arc::new(
            CompiledEffectStack::new_with_visibility(
                [
                    CompiledEffect {
                        attachment: blur,
                        definition: EffectDefinition::Blur(Blur::default()),
                    },
                    CompiledEffect {
                        attachment: glow,
                        definition: EffectDefinition::Glow(Glow::default()),
                    },
                    CompiledEffect {
                        attachment: visibility,
                        definition: EffectDefinition::NoiseDissolve(NoiseDissolve::default()),
                    },
                ],
                Some(visibility),
            )
            .unwrap(),
        ));

        assert!(local_effect_track(
            &effect_track(
                Property::EffectRadius,
                blur,
                EffectTrackValue::Radius(Blur::default().radius()),
                EffectTrackValue::Radius(Blur::default().radius()),
            ),
            Some(&object),
        ));
        assert!(local_effect_track(
            &effect_track(
                Property::EffectIntensity,
                glow,
                EffectTrackValue::Intensity(0.0),
                EffectTrackValue::Intensity(1.0),
            ),
            Some(&object),
        ));
        assert!(local_effect_track(
            &effect_track(
                Property::EffectProgress,
                visibility,
                EffectTrackValue::Progress(0.0),
                EffectTrackValue::Progress(1.0),
            ),
            Some(&object),
        ));
        assert!(!local_effect_track(
            &effect_track(
                Property::EffectIntensity,
                blur,
                EffectTrackValue::Intensity(0.0),
                EffectTrackValue::Intensity(1.0),
            ),
            Some(&object),
        ));
        assert!(!local_effect_track(
            &effect_track(
                Property::EffectProgress,
                glow,
                EffectTrackValue::Progress(0.0),
                EffectTrackValue::Progress(1.0),
            ),
            Some(&object),
        ));
    }

    #[test]
    fn shader_history_retains_one_typed_parameter_track_and_rejects_mismatches() {
        let program = shader_program(false, false);
        let key = program.parameter("phase").unwrap();
        let before_shader = ShaderEffect::new(program.clone());
        let after_shader = before_shader
            .with_parameter(&key, ShaderValue::Scalar(1.0))
            .unwrap();
        let attachment = SemanticNodeId::new(20, 1);
        let effect = |shader| CompiledEffect {
            attachment,
            definition: EffectDefinition::Shader(shader),
        };
        let before_stack = CompiledEffectStack::new([effect(before_shader.clone())]).unwrap();
        let after_stack = CompiledEffectStack::new([effect(after_shader.clone())]).unwrap();
        let valid_track = shader_track(
            attachment,
            0,
            ShaderValue::Scalar(0.0),
            ShaderValue::Scalar(1.0),
        );
        let mut before_object = CompiledObject::new(
            ObjectId::new(0),
            GeometryRef::rectangle(2.0, 1.0),
            Transform2D::IDENTITY,
            Style::default(),
        );
        before_object.effects = Some(Arc::new(before_stack));
        let mut after_object = before_object.clone();
        after_object.effects = Some(Arc::new(after_stack));

        assert!(local_effect_stack(after_object.effects.as_deref().unwrap()));
        assert!(local_effect_track(&valid_track, Some(&before_object)));
        let middle = match &valid_track.values {
            TrackValues::Effect { from, to, .. } => from.sample_value(*to, 0.5).unwrap(),
            _ => unreachable!(),
        };
        assert_eq!(
            middle,
            EffectTrackValue::Shader {
                parameter: 0,
                value: ShaderValue::Scalar(0.5),
            }
        );

        assert!(!local_effect_track(
            &shader_track(
                SemanticNodeId::new(21, 1),
                0,
                ShaderValue::Scalar(0.0),
                ShaderValue::Scalar(1.0)
            ),
            Some(&before_object),
        ));
        assert!(!local_effect_track(
            &shader_track(
                attachment,
                0,
                ShaderValue::Color(noon_core::Color::WHITE),
                ShaderValue::Color(noon_core::Color::BLACK)
            ),
            Some(&before_object),
        ));
        let mixed = CompiledEffectStack::new([
            effect(before_shader.clone()),
            CompiledEffect {
                attachment: SemanticNodeId::new(22, 1),
                definition: EffectDefinition::Glow(Glow::default()),
            },
        ])
        .unwrap();
        assert!(!local_effect_stack(&mixed));

        for dependencies in [(true, false), (false, true)] {
            assert!(!local_effect_stack(
                &CompiledEffectStack::new([CompiledEffect {
                    attachment,
                    definition: EffectDefinition::Shader(ShaderEffect::new(shader_program(
                        dependencies.0,
                        dependencies.1
                    ),)),
                }])
                .unwrap(),
            ));
        }

        // The same immutable shader stack and track must survive a saved suffix
        // and reconstruct its forward row without observing mutable source state.
        let track_id = TrackId::new(5);
        let mut old_object = before_object.clone();
        old_object.id = ObjectId::new(0);
        let source_track = TrackDefinition {
            id: track_id,
            object: ObjectId::new(0),
            property: Property::EffectShader(0),
            values: valid_track.values.clone(),
            timing: TrackTiming::new(0.0, 1.0, RateFunction::Linear),
            time_map: CompositionTimeMap::identity(),
        };
        let scene =
            CompiledScene::compile_objects(vec![after_object.clone()], &[source_track]).unwrap();
        let mut old = CompiledReplayRevision {
            rows: vec![SavedRow {
                index: 0,
                object: Some(old_object),
                order: None,
            }],
            inset_2d_view: None,
            channels: vec![crate::CompiledChannelKey::effect(
                0,
                Property::EffectShader(0),
                attachment,
            )],
            tracks: vec![(track_id, None)],
            camera_motion_payloads: 0,
            path_motion_commands: 0,
            geometry_payload_bytes: 0,
            effect_payload_bytes: 0,
            composed_payload_bytes: 0,
        };
        scene.charge_prefix_revision_geometry(&mut old).unwrap();
        assert!(old.effect_payload_bytes >= 2 * program.module().len());
        assert!(scene.supports_prefix_revision(&old));
        let forward = scene.forward_prefix_revisions(&[&old]).unwrap();
        assert_eq!(forward.len(), 1);
        let forwarded = forward[0].rows[0].object.as_ref().unwrap();
        let forwarded_shader = forwarded.effects.as_ref().unwrap().get(attachment).unwrap();
        assert_eq!(
            forwarded_shader.definition.as_shader().unwrap().values(),
            &[ShaderValue::Scalar(1.0)],
        );
        assert!(forward[0].tracks[0].1.is_some());
    }
}
