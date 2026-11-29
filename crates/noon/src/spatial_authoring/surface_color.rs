//! Surface colors are ordinary authored styles. Sampling the axes and cell
//! geometry happens once per edit and never on camera movement or seek.
use super::*;
use crate::{ExecutionSession, ManimThreeDAxesFrame};

#[derive(Clone, Debug)]
pub struct SurfaceColorScale {
    frame: ManimThreeDAxesFrame,
    axis: usize,
    stops: Vec<(f64, Color)>,
}

impl SurfaceColorScale {
    /// An absent pivot list spaces the colors evenly over the selected axis range.
    pub fn new(
        frame: ManimThreeDAxesFrame,
        axis: usize,
        colors: &[Color],
        pivots: Option<&[f64]>,
    ) -> Result<Self, AuthoringError> {
        crate::family_gradient::validate_colors(colors)?;
        let [low, high, _] = frame
            .range(axis)
            .ok_or(AuthoringError::InvalidSurfaceColorScale)?;
        if let Some(values) = pivots {
            if values.len() != colors.len()
                || values.iter().any(|v| !v.is_finite())
                || values
                    .windows(2)
                    .any(|p| p[0] >= p[1] || !(p[1] - p[0]).is_finite())
            {
                return Err(AuthoringError::InvalidSurfaceColorScale);
            }
        }
        let stops = colors
            .iter()
            .enumerate()
            .map(|(i, &color)| {
                let at = pivots.map_or_else(
                    || low + (high - low) * (i as f64 / (colors.len() - 1).max(1) as f64),
                    |p| p[i],
                );
                (at, color)
            })
            .collect();
        Ok(Self { frame, axis, stops })
    }

    fn sample(&self, point: SemanticVec3) -> Result<Color, AuthoringError> {
        let p = self
            .frame
            .p2c(point)
            .ok_or(AuthoringError::NonFiniteGeometry)?;
        let value = [p.x, p.y, p.z][self.axis];
        let right = self.stops.partition_point(|(at, _)| *at <= value);
        if right == 0 || right == self.stops.len() {
            return Ok(self.stops[right.saturating_sub(1)].1);
        }
        let (lo, from) = self.stops[right - 1];
        let (hi, to) = self.stops[right];
        crate::semantic_mobject::interpolate_manim_color(from, to, (value - lo) / (hi - lo))
    }
}

enum Fill<'a> {
    Checkerboard([Color; 2], f64),
    ByValue(&'a SurfaceColorScale),
}

impl SurfaceFamily {
    pub fn set_fill_by_checkerboard(
        &self,
        colors: [Color; 2],
        opacity: f64,
    ) -> Result<(), AuthoringError> {
        self.apply_fill(Fill::Checkerboard(colors, opacity))
    }

    pub fn set_fill_by_value(&self, scale: &SurfaceColorScale) -> Result<(), AuthoringError> {
        self.apply_fill(Fill::ByValue(scale))
    }

    fn apply_fill(&self, fill: Fill<'_>) -> Result<(), AuthoringError> {
        self.prepare_fill(fill, None)?
            .apply(&mut self.family.integration_store().borrow_mut())?;
        Ok(())
    }

    fn prepare_fill(
        &self,
        fill: Fill<'_>,
        session: Option<&ExecutionSession>,
    ) -> Result<SemanticMutationTransaction, AuthoringError> {
        if let Fill::Checkerboard(_, opacity) = fill {
            validate_unit_interval("fill opacity", opacity)?;
        }
        let store = self.family.integration_store().borrow();
        let mut transaction = SemanticMutationTransaction::new();
        for leaf in store.ordered_leaf_nodes(self.family.node_id())? {
            let state = store.semantic_object_state_checked(leaf)?;
            let Some([u, v]) = state.surface_uv_cell() else {
                continue;
            };
            let mesh = validate_surface_leaf(&store, state)?;
            let mut style = state.style.clone();
            let color = match fill {
                Fill::Checkerboard(colors, opacity) => {
                    style.fill_opacity = opacity;
                    colors[(u % 2 + v % 2) % 2]
                }
                Fill::ByValue(scale) => {
                    let (world, sample) =
                        super::surface_mesh::surface_sample(&store, leaf, mesh, session)?;
                    if sample.vertex_count() != 4 {
                        return Err(AuthoringError::NonFiniteGeometry);
                    }
                    let corners = std::array::from_fn(|i| sample.position(i));
                    let point = noon_geometry::surface_perimeter_midpoint(
                        &corners,
                        sample.boundary_controls(),
                        world,
                    )
                    .ok_or(AuthoringError::NonFiniteGeometry)?;
                    let color = scale.sample(point)?;
                    if style.stroke.is_some() {
                        style.stroke = Some(SemanticPaint::Solid(color));
                    }
                    color
                }
            };
            style.fill = Some(SemanticPaint::Solid(color));
            if style != state.style {
                transaction.replace_style(leaf, style);
            }
        }
        Ok(transaction)
    }
}

impl Scene {
    pub fn set_surface_checkerboard(
        &mut self,
        surface: &SurfaceFamily,
        colors: [Color; 2],
        opacity: f64,
    ) -> Result<(), AuthoringError> {
        self.set_surface_fill(surface, Fill::Checkerboard(colors, opacity))
    }

    pub fn set_surface_fill_by_value(
        &mut self,
        surface: &SurfaceFamily,
        scale: &SurfaceColorScale,
    ) -> Result<(), AuthoringError> {
        self.set_surface_fill(surface, Fill::ByValue(scale))
    }

    fn set_surface_fill(
        &mut self,
        surface: &SurfaceFamily,
        fill: Fill<'_>,
    ) -> Result<(), AuthoringError> {
        if !Rc::ptr_eq(self.integration_store(), surface.family.integration_store()) {
            return Err(AuthoringError::ForeignStore);
        }
        let transaction = surface.prepare_fill(fill, self.running_execution())?;
        self.apply_semantic_transaction(transaction).map(|_| ())
    }
}

impl Mobject {
    fn surface_value_paint(
        &self,
        scale: &SurfaceColorScale,
        session: Option<&ExecutionSession>,
    ) -> Result<crate::ImagePaintOptions, AuthoringError> {
        let ([nu, nv], points) = super::surface_mesh::sampled_positions(self.into(), session)?;
        // U increases to the right and V upwards. Raster rows start at the top.
        let mut pixels = Vec::with_capacity(4 * nu * nv);
        for v in (0..nv).rev() {
            for u in 0..nu {
                let a = u * (nv + 1) + v;
                let b = a + nv + 1;
                let corners = [a, b, b + 1, a + 1].map(|i| points[i]);
                let midpoint = noon_geometry::surface_perimeter_midpoint(
                    &corners,
                    None,
                    SemanticWorldTransform3D::IDENTITY,
                )
                .ok_or(AuthoringError::NonFiniteGeometry)?;
                let c = scale.sample(midpoint)?;
                pixels.extend([c.red, c.green, c.blue, c.alpha].map(|x| (255. * x).round() as u8));
            }
        }
        let mut paint = crate::ImagePaintOptions::rgba8(nu as u32, nv as u32, pixels)?;
        paint.set_mapping(
            noon_core::ImageMapping::new(
                noon_core::ImageFit::Stretch,
                [0.5; 2],
                noon_core::ImageAddressMode::Clamp,
                Default::default(),
            )
            .expect("fixed unit UV mapping"),
        );
        paint.set_sampling(noon_core::RasterImageSampling::Nearest);
        Ok(paint)
    }

    pub fn set_surface_fill_by_value(
        &mut self,
        scale: &SurfaceColorScale,
    ) -> Result<(), AuthoringError> {
        self.set_fill_image(self.surface_value_paint(scale, None)?, None)
    }
}

impl Scene {
    pub fn set_mesh_surface_fill_by_value(
        &mut self,
        surface: &Mobject,
        scale: &SurfaceColorScale,
    ) -> Result<(), AuthoringError> {
        self.require_object(surface)?;
        let paint = surface.surface_value_paint(scale, self.running_execution())?;
        self.set_fill_image(surface, paint, None).map(|_| ())
    }
}
