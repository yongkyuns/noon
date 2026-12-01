//! Read-only observation of one target in the currently presented execution frame.

use noon_core::{GeometryRef, ObjectId, SemanticNodeId, SemanticStore, SourceSite};

use super::{ExecutionSession, PointerFrameSnapshot};

#[derive(Debug)]
pub struct SceneInspection {
    pub object: SemanticNodeId,
    pub group: Option<SemanticNodeId>,
    pub kind: &'static str,
    pub source: Option<SourceSite>,
    pub group_source: Option<SourceSite>,
    pub bounds: Option<([f64; 3], [f64; 3])>,
    pub spatial: bool,
    pub position: [f64; 3],
    pub visible: bool,
    pub text_crosses_frame: bool,
    pub opacity: f32,
    pub stroke_width: f32,
    pub reveal: f32,
    pub driven: bool,
    pub timeline_properties: Vec<noon_core::Property>,
}

impl ExecutionSession {
    pub fn inspect_scene_object(
        &self,
        displayed: &PointerFrameSnapshot,
        object: ObjectId,
        source: &SemanticStore,
    ) -> Option<SceneInspection> {
        displayed
            .validate_presentation(self, displayed.view())
            .ok()?;
        let id = self.interaction_semantic_object_id(object)?;
        let index = self.runtime.frame_index_for_object(object)?;
        let frame = self.frame();
        let row = &frame.objects[index];
        let world = row.world_transform().filter(|_| {
            row.spatial
                .as_deref()
                .is_some_and(|state| state.draw_kind.is_mesh())
        });
        let visible = frame.is_drawable(index) && row.style.opacity > 0.0 && row.appearance > 0.0;
        let reveal = frame.reveal(index);
        let mut text_crosses_frame = false;
        let (position, bounds) = if let Some(world) = world {
            let (min, max) = self.viewer_spatial_bounds(index, world);
            let xyz = |p: noon_core::SemanticVec3| [p.x, p.y, p.z];
            (xyz(world.translation), Some((xyz(min), xyz(max))))
        } else {
            let xy = |p: noon_core::Vec2| [f64::from(p.x), f64::from(p.y), 0.0];
            let bounds = self.runtime.effective_object_bounds(object);
            if let Some(bounds) = bounds.filter(|_| {
                visible
                    && reveal >= 1.0
                    && row.content.text().is_some()
                    && self.camera_3d().is_ok_and(|camera| camera.is_none())
            }) {
                let view = displayed.view();
                let size = view.viewport();
                let camera = view.camera();
                // Allow one logical pixel so rounding at the edge does not flag the text.
                let pixel = camera.height / size.y;
                text_crosses_frame =
                    camera
                        .viewport_bounds(size.x / size.y)
                        .is_some_and(|viewport| {
                            viewport.min.x - bounds.min.x > pixel
                                || viewport.min.y - bounds.min.y > pixel
                                || bounds.max.x - viewport.max.x > pixel
                                || bounds.max.y - viewport.max.y > pixel
                        });
            }
            (
                xy(frame.render_transform(index).translation),
                bounds.map(|bounds| (xy(bounds.min), xy(bounds.max))),
            )
        };
        let kind = match row.content.geometry() {
            Some(GeometryRef::Circle { .. }) => "Circle",
            Some(GeometryRef::Rectangle { .. }) => "Rectangle",
            Some(GeometryRef::Line { .. }) => "Line",
            Some(_) if world.is_some() => "Mesh",
            Some(_) => "Path",
            None if row.content.text().is_some() => "Text",
            None if row.content.image().is_some() => "Image",
            None => "Object",
        };
        let group = self.runtime.viewer_group(object);
        let mut timeline_properties: Vec<_> = self
            .runtime
            .object_timeline_properties(index as u32)
            .collect();
        timeline_properties.dedup();
        Some(SceneInspection {
            object: id,
            group,
            kind,
            source: source.source_site(id),
            group_source: group.and_then(|id| source.source_site(id)),
            bounds,
            spatial: world.is_some(),
            position,
            visible,
            text_crosses_frame,
            opacity: row.style.opacity * row.appearance,
            stroke_width: row.style.stroke_width,
            reveal,
            driven: self.runtime.object_has_effective_driver(object),
            timeline_properties,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RateFunction, Scene, SemanticVec3, Vec2};

    #[test]
    fn inspection_links_the_selected_frame_and_rejects_earlier_receipts() {
        let mut scene = Scene::new();
        let circle = scene.circle(0.5).unwrap();
        let group = scene.family(&[(&circle).into()]).unwrap();
        scene.add_many(&[(&group).into()]).unwrap();
        scene
            .integration_store()
            .borrow_mut()
            .record_source_site(circle.node_id(), 7, 10)
            .unwrap();
        let tracker = scene.value_tracker(0.0).unwrap();
        let position = scene
            .position_from_tracker(
                &tracker,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::ZERO,
            )
            .unwrap();
        scene.bind_position(&circle, &position).unwrap();
        scene
            .play_value(&tracker, 4.0)
            .rate_func(RateFunction::Linear)
            .run_time(2.0)
            .unwrap();
        let source = scene.integration_store().borrow();
        let mut session = scene.execution_session().unwrap();
        let object = session
            .interaction_execution_object_id(circle.node_id())
            .unwrap();
        let capture = |session: &ExecutionSession| {
            let view = session
                .inspection_pointer_view(1, Vec2::new(800.0, 450.0))
                .unwrap();
            session.capture_pointer_frame(view).unwrap()
        };
        let initial = capture(&session);
        let start = session
            .inspect_scene_object(&initial, object, &source)
            .unwrap();
        assert_eq!(start.position, [0.0, 0.0, 0.0]);
        assert_eq!(start.group, Some(group.node_id()));
        assert_eq!(start.source.unwrap().caller_line.unwrap().get(), 10);
        assert!(start.visible);
        assert!(!start.text_crosses_frame);
        session.seek(1.0).unwrap();
        assert!(session
            .inspect_scene_object(&initial, object, &source)
            .is_none());
        let middle = session
            .inspect_scene_object(&capture(&session), object, &source)
            .unwrap();
        assert_eq!(middle.position, [2.0, 0.0, 0.0]);
        assert!((middle.bounds.unwrap().0[0] - start.bounds.unwrap().0[0] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn text_clipping_uses_the_paused_frame_and_its_viewport() {
        let mut scene = Scene::new();
        let text = scene.text("A label").unwrap();
        scene.add_many(&[(&text).into()]).unwrap();
        let tracker = scene.value_tracker(0.0).unwrap();
        let position = scene
            .position_from_tracker(
                &tracker,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::ZERO,
            )
            .unwrap();
        scene.bind_position(&text, &position).unwrap();
        scene
            .play_value(&tracker, 10.0)
            .rate_func(RateFunction::Linear)
            .run_time(2.0)
            .unwrap();
        let source = scene.integration_store().borrow();
        let mut session = scene.execution_session().unwrap();
        let object = session
            .interaction_execution_object_id(text.node_id())
            .unwrap();
        let clips = |session: &ExecutionSession, width| {
            let view = session
                .inspection_pointer_view(1, Vec2::new(width, 450.0))
                .unwrap();
            let frame = session.capture_pointer_frame(view).unwrap();
            session
                .inspect_scene_object(&frame, object, &source)
                .unwrap()
                .text_crosses_frame
        };
        assert!(!clips(&session, 450.0));
        session.seek(1.0).unwrap();
        assert!(clips(&session, 450.0));
        assert!(!clips(&session, 1000.0));
        session.seek(0.0).unwrap();
        assert!(!clips(&session, 450.0));
    }
}
