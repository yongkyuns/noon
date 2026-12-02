//! Read-only observation of one target in the currently presented execution frame.

use noon_core::{
    GeometryRef, ObjectId, Rect, SemanticNodeId, SemanticStore, SourceSite, TextResourceLookup,
    TextSourceKind, Vec2,
};

use super::{ExecutionSession, PlanarPickFrame, PointerFrameSnapshot};

const SMALL_TEXT_PX: f64 = 12.0;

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
    pub small_text_px: Option<f64>,
    pub text_crosses_frame: bool,
    pub overlapping_text: Option<(SemanticNodeId, Option<SourceSite>)>,
    pub text_occlusion: Option<TextOcclusion>,
    pub opacity: f32,
    pub stroke_width: f32,
    pub reveal: f32,
    pub driven: bool,
    pub timeline_properties: Vec<noon_core::Property>,
}

#[derive(Debug)]
pub struct TextOcclusion {
    pub other: SemanticNodeId,
    pub source: Option<SourceSite>,
    pub rectangle_selected: bool,
    pub fully_covered: bool,
}

fn clip_bounds(bounds: Rect, clip: Rect) -> Rect {
    Rect {
        min: Vec2::new(bounds.min.x.max(clip.min.x), bounds.min.y.max(clip.min.y)),
        max: Vec2::new(bounds.max.x.min(clip.max.x), bounds.max.y.min(clip.max.y)),
    }
}

impl ExecutionSession {
    fn opaque_rectangle_bounds(&self, index: usize, pixel: f32) -> Option<Rect> {
        let frame = self.frame();
        let row = &frame.objects[index];
        let Some(GeometryRef::Rectangle { size }) = frame.render_geometry(index) else {
            return None;
        };
        let transform = frame.render_transform(index);
        if Some(row.id) == self.camera_object
            || !frame.is_drawable(index)
            || frame.reveal(index) != 1.0
            || frame.morph(index) != 0.0
            || row.appearance != 1.0
            || row.style.opacity != 1.0
            || !row.style.fill.is_some_and(|fill| fill.alpha == 1.0)
            || row.fill_paint.is_some()
            || row.effects.is_some()
            || row.spatial.is_some()
            || transform.rotation != 0.0
        {
            return None;
        }
        // Use the solid fill, excluding strokes and the antialiased edge.
        let half = Vec2::new(
            (size.x * (transform.scale.x * 0.5)).abs() - pixel,
            (size.y * (transform.scale.y * 0.5)).abs() - pixel,
        );
        (half.x.is_finite() && half.y.is_finite() && half.x > 0.0 && half.y > 0.0)
            .then(|| Rect::new(transform.translation - half, transform.translation + half))
    }

    fn inspect_text_occlusion(
        &self,
        index: usize,
        bounds: Rect,
        viewport: Rect,
        pixel: f32,
        planar: &PlanarPickFrame,
        source: &SemanticStore,
    ) -> Option<TextOcclusion> {
        let frame = self.frame();
        let rectangle = if frame.text(index).is_some() {
            None
        } else {
            Some(self.opaque_rectangle_bounds(index, pixel)?)
        };
        let rank = self.runtime.painter_rank(index)?;
        planar.find_overlapping(
            clip_bounds(rectangle.unwrap_or(bounds), viewport),
            pixel,
            |other| {
                let candidate = self.runtime.frame_index_for_object(other)?;
                let other_rank = self.runtime.painter_rank(candidate)?;
                let (text, cover) = if let Some(rectangle) = rectangle {
                    if other_rank >= rank
                        || frame.text(candidate).is_none()
                        || !super::picking::viewer_row_visible(frame, candidate)
                        || frame.reveal(candidate) < 1.0
                    {
                        return None;
                    }
                    (self.runtime.effective_object_bounds(other)?, rectangle)
                } else {
                    if other_rank <= rank {
                        return None;
                    }
                    (bounds, self.opaque_rectangle_bounds(candidate, pixel)?)
                };
                let visible_text = clip_bounds(text, viewport);
                let covered = clip_bounds(visible_text, cover);
                if covered.width() <= pixel || covered.height() <= pixel {
                    return None;
                }
                let id = self.interaction_semantic_object_id(other)?;
                Some(TextOcclusion {
                    other: id,
                    source: source.source_site(id),
                    rectangle_selected: rectangle.is_some(),
                    fully_covered: covered == visible_text,
                })
            },
        )
    }

    fn small_text_px(&self, index: usize, world_per_px: f32) -> Option<f64> {
        let frame = self.frame();
        let text = self.text_resources().get(frame.text(index)?)?;
        if !matches!(text.kind, TextSourceKind::Plain | TextSourceKind::Markup) {
            return None;
        }
        // Native text runs share the authored font size. Project the local em
        // height through the current object transform and the logical viewport.
        let run = text.runs.first()?;
        let scale = frame.render_transform(index).scale;
        let height =
            (run.transform.xy * f64::from(scale.x)).hypot(run.transform.yy * f64::from(scale.y));
        let px = run.font_size * height / f64::from(world_per_px);
        (px > 0.0 && px < SMALL_TEXT_PX).then_some(px)
    }

    /// Observe a current selection. The optional planar pick root must be the
    /// one retained by the host for the same displayed picture.
    pub fn inspect_scene_object(
        &self,
        displayed: &PointerFrameSnapshot,
        object: ObjectId,
        source: &SemanticStore,
        planar: Option<&PlanarPickFrame>,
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
        let mut small_text_px = None;
        let mut text_crosses_frame = false;
        let mut overlapping_text = None;
        let mut text_occlusion = None;
        let (position, bounds) = if let Some(world) = world {
            let (min, max) = self.viewer_spatial_bounds(index, world);
            let xyz = |p: noon_core::SemanticVec3| [p.x, p.y, p.z];
            (xyz(world.translation), Some((xyz(min), xyz(max))))
        } else {
            let xy = |p: noon_core::Vec2| [f64::from(p.x), f64::from(p.y), 0.0];
            let bounds = self.runtime.effective_object_bounds(object);
            let is_text = frame.text(index).is_some();
            if let Some(bounds) = bounds.filter(|_| {
                visible
                    && reveal >= 1.0
                    && (is_text
                        || matches!(
                            frame.render_geometry(index),
                            Some(GeometryRef::Rectangle { .. })
                        ))
                    && self.camera_3d().is_ok_and(|camera| camera.is_none())
            }) {
                let view = displayed.view();
                let size = view.viewport();
                let camera = view.camera();
                // Allow one logical pixel so rounding at the edge does not flag the text.
                let pixel = camera.height / size.y;
                if let Some(viewport) = camera.viewport_bounds(size.x / size.y) {
                    if is_text {
                        text_crosses_frame = viewport.min.x - bounds.min.x > pixel
                            || viewport.min.y - bounds.min.y > pixel
                            || bounds.max.x - viewport.max.x > pixel
                            || bounds.max.y - viewport.max.y > pixel;
                        let visible_bounds = clip_bounds(bounds, viewport);
                        if visible_bounds.width() > 0.0 && visible_bounds.height() > 0.0 {
                            small_text_px = self.small_text_px(index, pixel);
                        }
                        overlapping_text = planar.and_then(|pick| {
                            pick.find_overlapping(visible_bounds, pixel, |other| {
                                let index = self.runtime.frame_index_for_object(other)?;
                                if other == object
                                    || frame.text(index).is_none()
                                    || !super::picking::viewer_row_visible(frame, index)
                                    || frame.reveal(index) < 1.0
                                {
                                    return None;
                                }
                                let id = self.interaction_semantic_object_id(other)?;
                                Some((id, source.source_site(id)))
                            })
                        });
                    }
                    text_occlusion = planar.and_then(|pick| {
                        self.inspect_text_occlusion(index, bounds, viewport, pixel, pick, source)
                    });
                }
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
            small_text_px,
            text_crosses_frame,
            overlapping_text,
            text_occlusion,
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
            .inspect_scene_object(&initial, object, &source, None)
            .unwrap();
        assert_eq!(start.position, [0.0, 0.0, 0.0]);
        assert_eq!(start.group, Some(group.node_id()));
        assert_eq!(start.source.unwrap().caller_line.unwrap().get(), 10);
        assert!(start.visible);
        assert!(start.small_text_px.is_none());
        assert!(!start.text_crosses_frame);
        session.seek(1.0).unwrap();
        assert!(session
            .inspect_scene_object(&initial, object, &source, None)
            .is_none());
        let middle = session
            .inspect_scene_object(&capture(&session), object, &source, None)
            .unwrap();
        assert_eq!(middle.position, [2.0, 0.0, 0.0]);
        assert!((middle.bounds.unwrap().0[0] - start.bounds.unwrap().0[0] - 2.0).abs() < 1e-6);
    }

    #[cfg(feature = "native-text")]
    #[test]
    fn text_diagnostics_follow_the_paused_frame_and_its_viewport() {
        let mut scene = Scene::new();
        let text = scene
            .text(crate::Text::new("A label").with_font_size(48.0))
            .unwrap();
        let other = scene.text("Other label").unwrap();
        scene.shift(&other, Vec2::new(5.5, 0.0)).unwrap();
        scene.add_many(&[(&text).into(), (&other).into()]).unwrap();
        scene
            .integration_store()
            .borrow_mut()
            .record_source_site(other.node_id(), 12, 0)
            .unwrap();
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
        let inspect = |session: &ExecutionSession, width, height| {
            let view = session
                .inspection_pointer_view(1, Vec2::new(width, height))
                .unwrap();
            let frame = session.capture_pointer_frame(view).unwrap();
            let planar = crate::PlanarPickCache::default().capture(
                &session.resource_publication(),
                true,
                f64::from(view.camera().height) / f64::from(height),
            );
            session
                .inspect_scene_object(&frame, object, &source, Some(&planar))
                .unwrap()
        };
        let first = inspect(&session, 450.0, 450.0);
        assert!(!first.text_crosses_frame);
        assert!(first.overlapping_text.is_none());
        assert!(first.small_text_px.is_none());
        let compact = inspect(&session, 160.0, 90.0);
        assert!((compact.small_text_px.unwrap() - 7.5).abs() < 0.01);
        session.seek(1.0).unwrap();
        let narrow = inspect(&session, 200.0, 450.0);
        assert!(narrow.text_crosses_frame);
        assert!(narrow.overlapping_text.is_none());
        let wide = inspect(&session, 1000.0, 450.0);
        assert!(!wide.text_crosses_frame);
        let (id, site) = wide.overlapping_text.unwrap();
        assert_eq!(id, other.node_id());
        assert_eq!(site.unwrap().line.get(), 12);
        session.seek(0.0).unwrap();
        let back = inspect(&session, 450.0, 450.0);
        assert!(!back.text_crosses_frame);
        assert!(back.overlapping_text.is_none());
    }

    #[cfg(feature = "native-text")]
    #[test]
    fn only_an_opaque_foreground_rectangle_reports_text_coverage() {
        let mut scene = Scene::new();
        let label = scene.text("Hidden label").unwrap();
        let behind = scene.rectangle(6.0, 1.5).unwrap();
        let translucent = scene.rectangle(6.0, 1.5).unwrap();
        let cover = scene.rectangle(6.0, 1.5).unwrap();
        for rectangle in [&behind, &translucent, &cover] {
            scene
                .set_fill(rectangle, noon_core::Color::WHITE, 1.0)
                .unwrap();
        }
        scene.set_fill_opacity(&translucent, 0.5).unwrap();
        scene
            .add_many(&[
                (&label).into(),
                (&behind).into(),
                (&translucent).into(),
                (&cover).into(),
            ])
            .unwrap();
        behind.set_z_index(-1.0).unwrap();
        scene
            .integration_store()
            .borrow_mut()
            .record_source_site(label.node_id(), 4, 0)
            .unwrap();
        let tracker = scene.value_tracker(-7.0).unwrap();
        let position = scene
            .position_from_tracker(
                &tracker,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::ZERO,
            )
            .unwrap();
        scene.bind_position(&cover, &position).unwrap();
        scene
            .play_value(&tracker, 0.0)
            .rate_func(RateFunction::Linear)
            .run_time(2.0)
            .unwrap();
        let source = scene.integration_store().borrow();
        let mut session = scene.execution_session().unwrap();
        let inspect = |session: &ExecutionSession, node| {
            let view = session
                .inspection_pointer_view(1, Vec2::new(800.0, 450.0))
                .unwrap();
            let displayed = session.capture_pointer_frame(view).unwrap();
            let planar = crate::PlanarPickCache::default().capture(
                &session.resource_publication(),
                true,
                f64::from(view.camera().height) / 450.0,
            );
            let object = session.interaction_execution_object_id(node).unwrap();
            session
                .inspect_scene_object(&displayed, object, &source, Some(&planar))
                .unwrap()
                .text_occlusion
        };
        assert!(inspect(&session, label.node_id()).is_none());
        assert!(inspect(&session, behind.node_id()).is_none());
        assert!(inspect(&session, translucent.node_id()).is_none());
        session.seek(1.0).unwrap();
        let partial = inspect(&session, label.node_id()).unwrap();
        assert_eq!(partial.other, cover.node_id());
        assert!(!partial.rectangle_selected && !partial.fully_covered);
        session.seek(2.0).unwrap();
        let hidden = inspect(&session, cover.node_id()).unwrap();
        assert_eq!(hidden.other, label.node_id());
        assert_eq!(hidden.source.unwrap().line.get(), 4);
        assert!(hidden.rectangle_selected && hidden.fully_covered);
        session.seek(0.0).unwrap();
        assert!(inspect(&session, label.node_id()).is_none());
    }
}
