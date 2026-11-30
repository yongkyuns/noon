//! Disposable mesh residency derived from the existing coherent runtime publication.
//! Local changes inspect only dirty execution rows. wgpu retains old buffers for
//! already encoded/submitted work when resource references are dropped here.

mod boundary;
mod cairo;
mod lighting;
mod ordered;
mod texture;
mod transparency;
mod visibility;
mod visibility_atlas;
mod visibility_plan;
use super::layer::Layer;
use super::raster_image_gpu::RasterImageGpuRenderer;
use lighting::{LightBuffer, LightUniform, MAX_POINT_LIGHTS};

use super::spatial_path::{DrawId, SpatialPathError, SpatialPathGpuState};
use super::{create_buffer_with_data, DrawStats};
use bytemuck::{Pod, Zeroable};
use noon_core::{
    GeometryRef, GeometryResource, GeometryResourceHandle, GeometryResourceLookup, MeshResource,
    SemanticCamera3D, SemanticSpatialMaterial, SemanticVec3, SemanticWorldTransform3D,
};
use noon_runtime::{FrameChanges, FrameState, RendererPublication};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    mem::{size_of, size_of_val},
    sync::{Arc, OnceLock},
};

/// Immutable resources from the same installed frame as the spatial rows.
#[derive(Clone, Copy)]
pub struct SpatialResources<'a> {
    pub geometries: &'a dyn GeometryResourceLookup,
    pub texts: &'a dyn noon_core::TextResourceLookup,
    pub fonts: &'a dyn noon_core::FontResourceLookup,
    pub images: Option<&'a dyn noon_core::RasterImageResourceLookup>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpatialUploadStats {
    pub rows_visited: usize,
    pub geometry_bytes: usize,
    pub instance_bytes: usize,
    pub camera_bytes: usize,
    pub light_bytes: usize,
    pub visibility_bytes: usize,
    pub resident_meshes: usize,
    pub resident_instances: usize,
}
impl SpatialUploadStats {
    pub const fn bytes_uploaded(self) -> usize {
        self.geometry_bytes
            + self.instance_bytes
            + self.camera_bytes
            + self.light_bytes
            + self.visibility_bytes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpatialPrepareError {
    MissingCamera,
    MultipleCameras,
    MissingMesh(usize),
    MissingMeshImage(usize),
    InvalidWorld(usize),
    InvalidCamera,
    UnrepresentableVertex,
    TransparentMesh(usize),
    MeshStroke(usize),
    MissingPointLight,
    TooManyPointLights { count: usize, limit: usize },
    PointLitMeshNeedsNormals(usize),
    MissingCairoAppearance(usize),
    SpatialPath(SpatialPathError),
    InvalidMeshMorph(usize),
    InvalidSurfaceReveal(usize),
    BufferLimit,
    StalePublication,
}
impl std::fmt::Display for SpatialPrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid spatial renderer publication: {self:?}")
    }
}
impl std::error::Error for SpatialPrepareError {}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
}
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Instance {
    world: [f32; 16],
    normals: [[f32; 4]; 3],
    color: [f32; 4],
}
#[derive(Debug)]
struct TriangleBuffers {
    vertices: wgpu::Buffer,
    vertex_offset: u64,
    indices: wgpu::Buffer,
    index_count: u32,
}

impl TriangleBuffers {
    fn vertex_slice(&self) -> wgpu::BufferSlice<'_> {
        self.vertices.slice(self.vertex_offset..)
    }
}

#[derive(Debug)]
enum MorphBuffers {
    Triangles(TriangleBuffers),
    Cairo(cairo::ResidentCell),
}
#[derive(Debug)]
struct ResidentMesh {
    visibility_edges: OnceLock<Vec<[[f32; 3]; 2]>>,
    visibility_fan: OnceLock<Vec<SemanticVec3>>,
    triangles: Option<TriangleBuffers>,
    uvs: Option<wgpu::Buffer>,
    users: usize,
    boundary: Option<(wgpu::Buffer, u32)>,
    cairo: Option<wgpu::BindGroup>,
}
#[derive(Debug)]
struct Draw {
    geometry: Arc<MeshResource>,
    bounds: noon_core::MeshBounds3D,
    handle: GeometryResourceHandle,
    instance: usize,
    material: SemanticSpatialMaterial,
    transparent: bool,
    morph: Option<(Arc<noon_core::MeshMorph>, MorphBuffers)>,
    textured: bool,
    reveal_indices: Option<u32>,
    center: SemanticVec3,
    stroke: Option<Instance>,
}
impl Draw {
    fn cairo_morph(&self) -> Option<&cairo::ResidentCell> {
        match &self.morph {
            Some((_, MorphBuffers::Cairo(cell))) => Some(cell),
            _ => None,
        }
    }
}

struct StagedDraw {
    bounds: noon_core::MeshBounds3D,
    handle: GeometryResourceHandle,
    mesh: Arc<MeshResource>,
    instance: Instance,
    material: SemanticSpatialMaterial,
    transparent: bool,
    morph: Option<Arc<noon_core::MeshMorph>>,
    textured: bool,
    reveal_indices: Option<u32>,
    center: SemanticVec3,
    stroke: Option<Instance>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DepthDraw {
    Mesh(usize),
    Path(DrawId),
}

impl DepthDraw {
    fn order_key(self) -> (usize, u32) {
        match self {
            Self::Mesh(row) => (row, 0),
            Self::Path(id) => (id.row, id.item),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct DepthOrderEntry {
    draw: DepthDraw,
    depth: f64,
    painter_rank: u32,
}
#[derive(Debug)]
struct GpuState {
    device: wgpu::Device,
    camera_layout: wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    cairo: Option<cairo::Pipelines>,
    viewport: [u32; 2],
    pipelines: PipelineCache,
    textured: OnceLock<PipelineCache>,
    boundary_metrics: wgpu::Buffer,
    boundary_metrics_value: Option<[f32; 4]>,
    stroke_instances: Option<wgpu::Buffer>,
    stroke_capacity: usize,
    camera: wgpu::Buffer,
    camera_group: wgpu::BindGroup,
    light: LightBuffer,
    instances: wgpu::Buffer,
    instance_capacity: usize,
    depth: wgpu::TextureView,
    depth_msaa: OnceLock<wgpu::TextureView>,
    visibility: [OnceLock<visibility::Targets>; 2],
    atlas: Option<visibility_atlas::Atlas>,
}

#[derive(Debug, Default)]
pub(super) struct SpatialGpuState {
    last_publication: Option<noon_core::PublicationContext>,
    initialized: bool,
    gpu: Option<GpuState>,
    draws: BTreeMap<usize, Draw>,
    cameras: BTreeMap<usize, SemanticCamera3D>,
    lights: BTreeMap<usize, LightUniform>,
    point_lit_draws: usize,
    meshes: HashMap<GeometryResourceHandle, ResidentMesh>,
    mesh_instances: BTreeMap<GeometryResourceHandle, InstanceRanges>,
    depth_ordered_draws: BTreeSet<usize>,
    opaque_cairo_faces: usize,
    material_draws: BTreeSet<usize>,
    opaque_lines: BTreeSet<usize>,
    depth_order: Vec<DepthOrderEntry>,
    batches: Vec<ordered::Batch>,
    visibility_plan: visibility_plan::Plan,
    transparency: transparency::Transparency,
    stroked_draws: BTreeSet<usize>,
    instances: Vec<Instance>,
    free_instances: Vec<usize>,
    camera_matrix: Option<[f32; 16]>,
    viewport: [u32; 2],
    planar_camera: Option<super::Camera2D>,
    paths: SpatialPathGpuState,
}

impl SpatialGpuState {
    pub fn reset_publication_context(&mut self) {
        self.last_publication = None;
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        viewport: [u32; 2],
        publication: &RendererPublication<'_>,
        camera: super::Camera2D,
    ) -> Result<SpatialUploadStats, SpatialPrepareError> {
        self.prepare_with_resources(
            device,
            queue,
            format,
            viewport,
            publication.context(),
            publication.frame(),
            publication.changes(),
            publication.viewer_rows_changed(),
            SpatialResources {
                geometries: publication.geometry_resources(),
                texts: publication.text_resources(),
                fonts: publication.font_resources(),
                images: Some(publication.raster_image_resources()),
            },
            publication.painter_order(),
            camera,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_with_resources(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        viewport: [u32; 2],
        context: noon_core::PublicationContext,
        frame: &FrameState,
        changes: &FrameChanges,
        viewer_rows_changed: bool,
        resources: SpatialResources<'_>,
        painter_order: &[u32],
        camera: super::Camera2D,
    ) -> Result<SpatialUploadStats, SpatialPrepareError> {
        if self
            .last_publication
            .is_some_and(|applied| super::retained_text::publication_is_stale(context, applied))
        {
            return Err(SpatialPrepareError::StalePublication);
        }
        // Native viewer samples can change with authored playback paused.
        // Transport retries continue to ignore already consumed row changes.
        let retry = self.last_publication == Some(context) && !viewer_rows_changed;
        if retry && self.viewport == viewport && self.planar_camera == Some(camera) {
            return Ok(SpatialUploadStats {
                resident_meshes: self.meshes.len(),
                resident_instances: self.draws.len() + self.paths.draw_count(),
                ..Default::default()
            });
        }
        let clean = FrameChanges::default();
        let result = self.prepare_frame(
            device,
            queue,
            format,
            viewport,
            frame,
            if retry { &clean } else { changes },
            resources,
            painter_order,
            camera,
        )?;
        self.last_publication = Some(context);
        self.planar_camera = Some(camera);
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        viewport: [u32; 2],
        frame: &FrameState,
        changes: &FrameChanges,
        resources: SpatialResources<'_>,
        painter_order: &[u32],
        camera: super::Camera2D,
    ) -> Result<SpatialUploadStats, SpatialPrepareError> {
        let full = !self.initialized || changes.is_all();
        let mut indices: BTreeSet<_> = if full {
            (0..frame.objects.len())
                .chain(self.draws.keys().copied())
                .chain(self.paths.draw_indices())
                .chain(self.cameras.keys().copied())
                .chain(self.lights.keys().copied())
                .collect()
        } else {
            changes
                .object_indices()
                .iter()
                .chain(changes.added_indices())
                .chain(changes.removed_indices())
                .copied()
                .collect()
        };
        if changes.has_painter_order_change() {
            indices.extend(self.paths.draw_indices());
            indices.extend(
                frame
                    .objects
                    .iter()
                    .enumerate()
                    .filter_map(|(index, object)| {
                        frame
                            .is_present(index)
                            .then_some(object.spatial.as_deref())
                            .flatten()
                            .filter(|spatial| {
                                spatial.composition_domain
                                    == noon_core::SemanticSpatialCompositionDomain::FixedOrientation
                            })
                            .map(|_| index)
                    }),
            );
        }
        // Stage and validate the planar lane before mesh residency, buffer
        // allocation, or queue writes. Both lanes publish after mesh validation.
        let mut path_plan = self
            .paths
            .plan(
                device,
                frame,
                &indices,
                changes,
                camera,
                painter_order,
                resources.geometries,
                resources.texts,
                resources.fonts,
            )
            .map_err(SpatialPrepareError::SpatialPath)?;
        let mut cameras = self.cameras.clone(); // at most one admitted camera
        let mut lights = std::borrow::Cow::Borrowed(&self.lights);
        let mut staged = Vec::new();
        for &index in &indices {
            cameras.remove(&index);
            if lights.contains_key(&index) {
                lights.to_mut().remove(&index);
            }
            let mut draw = None;
            if let Some(object) = frame.objects.get(index).filter(|_| frame.is_present(index)) {
                if let Some(spatial) = object.spatial.as_deref() {
                    let fixed_orientation = spatial.composition_domain
                        == noon_core::SemanticSpatialCompositionDomain::FixedOrientation;
                    if spatial.fixed_orientation_center.is_some() != fixed_orientation {
                        return Err(SpatialPrepareError::InvalidWorld(index));
                    }
                    if (spatial.point_light || spatial.camera_projection.is_some())
                        && spatial.composition_domain
                            != noon_core::SemanticSpatialCompositionDomain::World
                    {
                        return Err(SpatialPrepareError::InvalidWorld(index));
                    }
                    if fixed_orientation
                        && spatial.draw_kind != noon_compile::CompiledSpatialDrawKind::Planar
                    {
                        return Err(SpatialPrepareError::SpatialPath(
                            SpatialPathError::UnsupportedGeometry,
                        ));
                    }
                    if spatial.draw_kind.is_mesh()
                        && spatial.composition_domain
                            != noon_core::SemanticSpatialCompositionDomain::World
                    {
                        return Err(SpatialPrepareError::InvalidWorld(index));
                    }
                    if spatial.point_light {
                        let color = object
                            .style
                            .fill
                            .ok_or(SpatialPrepareError::InvalidWorld(index))?;
                        let intensity = color.alpha * object.style.opacity * object.appearance;
                        let uniform = LightUniform {
                            position_enabled: [
                                spatial.world.translation.x as f32,
                                spatial.world.translation.y as f32,
                                spatial.world.translation.z as f32,
                                1.0,
                            ],
                            color_intensity: [color.red, color.green, color.blue, intensity],
                        };
                        if uniform
                            .position_enabled
                            .iter()
                            .chain(uniform.color_intensity.iter())
                            .any(|value| !value.is_finite())
                            || !(0.0..=1.0).contains(&intensity)
                        {
                            return Err(SpatialPrepareError::InvalidWorld(index));
                        }
                        lights.to_mut().insert(index, uniform);
                    } else if let Some(projection) = spatial.camera_projection {
                        let camera = SemanticCamera3D::new(
                            spatial.world.translation,
                            spatial.world.rotation,
                            projection,
                        )
                        .ok_or(SpatialPrepareError::InvalidCamera)?;
                        cameras.insert(index, camera);
                    } else if spatial.draw_kind.is_mesh() && frame.is_drawable(index) {
                        let Some(GeometryRef::External(id)) = object.content.geometry() else {
                            return Err(SpatialPrepareError::MissingMesh(index));
                        };
                        let handle = resources
                            .geometries
                            .current_handle(*id)
                            .ok_or(SpatialPrepareError::MissingMesh(index))?;
                        let Some(GeometryResource::Mesh(mesh)) = resources.geometries.get(handle)
                        else {
                            return Err(SpatialPrepareError::MissingMesh(index));
                        };
                        if spatial.material == SemanticSpatialMaterial::PointLit {
                            validate_point_lit_normals(mesh, index)?;
                        }
                        if spatial.material == SemanticSpatialMaterial::CairoSurface
                            && mesh.cairo_appearance().is_none()
                        {
                            return Err(SpatialPrepareError::MissingCairoAppearance(index));
                        }
                        let color = if mesh.topology() == noon_core::MeshTopology::Lines {
                            noon_core::Color::TRANSPARENT
                        } else {
                            object.style.fill.unwrap_or(noon_core::Color::TRANSPARENT)
                        };
                        let alpha = color.alpha * object.style.opacity * object.appearance;
                        if !alpha.is_finite() || !(0.0..=1.0).contains(&alpha) {
                            return Err(SpatialPrepareError::TransparentMesh(index));
                        }
                        let mut stroke = object
                            .style
                            .stroke
                            .filter(|_| object.style.stroke_width > 0.0)
                            .map(|color| {
                                let alpha = color.alpha * object.style.opacity * object.appearance;
                                let mut result = instance(
                                    spatial.world,
                                    [color.red, color.green, color.blue, alpha],
                                    if spatial.material == SemanticSpatialMaterial::CairoSurface {
                                        spatial.material
                                    } else {
                                        SemanticSpatialMaterial::Unlit
                                    },
                                )
                                .ok_or(SpatialPrepareError::InvalidWorld(index))?;
                                let scale = match object.style.stroke_width_mode {
                                    noon_core::StrokeWidthMode::ScreenSpace => 1.0,
                                    noon_core::StrokeWidthMode::ScaleWithObject => spatial
                                        .world
                                        .scale
                                        .x
                                        .abs()
                                        .max(spatial.world.scale.y.abs())
                                        .max(spatial.world.scale.z.abs())
                                        as f32,
                                };
                                result.normals[1][3] = object.style.stroke_width * scale;
                                if !result.normals[1][3].is_finite()
                                    || !alpha.is_finite()
                                    || !(0.0..=1.0).contains(&alpha)
                                {
                                    return Err(SpatialPrepareError::MeshStroke(index));
                                }
                                Ok(result)
                            })
                            .transpose()?;
                        if alpha == 0.0 && stroke.is_none() {
                            staged.push((index, None));
                            continue;
                        }
                        let morph = match frame.render_geometries[index].as_deref() {
                            None => None,
                            Some(GeometryRef::MeshMorph(pair))
                                if (pair.cairo_cells().is_some() == is_cairo(spatial.material))
                                    && (stroke.is_none() || is_cairo(spatial.material))
                                    && alpha == 1.0
                                    && object.fill_paint.is_none()
                                    && (0.0..=1.0).contains(&frame.morph(index)) =>
                            {
                                if size_of_val(pair.vertices()) as u64
                                    > device.limits().max_buffer_size
                                    || size_of_val(pair.indices()) as u64
                                        > device.limits().max_buffer_size
                                    || u32::try_from(pair.indices().len()).is_err()
                                {
                                    return Err(SpatialPrepareError::BufferLimit);
                                }
                                Some(pair.clone())
                            }
                            Some(_) => return Err(SpatialPrepareError::InvalidMeshMorph(index)),
                        };
                        let bounds = morph.as_ref().map_or_else(
                            || mesh.bounds(),
                            |pair| pair.bounds_at(frame.morph(index)),
                        );
                        let local_center = SemanticVec3::new(
                            bounds.min.x * 0.5 + bounds.max.x * 0.5,
                            bounds.min.y * 0.5 + bounds.max.y * 0.5,
                            bounds.min.z * 0.5 + bounds.max.z * 0.5,
                        );
                        let center = spatial
                            .world
                            .transform_point(local_center)
                            .ok_or(SpatialPrepareError::InvalidWorld(index))?;
                        let mut instance = instance(
                            spatial.world,
                            [color.red, color.green, color.blue, alpha],
                            spatial.material,
                        )
                        .ok_or(SpatialPrepareError::InvalidWorld(index))?;
                        if morph.is_some() {
                            instance.normals[2][3] = frame.morph(index);
                            if let Some(pen) = &mut stroke {
                                pen.normals[2][3] = frame.morph(index);
                            }
                        }
                        let reveal = frame.reveal(index);
                        let reveal_indices = if reveal == 1.0 {
                            None
                        } else {
                            let [u, v] = mesh
                                .grid_cells()
                                .filter(|_| {
                                    (0.0..1.0).contains(&reveal)
                                        && spatial.supports_reveal()
                                        && alpha == 1.0
                                        && stroke.is_none()
                                        && morph.is_none()
                                        && object.fill_paint.is_none()
                                })
                                .ok_or(SpatialPrepareError::InvalidSurfaceReveal(index))?;
                            let frontier = reveal * u as f32;
                            instance.normals[1][3] = (v + 1) as f32;
                            instance.normals[2][3] = frontier;
                            Some(frontier.ceil() as u32 * v * 6)
                        };
                        let paint = object
                            .fill_paint
                            .as_deref()
                            .and_then(noon_core::SemanticPaint::as_image);
                        let translucent_pixels = if let Some(paint) = paint {
                            if let Some(images) = resources.images {
                                let image = images
                                    .get(paint.resource())
                                    .ok_or(SpatialPrepareError::MissingMeshImage(index))?;
                                !image.is_opaque()
                                    || paint.mapping().address()
                                        == noon_core::ImageAddressMode::Transparent
                            } else {
                                true
                            }
                        } else {
                            false
                        };
                        draw = Some(StagedDraw {
                            bounds,
                            morph,
                            handle,
                            mesh: mesh.clone(),
                            instance,
                            material: spatial.material,
                            transparent: alpha < 1.0 || translucent_pixels,
                            textured: paint.is_some(),
                            reveal_indices,
                            center,
                            stroke,
                        });
                    }
                }
            }
            staged.push((index, draw));
        }
        if cameras.len() > 1 {
            return Err(SpatialPrepareError::MultipleCameras);
        }
        let remaining_draws = self.draws.len() as isize
            + staged
                .iter()
                .map(|(index, draw)| {
                    isize::from(draw.is_some()) - isize::from(self.draws.contains_key(index))
                })
                .sum::<isize>();
        let remaining_paths = self.paths.remaining_after(&path_plan);
        let mut remaining_point_lit_draws = self.point_lit_draws;
        for (index, draw) in &staged {
            if self
                .draws
                .get(index)
                .is_some_and(|draw| draw.material == SemanticSpatialMaterial::PointLit)
            {
                remaining_point_lit_draws -= 1;
            }
            if draw
                .as_ref()
                .is_some_and(|draw| draw.material == SemanticSpatialMaterial::PointLit)
            {
                remaining_point_lit_draws += 1;
            }
        }
        if lights.len() > MAX_POINT_LIGHTS {
            return Err(SpatialPrepareError::TooManyPointLights {
                count: lights.len(),
                limit: MAX_POINT_LIGHTS,
            });
        }
        if remaining_point_lit_draws > 0 && lights.is_empty() {
            return Err(SpatialPrepareError::MissingPointLight);
        }
        let matrix = match cameras.values().next().copied() {
            Some(camera) => Some(
                lower_matrix(
                    camera
                        .camera_matrix(f64::from(viewport[0]) / f64::from(viewport[1]))
                        .ok_or(SpatialPrepareError::InvalidCamera)?,
                )
                .ok_or(SpatialPrepareError::InvalidCamera)?,
            ),
            None if remaining_draws > 0 || remaining_paths > 0 => {
                return Err(SpatialPrepareError::MissingCamera)
            }
            None => None,
        };
        // Validate every new resource and allocation before changing residency or issuing writes.
        let mut new_cells = HashMap::new();
        for (index, draw) in &staged {
            if let Some(pair) = draw.as_ref().and_then(|d| d.morph.as_ref()) {
                if let Some(cells) = pair.cairo_cells() {
                    if !self
                        .draws
                        .get(index)
                        .and_then(|d| d.morph.as_ref())
                        .is_some_and(|(old, _)| Arc::ptr_eq(old, pair))
                    {
                        new_cells.insert(*index, cairo::PreparedCell::new(cells)?);
                    }
                }
            }
        }
        let mut new_meshes = HashMap::new();
        for (_, draw) in &staged {
            if let Some(draw) = draw {
                if !self.meshes.contains_key(&draw.handle) && !new_meshes.contains_key(&draw.handle)
                {
                    if draw.mesh.topology() == noon_core::MeshTopology::Lines {
                        new_meshes.insert(draw.handle, None);
                        continue;
                    }
                    let geometry = boundary::fill_geometry(&draw.mesh)?;
                    // One row of address space before a grid lets the reveal shader read
                    // its preceding U row from the same immutable vertex buffer.
                    let vertex_offset = draw
                        .mesh
                        .grid_cells()
                        .map_or(0, |[_, v]| (u64::from(v) + 1) * size_of::<Vertex>() as u64);
                    let limit = device.limits().max_buffer_size;
                    if size_of_val(geometry.vertices.as_slice()) as u64 + vertex_offset > limit
                        || size_of_val(geometry.indices.as_slice()) as u64 > limit
                        || u32::try_from(geometry.indices.len()).is_err()
                    {
                        return Err(SpatialPrepareError::BufferLimit);
                    }
                    new_meshes.insert(draw.handle, Some((geometry, vertex_offset)));
                }
            }
        }
        let mut new_cairo = HashMap::new();
        for (index, draw) in &staged {
            if let Some(draw) = draw
                .as_ref()
                .filter(|draw| draw.material == SemanticSpatialMaterial::CairoSurface)
            {
                if !self
                    .meshes
                    .get(&draw.handle)
                    .is_some_and(|mesh| mesh.cairo.is_some())
                    && !new_cairo.contains_key(&draw.handle)
                {
                    let appearance = draw
                        .mesh
                        .cairo_appearance()
                        .ok_or(SpatialPrepareError::MissingCairoAppearance(*index))?;
                    let fallback;
                    let geometry = if let Some(Some((geometry, _))) = new_meshes.get(&draw.handle) {
                        geometry
                    } else {
                        fallback = boundary::fill_geometry(&draw.mesh)?;
                        &fallback
                    };
                    let value = cairo::Uniform::lower(
                        appearance,
                        draw.mesh.positions(),
                        &geometry.vertices,
                        geometry.planar_proxy,
                    )?;
                    if size_of::<cairo::Uniform>() > device.limits().max_buffer_size as usize {
                        return Err(SpatialPrepareError::BufferLimit);
                    }
                    new_cairo.insert(draw.handle, value);
                }
            }
        }
        let mut new_uvs = HashMap::new();
        for (_, draw) in &staged {
            if let Some(draw) = draw.as_ref().filter(|d| d.textured) {
                if let Some(uvs) = draw.mesh.uvs().filter(|_| {
                    self.meshes
                        .get(&draw.handle)
                        .is_none_or(|m| m.uvs.is_none())
                }) {
                    if size_of_val(uvs) as u64 > device.limits().max_buffer_size {
                        return Err(SpatialPrepareError::BufferLimit);
                    }
                    new_uvs.insert(draw.handle, draw.mesh.clone());
                }
            }
        }
        let mut new_boundaries = HashMap::new();
        for (_, draw) in &staged {
            if let Some(draw) = draw.as_ref().filter(|draw| draw.stroke.is_some()) {
                if !self
                    .meshes
                    .get(&draw.handle)
                    .is_some_and(|mesh| mesh.boundary.is_some())
                    && !new_boundaries.contains_key(&draw.handle)
                {
                    if draw.mesh.topology() == noon_core::MeshTopology::Lines {
                        let limit = (device.limits().max_buffer_size
                            / size_of::<boundary::EdgeVertex>() as u64)
                            .min(u64::from(u32::MAX));
                        if draw.mesh.indices().len() as u64 / 2 > limit / 6 {
                            return Err(SpatialPrepareError::BufferLimit);
                        }
                    }
                    let edges = boundary::vertices(&draw.mesh)?;
                    if size_of_val(edges.as_slice()) > device.limits().max_buffer_size as usize
                        || u32::try_from(edges.len()).is_err()
                    {
                        return Err(SpatialPrepareError::BufferLimit);
                    }
                    new_boundaries.insert(draw.handle, edges);
                }
            }
        }
        let additions = staged
            .iter()
            .filter(|(index, draw)| draw.is_some() && !self.draws.contains_key(index))
            .count();
        let needed = self
            .instances
            .len()
            .saturating_add(additions.saturating_sub(self.free_instances.len()));
        let capacity = needed
            .max(1)
            .checked_next_power_of_two()
            .ok_or(SpatialPrepareError::BufferLimit)?;
        if u32::try_from(needed).is_err()
            || capacity
                .checked_mul(size_of::<Instance>())
                .ok_or(SpatialPrepareError::BufferLimit)?
                > device.limits().max_buffer_size as usize
        {
            return Err(SpatialPrepareError::BufferLimit);
        }

        let partition = self.transparency.prepare(
            &staged,
            frame,
            painter_order,
            full || changes.has_painter_order_change(),
            device.limits().max_buffer_size,
        )?;
        let mut stats = SpatialUploadStats {
            rows_visited: indices.len(),
            ..Default::default()
        };
        // All path and mesh validation has succeeded. Publish shared painter
        // ranks even for mesh-only frames before deriving depth ties.
        self.paths.commit_painter_ranks(&mut path_plan);
        let initialize_gpu = self.gpu.is_none() && (remaining_draws > 0 || remaining_paths > 0);
        if initialize_gpu {
            self.gpu = Some(GpuState::new(device, queue, format, viewport));
            self.viewport = viewport;
        }
        let path_stats = if remaining_paths > 0 || self.paths.is_active() {
            let gpu = self
                .gpu
                .as_ref()
                .expect("active spatial paths need GPU state");
            self.paths.commit(
                device,
                queue,
                &gpu.camera_layout,
                &gpu.camera_group,
                format,
                path_plan,
            )
        } else {
            Default::default()
        };
        stats.geometry_bytes += path_stats.geometry_bytes;
        stats.instance_bytes += path_stats.instance_bytes;
        stats.camera_bytes += path_stats.camera_bytes;
        for (handle, geometry) in new_meshes {
            let triangles = geometry.map(|(geometry, vertex_offset)| {
                let vertex_bytes = bytemuck::cast_slice(&geometry.vertices);
                let index_bytes = bytemuck::cast_slice(&geometry.indices);
                stats.geometry_bytes += vertex_bytes.len() + index_bytes.len();
                TriangleBuffers {
                    vertices: super::create_buffer_with_data_at(
                        device,
                        queue,
                        Some("Noon immutable mesh vertices"),
                        vertex_offset,
                        vertex_bytes,
                        wgpu::BufferUsages::VERTEX,
                    ),
                    vertex_offset,
                    indices: create_buffer_with_data(
                        device,
                        queue,
                        Some("Noon immutable mesh indices"),
                        index_bytes,
                        wgpu::BufferUsages::INDEX,
                    ),
                    index_count: geometry.indices.len() as u32,
                }
            });
            self.meshes.insert(
                handle,
                ResidentMesh {
                    visibility_edges: Default::default(),
                    visibility_fan: Default::default(),
                    triangles,
                    uvs: None,
                    users: 0,
                    boundary: None,
                    cairo: None,
                },
            );
        }
        for (handle, mesh) in new_uvs {
            let bytes = bytemuck::cast_slice(mesh.uvs().expect("staged mesh UVs"));
            self.meshes.get_mut(&handle).expect("resident geometry").uvs =
                Some(create_buffer_with_data(
                    device,
                    queue,
                    Some("Noon immutable mesh UVs"),
                    bytes,
                    wgpu::BufferUsages::VERTEX,
                ));
            stats.geometry_bytes += bytes.len();
        }
        if !new_cairo.is_empty() {
            let gpu = self.gpu.as_mut().expect("Cairo draws require GPU state");
            let pipelines = gpu.cairo.get_or_insert_with(|| {
                cairo::Pipelines::new(device, &gpu.camera_layout, gpu.format)
            });
            for (handle, appearance) in new_cairo {
                self.meshes
                    .get_mut(&handle)
                    .expect("staged Cairo resource")
                    .cairo = Some(pipelines.retain(device, queue, appearance));
                stats.geometry_bytes += size_of::<cairo::Uniform>();
            }
        }
        for (handle, edges) in new_boundaries {
            let bytes = bytemuck::cast_slice(&edges);
            let buffer = if bytes.is_empty() {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Noon empty mesh boundary"),
                    size: 4,
                    usage: wgpu::BufferUsages::VERTEX,
                    mapped_at_creation: false,
                })
            } else {
                create_buffer_with_data(
                    device,
                    queue,
                    Some("Noon immutable mesh boundary"),
                    bytes,
                    wgpu::BufferUsages::VERTEX,
                )
            };
            self.meshes
                .get_mut(&handle)
                .expect("staged boundary resource")
                .boundary = Some((buffer, edges.len() as u32));
            stats.geometry_bytes += bytes.len();
        }
        let mut dirty_strokes = Vec::new();
        let mut depth_order_changed = changes.is_all()
            || matrix != self.camera_matrix
            || changes.has_painter_order_change()
            || path_stats.depth_order_changed;
        let mut dirty = BTreeSet::new();
        let mut released = BTreeSet::new();
        for (index, staged) in staged {
            let mut previous = self.draws.remove(&index);
            if previous
                .as_ref()
                .is_some_and(|d| is_cairo(d.material) && !d.transparent)
            {
                self.opaque_cairo_faces -= 1;
            }
            if staged
                .as_ref()
                .is_some_and(|d| is_cairo(d.material) && !d.transparent)
            {
                self.opaque_cairo_faces += 1;
            }
            let same_membership = previous
                .as_ref()
                .zip(staged.as_ref())
                .is_some_and(|(old, new)| old.handle == new.handle);
            depth_order_changed |= previous
                .as_ref()
                .filter(|draw| uses_depth_order(draw.material, draw.transparent))
                .map(|draw| draw.center)
                != staged
                    .as_ref()
                    .filter(|draw| uses_depth_order(draw.material, draw.transparent))
                    .map(|draw| draw.center);
            self.depth_ordered_draws.remove(&index);
            self.stroked_draws.remove(&index);
            self.opaque_lines.remove(&index);
            self.material_draws.remove(&index);
            let same_opaque_membership =
                previous
                    .as_ref()
                    .zip(staged.as_ref())
                    .is_some_and(|(old, new)| {
                        old.handle == new.handle
                            && old.morph.is_none()
                            && !old.textured
                            && old.reveal_indices.is_none()
                            && new.morph.is_none()
                            && !new.textured
                            && new.reveal_indices.is_none()
                            && !uses_depth_order(old.material, old.transparent)
                            && !uses_depth_order(new.material, new.transparent)
                    });
            if let Some(old) = previous.as_ref().filter(|old| {
                old.morph.is_none()
                    && !old.textured
                    && old.reveal_indices.is_none()
                    && !uses_depth_order(old.material, old.transparent)
                    && !same_opaque_membership
            }) {
                self.mesh_instances
                    .get_mut(&old.handle)
                    .expect("resident opaque group")
                    .remove(old.instance);
            }
            if let Some(old) = previous.as_ref().filter(|_| !same_membership) {
                self.meshes
                    .get_mut(&old.handle)
                    .expect("resident draw")
                    .users -= 1;
                released.insert(old.handle);
            }
            if let Some(staged) = staged {
                let morph = staged.morph.map(|pair| {
                    if let Some((old, buffers)) = previous.as_mut().and_then(|d| d.morph.take()) {
                        if Arc::ptr_eq(&old, &pair) {
                            return (pair, buffers);
                        }
                    }
                    if let Some(cell) = new_cells.remove(&index) {
                        stats.geometry_bytes += cairo::PreparedCell::BYTES;
                        let gpu = self.gpu.as_ref().expect("active spatial renderer");
                        let buffers = cell.retain(
                            gpu.cairo.as_ref().expect("Cairo pipelines"),
                            device,
                            queue,
                        );
                        return (pair, MorphBuffers::Cairo(buffers));
                    }
                    let vertices = bytemuck::cast_slice(pair.vertices());
                    let indices = bytemuck::cast_slice(pair.indices());
                    stats.geometry_bytes += vertices.len() + indices.len();
                    let buffers = TriangleBuffers {
                        vertex_offset: 0,
                        vertices: create_buffer_with_data(
                            device,
                            queue,
                            Some("Noon paired mesh endpoints"),
                            vertices,
                            wgpu::BufferUsages::VERTEX,
                        ),
                        indices: create_buffer_with_data(
                            device,
                            queue,
                            Some("Noon paired mesh indices"),
                            indices,
                            wgpu::BufferUsages::INDEX,
                        ),
                        index_count: pair.indices().len() as u32,
                    };
                    (pair, MorphBuffers::Triangles(buffers))
                });
                let slot = previous.map(|old| old.instance).unwrap_or_else(|| {
                    self.free_instances.pop().unwrap_or_else(|| {
                        self.instances.push(Instance::zeroed());
                        self.instances.len() - 1
                    })
                });
                if self.instances[slot] != staged.instance {
                    self.instances[slot] = staged.instance;
                    dirty.insert(slot);
                }
                if !same_membership {
                    self.meshes
                        .get_mut(&staged.handle)
                        .expect("staged mesh")
                        .users += 1;
                }
                if morph.is_none()
                    && !staged.textured
                    && staged.reveal_indices.is_none()
                    && !uses_depth_order(staged.material, staged.transparent)
                    && !same_opaque_membership
                {
                    self.mesh_instances
                        .entry(staged.handle)
                        .or_default()
                        .insert(slot);
                }
                if uses_depth_order(staged.material, staged.transparent) {
                    self.depth_ordered_draws.insert(index);
                } else if staged.textured || morph.is_some() || staged.reveal_indices.is_some() {
                    self.material_draws.insert(index);
                }
                if let Some(stroke) = staged.stroke {
                    self.stroked_draws.insert(index);
                    if staged.mesh.topology() == noon_core::MeshTopology::Lines
                        && stroke.color[3] == 1.0
                    {
                        self.opaque_lines.insert(index);
                    }
                    dirty_strokes.push((slot, stroke));
                }
                self.draws.insert(
                    index,
                    Draw {
                        bounds: staged.bounds,
                        geometry: staged.mesh,
                        handle: staged.handle,
                        instance: slot,
                        material: staged.material,
                        textured: staged.textured,
                        reveal_indices: staged.reveal_indices,
                        morph,
                        transparent: staged.transparent,
                        center: staged.center,
                        stroke: staged.stroke,
                    },
                );
            } else if let Some(old) = previous {
                self.free_instances.push(old.instance);
            }
        }
        for handle in released {
            if self.meshes.get(&handle).is_some_and(|mesh| mesh.users == 0) {
                self.meshes.remove(&handle);
                self.mesh_instances.remove(&handle);
            }
        }
        if depth_order_changed {
            let camera = cameras.values().next();
            let draws = &self.draws;
            let paths = &self.paths;
            // Reuse the draw list, calculating each key once rather than
            // rotating centers and looking up ranks for every comparison.
            self.depth_order.clear();
            self.depth_order.extend(
                self.depth_ordered_draws
                    .iter()
                    .copied()
                    .map(DepthDraw::Mesh)
                    .chain(paths.depth_draws().map(DepthDraw::Path))
                    .map(|draw| {
                        let depth = camera.map_or(f64::INFINITY, |camera| {
                            let p = match draw {
                                DepthDraw::Mesh(index) => draws[&index].center,
                                DepthDraw::Path(id) => paths.depth_center(id),
                            };
                            camera
                                .orientation
                                .inverse()
                                .rotate_vector(SemanticVec3::new(
                                    p.x - camera.position.x,
                                    p.y - camera.position.y,
                                    p.z - camera.position.z,
                                ))
                                .map_or(f64::INFINITY, |p| p.z)
                        });
                        let row = draw.order_key().0;
                        DepthOrderEntry {
                            draw,
                            depth,
                            painter_rank: paths.painter_rank(row).unwrap_or(row as u32),
                        }
                    }),
            );
            if camera.is_some() {
                // Camera looks along -Z: more negative view Z is drawn first.
                // Draw identity makes ties total, so an in-place sort preserves
                // the same order without allocating stable-sort scratch space.
                self.depth_order.sort_unstable_by(|a, b| {
                    a.depth
                        .total_cmp(&b.depth)
                        .then(a.painter_rank.cmp(&b.painter_rank))
                        .then(a.draw.order_key().cmp(&b.draw.order_key()))
                        .then(a.draw.cmp(&b.draw))
                });
            }
        }
        stats.geometry_bytes +=
            self.transparency
                .update(partition, cameras.values().next().copied(), device, queue);
        let visibility_changed = depth_order_changed
            || !indices.is_empty()
            || self.viewport != viewport
            || self.planar_camera != Some(camera);
        if visibility_changed {
            let split_coverage =
                self.opaque_cairo_faces > 0 && self.depth_order.len() > self.opaque_cairo_faces;
            let split_lines = self.depth_order.len() > 1 && !self.opaque_lines.is_empty();
            let mut batches = std::mem::take(&mut self.batches);
            if self.transparency.covers(&self.depth_order) {
                batches.clear();
            } else {
                self.ordered_batches(split_coverage, split_lines, &mut batches);
            }
            let mixed = batches.iter().any(|batch| match batch.material {
                ordered::Material::Fill(row, _) => self.draws[&row].transparent,
                ordered::Material::Stroke(row, _) => {
                    self.draws[&row].stroke.is_some_and(|pen| pen.color[3] < 1.)
                }
                ordered::Material::Path(id) => self.paths.has_fractional_paint(id),
            });
            self.visibility_plan = if mixed {
                // Hardware tie comparisons use this order only at coincident depth.
                batches.sort_by_key(|b| {
                    let key = b.order_key();
                    (self.paths.painter_rank(key.0).unwrap_or(key.0 as u32), key)
                });
                visibility_plan::Plan::new(
                    self,
                    &batches,
                    matrix.expect("active spatial camera"),
                    viewport,
                    camera,
                    &device.limits(),
                )
            } else {
                Default::default()
            };
            self.batches = batches;
        }
        self.cameras = cameras;
        if let Some(gpu) = &mut self.gpu {
            if self.viewport != viewport {
                gpu.resize(device, viewport);
            }
            // A camera-only frame may have cached the matrix before the GPU buffer existed.
            if initialize_gpu || matrix != self.camera_matrix {
                if let Some(matrix) = matrix {
                    queue.write_buffer(&gpu.camera, 0, bytemuck::cast_slice(&matrix));
                    stats.camera_bytes += size_of_val(&matrix);
                }
            }
            if initialize_gpu || matches!(lights, std::borrow::Cow::Owned(_)) {
                stats.light_bytes = gpu.light.upload(queue, lights.values().copied());
            }
            if visibility_changed {
                stats.visibility_bytes = visibility_atlas::Atlas::update(
                    &mut gpu.atlas,
                    device,
                    queue,
                    format,
                    viewport,
                    &self.visibility_plan,
                );
            }
            let metrics = [
                viewport[0] as f32,
                viewport[1] as f32,
                2.0 / camera.world_size.x,
                2.0 / camera.world_size.y,
            ];
            if (!self.stroked_draws.is_empty()
                || gpu.cairo.is_some()
                || self.paths.has_cairo_draws())
                && gpu.boundary_metrics_value != Some(metrics)
            {
                queue.write_buffer(&gpu.boundary_metrics, 0, bytemuck::cast_slice(&metrics));
                gpu.boundary_metrics_value = Some(metrics);
                stats.camera_bytes += size_of_val(&metrics);
            }
            if !self.stroked_draws.is_empty()
                && (gpu.stroke_instances.is_none() || needed > gpu.stroke_capacity)
            {
                gpu.stroke_instances = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Noon mesh boundary instances"),
                    size: (capacity * size_of::<Instance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
                gpu.stroke_capacity = capacity;
                dirty_strokes = self
                    .stroked_draws
                    .iter()
                    .map(|index| {
                        let draw = &self.draws[index];
                        (draw.instance, draw.stroke.expect("stroked draw"))
                    })
                    .collect();
            }
            if let Some(buffer) = gpu.stroke_instances.as_ref() {
                for (slot, stroke) in dirty_strokes {
                    queue.write_buffer(
                        buffer,
                        (slot * size_of::<Instance>()) as u64,
                        bytemuck::bytes_of(&stroke),
                    );
                    stats.instance_bytes += size_of::<Instance>();
                }
            }
            if self.stroked_draws.is_empty() {
                gpu.stroke_instances = None;
                gpu.stroke_capacity = 0;
            }
            if needed > gpu.instance_capacity {
                gpu.instances = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Noon mesh instances"),
                    size: (capacity * size_of::<Instance>()) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                gpu.instance_capacity = capacity;
                if !self.instances.is_empty() {
                    let bytes = bytemuck::cast_slice(&self.instances);
                    queue.write_buffer(&gpu.instances, 0, bytes);
                    stats.instance_bytes += bytes.len();
                }
            } else {
                let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
                for slot in dirty {
                    if let Some(last) = ranges.last_mut().filter(|range| range.end == slot) {
                        last.end += 1;
                    } else {
                        ranges.push(slot..slot + 1);
                    }
                }
                for range in ranges {
                    let bytes = bytemuck::cast_slice(&self.instances[range.clone()]);
                    queue.write_buffer(
                        &gpu.instances,
                        (range.start * size_of::<Instance>()) as u64,
                        bytes,
                    );
                    stats.instance_bytes += bytes.len();
                }
            }
        }
        if let std::borrow::Cow::Owned(next) = lights {
            self.lights = next;
        }
        self.point_lit_draws = remaining_point_lit_draws;
        self.viewport = viewport;
        self.camera_matrix = matrix;
        self.initialized = true;
        stats.resident_meshes = self.meshes.len();
        stats.resident_instances = self.draws.len() + self.paths.draw_count();
        Ok(stats)
    }

    fn encode_boundary<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        gpu: &'a GpuState,
        draw: &'a Draw,
        sample_count: u32,
        kind: PipelineKind,
    ) -> usize {
        if draw.stroke.is_none() {
            return 0;
        }
        if let Some(cell) = draw.cairo_morph() {
            cell.draw(
                pass,
                gpu,
                sample_count,
                PipelineKind::CairoMorphBoundary,
                draw.instance as u32,
            );
            return 1;
        }
        let Some((vertices, count)) = &self.meshes[&draw.handle].boundary else {
            return 0;
        };
        if *count == 0 {
            return 0;
        }
        if is_cairo(draw.material) {
            pass.set_pipeline(
                gpu.cairo
                    .as_ref()
                    .expect("Cairo pipelines")
                    .select(sample_count, PipelineKind::CairoBoundary),
            );
            pass.set_bind_group(
                1,
                self.meshes[&draw.handle]
                    .cairo
                    .as_ref()
                    .expect("Cairo appearance"),
                &[],
            );
        } else {
            pass.set_pipeline(gpu.pipelines.select(sample_count, kind));
        }
        pass.set_bind_group(0, &gpu.camera_group, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_vertex_buffer(
            1,
            gpu.stroke_instances
                .as_ref()
                .expect("stroke buffer")
                .slice(..),
        );
        pass.draw(0..*count, draw.instance as u32..draw.instance as u32 + 1);
        1
    }

    pub fn is_active(&self) -> bool {
        !self.draws.is_empty() || self.paths.is_active()
    }

    pub fn has_active_paths(&self) -> bool {
        self.paths.is_active()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &self,
        images: Option<&RasterImageGpuRenderer>,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        resolve: Option<&wgpu::TextureView>,
        clear: wgpu::Color,
        sample_count: u32,
        timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> DrawStats {
        let Some(gpu) = self.gpu.as_ref().filter(|_| self.is_active()) else {
            return DrawStats::default();
        };
        let scene_depth = if sample_count == 1 {
            &gpu.depth
        } else {
            gpu.depth_msaa
                .get_or_init(|| depth(&gpu.device, gpu.viewport, 4))
        };
        let visibility = !self.visibility_plan.groups.is_empty();
        let attachments = [Some(wgpu::RenderPassColorAttachment {
            view: color,
            depth_slice: None,
            resolve_target: if visibility { None } else { resolve },
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear),
                store: wgpu::StoreOp::Store,
            },
        })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Noon retained mesh depth pass"),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: scene_depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let mut draw_calls = 0;
        if !self.draws.is_empty() {
            pass.set_pipeline(gpu.pipelines.select(sample_count, PipelineKind::Mesh));
            pass.set_bind_group(0, &gpu.camera_group, &[]);
            pass.set_vertex_buffer(1, gpu.instances.slice(..));
            for (handle, ranges) in &self.mesh_instances {
                let mesh = &self.meshes[handle];
                pass.set_bind_group(0, &gpu.camera_group, &[]);
                let triangles = mesh
                    .triangles
                    .as_ref()
                    .expect("fill draws have triangle geometry");
                pass.set_vertex_buffer(0, triangles.vertex_slice());
                pass.set_index_buffer(triangles.indices.slice(..), wgpu::IndexFormat::Uint32);
                for (start, end) in ranges.iter() {
                    pass.draw_indexed(0..triangles.index_count, 0, start as u32..end as u32);
                    draw_calls += 1;
                }
            }
        }
        for &index in &self.material_draws {
            let draw = &self.draws[&index];
            if let Some(count) = draw.reveal_indices {
                if count == 0 {
                    continue;
                }
                let triangles = self.meshes[&draw.handle]
                    .triangles
                    .as_ref()
                    .expect("surface grid");
                pass.set_pipeline(
                    gpu.pipelines
                        .select(sample_count, PipelineKind::SurfaceReveal),
                );
                pass.set_bind_group(0, &gpu.camera_group, &[]);
                pass.set_vertex_buffer(1, gpu.instances.slice(..));
                pass.set_vertex_buffer(2, triangles.vertices.slice(..));
                encode_triangles(&mut pass, triangles, count, draw.instance as u32);
                draw_calls += 1;
            } else if let Some((_, MorphBuffers::Triangles(triangles))) = &draw.morph {
                pass.set_pipeline(gpu.pipelines.select(sample_count, PipelineKind::Morph));
                pass.set_bind_group(0, &gpu.camera_group, &[]);
                pass.set_vertex_buffer(1, gpu.instances.slice(..));
                encode_triangles(
                    &mut pass,
                    triangles,
                    triangles.index_count,
                    draw.instance as u32,
                );
                draw_calls += 1;
            } else if gpu.bind_texture(
                &mut pass,
                images,
                index,
                sample_count,
                false,
                self.meshes[&draw.handle].uvs.as_ref(),
            ) {
                encode_face(&mut pass, &self.meshes[&draw.handle], draw.instance as u32);
                draw_calls += 1;
            }
        }
        for &index in &self.stroked_draws {
            let draw = &self.draws[&index];
            if !uses_depth_order(draw.material, draw.transparent) {
                draw_calls += self.encode_boundary(
                    &mut pass,
                    gpu,
                    draw,
                    sample_count,
                    PipelineKind::Boundary,
                );
            }
        }
        // Opaque world paths populate depth before translucent faces blend.
        let (world_path_draws, hidden_silhouettes) = self.paths.encode(
            &mut pass,
            sample_count,
            noon_core::SemanticSpatialCompositionDomain::World,
            self.cameras.values().next(),
        );
        draw_calls += world_path_draws;
        // Fully covered Cairo pixels can occlude independent translucent draws.
        // Keep fractional pixel coverage in the ordered blending pass. A pure
        // opaque Cairo scene still needs just its single ordered color pass.
        let split_coverage =
            self.opaque_cairo_faces > 0 && self.depth_order.len() > self.opaque_cairo_faces;
        if split_coverage {
            let pipelines = gpu.cairo.as_ref().expect("active Cairo fills");
            pass.set_pipeline(pipelines.select(sample_count, PipelineKind::CairoInterior));
            pass.set_bind_group(0, &gpu.camera_group, &[]);
            pass.set_vertex_buffer(1, gpu.instances.slice(..));
            for entry in &self.depth_order {
                let DepthDraw::Mesh(index) = entry.draw else {
                    continue;
                };
                let draw = &self.draws[&index];
                if is_cairo(draw.material) && !draw.transparent {
                    if let Some(cell) = draw.cairo_morph() {
                        cell.draw(
                            &mut pass,
                            gpu,
                            sample_count,
                            PipelineKind::CairoMorphInterior,
                            draw.instance as u32,
                        );
                        draw_calls += 1;
                        continue;
                    }
                    pass.set_pipeline(pipelines.select(sample_count, PipelineKind::CairoInterior));
                    let mesh = &self.meshes[&draw.handle];
                    pass.set_bind_group(1, mesh.cairo.as_ref().expect("Cairo appearance"), &[]);
                    encode_face(&mut pass, mesh, draw.instance as u32);
                    draw_calls += 1;
                }
            }
        }
        // Depth-test fully covered wire pixels before any filtered or translucent layers.
        let split_lines = self.depth_order.len() > 1 && !self.opaque_lines.is_empty();
        if split_lines {
            for index in &self.opaque_lines {
                draw_calls += self.encode_boundary(
                    &mut pass,
                    gpu,
                    &self.draws[index],
                    sample_count,
                    PipelineKind::BoundaryInterior,
                );
            }
        }
        if visibility {
            drop(pass);
            draw_calls += self.encode_visibility(
                encoder,
                gpu,
                images,
                visibility::Surface {
                    color,
                    resolve,
                    depth: scene_depth,
                },
                sample_count,
            );
            return DrawStats {
                draw_calls,
                instances_drawn: self.draws.len() + self.paths.draw_count() - hidden_silhouettes,
            };
        }
        if self.transparency.covers(&self.depth_order) {
            draw_calls += self.transparency.encode(
                &mut pass,
                gpu,
                &self.meshes,
                &self.draws,
                images,
                sample_count,
            );
        } else {
            let mut path_pass = None;
            for batch in &self.batches {
                draw_calls += self.encode_batch(
                    &mut pass,
                    gpu,
                    images,
                    sample_count,
                    batch,
                    batch.range.clone(),
                    Layer::Paint,
                    &mut path_pass,
                );
            }
        }
        draw_calls += self
            .paths
            .encode(
                &mut pass,
                sample_count,
                noon_core::SemanticSpatialCompositionDomain::FixedOrientation,
                None,
            )
            .0;
        DrawStats {
            draw_calls,
            instances_drawn: self.draws.len() + self.paths.draw_count() - hidden_silhouettes,
        }
    }
}

fn encode_face<'a>(pass: &mut wgpu::RenderPass<'a>, mesh: &'a ResidentMesh, instance: u32) {
    let triangles = mesh.triangles.as_ref().expect("fill draw has triangles");
    encode_triangles(pass, triangles, triangles.index_count, instance);
}

fn encode_triangles<'a>(
    pass: &mut wgpu::RenderPass<'a>,
    triangles: &'a TriangleBuffers,
    index_count: u32,
    instance: u32,
) {
    pass.set_vertex_buffer(0, triangles.vertex_slice());
    pass.set_index_buffer(triangles.indices.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..index_count, 0, instance..instance + 1);
}

/// Compact ordered half-open instance ranges. Membership changes touch only the
/// neighboring ranges; encoding iterates draws rather than every resident instance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct InstanceRanges {
    ranges: BTreeMap<usize, usize>,
}

impl InstanceRanges {
    fn insert(&mut self, slot: usize) -> bool {
        let Some(mut end) = slot.checked_add(1) else {
            return false;
        };
        let mut start = slot;
        if let Some((&previous_start, &previous_end)) = self.ranges.range(..=slot).next_back() {
            if previous_end > slot {
                return false;
            }
            if previous_end == slot {
                start = previous_start;
                self.ranges.remove(&previous_start);
            }
        }
        if let Some((&next_start, &next_end)) = self.ranges.range(start..).next() {
            if next_start <= end {
                end = next_end;
                self.ranges.remove(&next_start);
            }
        }
        self.ranges.insert(start, end);
        true
    }

    fn remove(&mut self, slot: usize) -> bool {
        let Some((&start, &end)) = self.ranges.range(..=slot).next_back() else {
            return false;
        };
        if slot >= end {
            return false;
        }
        self.ranges.remove(&start);
        if start < slot {
            self.ranges.insert(start, slot);
        }
        if slot + 1 < end {
            self.ranges.insert(slot + 1, end);
        }
        true
    }

    fn iter(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.ranges.iter().map(|(&start, &end)| (start, end))
    }
}

fn lower_matrix(values: [f64; 16]) -> Option<[f32; 16]> {
    let result = values.map(|value| value as f32);
    result
        .iter()
        .all(|value| value.is_finite())
        .then_some(result)
}
// Cairo faces paint each fill and border together from back to front. Reuse
// the existing depth-order cache; ordinary opaque meshes remain instanced.
fn uses_depth_order(material: SemanticSpatialMaterial, transparent: bool) -> bool {
    transparent || is_cairo(material)
}

fn is_cairo(material: SemanticSpatialMaterial) -> bool {
    material == SemanticSpatialMaterial::CairoSurface
}

fn instance(
    world: SemanticWorldTransform3D,
    color: [f32; 4],
    material: SemanticSpatialMaterial,
) -> Option<Instance> {
    let matrix = lower_matrix(world.world_matrix()?)?;
    let mut normals = [[0.0; 4]; 3];
    for (i, scale) in [world.scale.x, world.scale.y, world.scale.z]
        .into_iter()
        .enumerate()
    {
        let mut axis = [0.; 3];
        axis[i] = 1.;
        let axis = world
            .rotation
            .rotate_vector(SemanticVec3::new(axis[0], axis[1], axis[2]))?;
        // A singular transform has no normal inverse. Unlit meshes do not read
        // this attribute, so use a zero reciprocal for collapsed axes; PointLit
        // poses are rejected before staging and therefore always have a true
        // inverse-transpose normal basis.
        let reciprocal = if material != SemanticSpatialMaterial::PointLit || scale == 0. {
            0.
        } else {
            1. / scale
        };
        normals[i] = [
            (axis.x * reciprocal) as f32,
            (axis.y * reciprocal) as f32,
            (axis.z * reciprocal) as f32,
            if material == SemanticSpatialMaterial::PointLit {
                1.0
            } else {
                0.0
            },
        ];
    }
    normals
        .iter()
        .flatten()
        .chain(color.iter())
        .all(|value| value.is_finite())
        .then_some(Instance {
            world: matrix,
            normals,
            color,
        })
}
fn validate_point_lit_normals(
    mesh: &MeshResource,
    object_index: usize,
) -> Result<(), SpatialPrepareError> {
    if !mesh.has_usable_normals() {
        return Err(SpatialPrepareError::PointLitMeshNeedsNormals(object_index));
    }
    Ok(())
}
fn lower_vertices(mesh: &MeshResource) -> Result<Vec<Vertex>, SpatialPrepareError> {
    mesh.positions()
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let normal = mesh.normals().map_or([0.; 3], |normals| {
                noon_core::unit_mesh_normal(normals[index])
            });
            let vertex = Vertex {
                position: [point.x as f32, point.y as f32, point.z as f32],
                normal,
            };
            vertex
                .position
                .iter()
                .chain(vertex.normal.iter())
                .all(|value| value.is_finite())
                .then_some(vertex)
                .ok_or(SpatialPrepareError::UnrepresentableVertex)
        })
        .collect()
}

impl GpuState {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        viewport: [u32; 2],
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Noon mesh camera layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let camera = create_buffer_with_data(
            device,
            queue,
            Some("Noon effective 3D camera"),
            bytemuck::cast_slice(&[0.0_f32; 16]),
            wgpu::BufferUsages::UNIFORM,
        );
        let light = LightBuffer::new(device, queue);
        let boundary_metrics = create_buffer_with_data(
            device,
            queue,
            Some("Noon mesh boundary viewport"),
            bytemuck::cast_slice(&[1.0_f32; 4]),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let camera_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Noon mesh camera"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: boundary_metrics.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: light.buffer.as_entire_binding(),
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Noon mesh pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Noon retained mesh shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("lighting.wgsl"),
                    "\n",
                    include_str!("layer.wgsl"),
                    include_str!("mesh.wgsl"),
                    "\n",
                    include_str!("spatial_math.wgsl")
                )
                .into(),
            ),
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Noon empty mesh instances"),
            size: 4,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            device: device.clone(),
            camera_layout: layout.clone(),
            format,
            cairo: None,
            viewport,
            pipelines: PipelineCache::new(device, pipeline_layout, shader, format),
            textured: Default::default(),
            boundary_metrics,
            boundary_metrics_value: None,
            stroke_instances: None,
            stroke_capacity: 0,
            camera,
            camera_group,
            light,
            instances,
            instance_capacity: 0,
            depth: depth(device, viewport, 1),
            depth_msaa: OnceLock::new(),
            visibility: Default::default(),
            atlas: None,
        }
    }
    fn resize(&mut self, device: &wgpu::Device, viewport: [u32; 2]) {
        self.viewport = viewport;
        self.depth = depth(device, viewport, 1);
        self.depth_msaa.take();
        self.visibility = Default::default();
        self.atlas = None;
    }
}
fn depth(device: &wgpu::Device, viewport: [u32; 2], count: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Noon mesh viewport depth"),
            size: wgpu::Extent3d {
                width: viewport[0],
                height: viewport[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: count,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth24Plus,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}
#[derive(Clone, Copy, Debug)]
enum PipelineKind {
    Mesh,
    SurfaceReveal,
    Morph,
    BlendedMesh,
    Texture,
    BlendedTexture,
    ExplicitTexture,
    BlendedExplicitTexture,
    Boundary,
    BoundaryInterior,
    BoundaryFringe,
    CairoMesh,
    CairoInterior,
    CairoFringe,
    CairoMorph,
    CairoMorphInterior,
    CairoMorphFringe,
    CairoMorphBoundary,
    CairoBoundary,
}

/// Only create the pipelines and sample counts a scene actually draws.
#[derive(Debug)]
struct PipelineCache {
    device: wgpu::Device,
    layout: wgpu::PipelineLayout,
    shader: wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    variants: [[OnceLock<wgpu::RenderPipeline>; 2]; PipelineKind::CairoBoundary as usize + 1],
    layers: OnceLock<
        Box<[crate::gpu::layer::LayerPipelines; PipelineKind::CairoBoundary as usize + 1]>,
    >,
}
impl PipelineCache {
    fn new(
        device: &wgpu::Device,
        layout: wgpu::PipelineLayout,
        shader: wgpu::ShaderModule,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            device: device.clone(),
            layout,
            shader,
            format,
            variants: Default::default(),
            layers: Default::default(),
        }
    }
    fn select(&self, count: u32, kind: PipelineKind) -> &wgpu::RenderPipeline {
        self.layer(count, kind, Layer::Paint)
    }

    fn layer(&self, count: u32, kind: PipelineKind, layer: Layer) -> &wgpu::RenderPipeline {
        let sample = usize::from(count != 1);
        let slot = if layer == Layer::Paint {
            &self.variants[kind as usize][sample]
        } else {
            &self.layers.get_or_init(Default::default)[kind as usize][sample][layer as usize - 1]
        };
        slot.get_or_init(|| {
            pipeline(
                &self.device,
                &self.layout,
                &self.shader,
                self.format,
                count,
                kind,
                layer,
            )
        })
    }
}

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    count: u32,
    kind: PipelineKind,
    layer: Layer,
) -> wgpu::RenderPipeline {
    use PipelineKind::*;
    let (vertex, fragment) = match kind {
        Morph => ("vs_morph", "fs_main"),
        SurfaceReveal => ("vs_surface_reveal", "fs_main"),
        Mesh | BlendedMesh => ("vs_main", "fs_main"),
        Texture | BlendedTexture => ("vs_texture", "fs_texture"),
        ExplicitTexture | BlendedExplicitTexture => ("vs_texture_uv", "fs_texture"),
        Boundary => ("vs_boundary", "fs_boundary"),
        BoundaryInterior => ("vs_boundary", "fs_boundary_interior"),
        BoundaryFringe => ("vs_boundary", "fs_boundary_fringe"),
        CairoMorph => ("vs_cairo_morph", "fs_cairo"),
        CairoMorphInterior => ("vs_cairo_morph", "fs_cairo_interior"),
        CairoMorphFringe => ("vs_cairo_morph", "fs_cairo_fringe"),
        CairoMorphBoundary => ("vs_cairo_morph_boundary", "fs_cairo_boundary"),
        CairoMesh => ("vs_cairo", "fs_cairo"),
        CairoInterior => ("vs_cairo", "fs_cairo_interior"),
        CairoFringe => ("vs_cairo", "fs_cairo_fringe"),
        CairoBoundary => ("vs_cairo_boundary", "fs_cairo_boundary"),
    };
    let boundary = matches!(
        kind,
        Boundary | BoundaryInterior | BoundaryFringe | CairoBoundary | CairoMorphBoundary
    );
    let procedural = matches!(
        kind,
        CairoMorph | CairoMorphInterior | CairoMorphFringe | CairoMorphBoundary
    );
    let transparent = !matches!(
        kind,
        Mesh | Morph
            | SurfaceReveal
            | Texture
            | ExplicitTexture
            | CairoInterior
            | CairoMorphInterior
            | BoundaryInterior
    );
    const VERTEX: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
    const PREVIOUS_ROW: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![10 => Float32x3, 11 => Float32x3];
    const MORPH: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x3,10=>Float32x3,11=>Float32x3];
    const EDGE: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 10 => Float32x2, 11 => Float32x3];
    const INSTANCE: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
        5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4];
    let (depth_write, depth_compare) = layer.depth(!transparent, wgpu::CompareFunction::LessEqual);
    let entry = layer.entry(fragment);
    let targets = layer.targets(
        format,
        transparent.then_some(wgpu::BlendState::ALPHA_BLENDING),
    );
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Noon retained opaque mesh pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: Default::default(),
            buffers: &[
                (!procedural).then_some(wgpu::VertexBufferLayout {
                    array_stride: if boundary {
                        size_of::<boundary::EdgeVertex>()
                    } else if matches!(kind, Morph) {
                        size_of::<noon_core::MeshMorphVertex>()
                    } else {
                        size_of::<Vertex>()
                    } as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: if boundary {
                        &EDGE
                    } else if matches!(kind, Morph) {
                        &MORPH
                    } else {
                        &VERTEX
                    },
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Instance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &INSTANCE,
                }),
                if matches!(kind, SurfaceReveal) {
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &PREVIOUS_ROW,
                    })
                } else {
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<[f32; 2]>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![10 => Float32x2],
                    })
                },
            ][..if matches!(
                kind,
                SurfaceReveal | ExplicitTexture | BlendedExplicitTexture
            ) {
                3
            } else {
                2
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(&entry),
            compilation_options: Default::default(),
            targets: &targets[..if layer == Layer::Capture { 2 } else { 1 }],
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth24Plus,
            // Cairo faces composite filtered coverage in cached camera order.
            // Their partial pixels must not occlude subsequent faces; native
            // opaque geometry still supplies the shared depth occluders.
            depth_write_enabled: Some(depth_write),
            depth_compare: Some(depth_compare),
            stencil: Default::default(),
            bias: if boundary {
                wgpu::DepthBiasState {
                    // Cover cross-backend f32 plane/interpolation roundoff.
                    // A fixed depth-unit margin stays independent of slope;
                    // a slope offset can expose hidden geometry.
                    constant: -16,
                    slope_scale: 0.0,
                    clamp: 0.0,
                }
            } else {
                Default::default()
            },
        }),
        multisample: wgpu::MultisampleState {
            count,
            ..Default::default()
        },
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::{instance, validate_point_lit_normals, InstanceRanges, SpatialPrepareError};
    use noon_core::{
        MeshResource, SemanticRotation3D, SemanticSpatialMaterial, SemanticVec3,
        SemanticWorldTransform3D,
    };

    #[test]
    fn contiguous_membership_stays_one_range_and_holes_split_and_rejoin_locally() {
        let mut ranges = InstanceRanges::default();
        for slot in 0..600 {
            assert!(ranges.insert(slot));
        }
        assert_eq!(ranges.iter().collect::<Vec<_>>(), vec![(0, 600)]);
        assert!(!ranges.insert(299));

        assert!(ranges.remove(299));
        assert_eq!(
            ranges.iter().collect::<Vec<_>>(),
            vec![(0, 299), (300, 600)]
        );
        assert!(!ranges.remove(299));

        assert!(ranges.remove(0));
        assert!(ranges.remove(599));
        assert_eq!(
            ranges.iter().collect::<Vec<_>>(),
            vec![(1, 299), (300, 599)]
        );

        // Reusing the interior hole bridges two neighboring spans; reusing both
        // released boundary slots restores one compact draw range.
        assert!(ranges.insert(299));
        assert_eq!(ranges.iter().collect::<Vec<_>>(), vec![(1, 599)]);
        assert!(ranges.insert(0));
        assert!(ranges.insert(599));
        assert_eq!(ranges.iter().collect::<Vec<_>>(), vec![(0, 600)]);
    }

    #[test]
    fn point_lit_instances_use_inverse_transpose_normals_and_validated_sources() {
        let world = SemanticWorldTransform3D::new(
            SemanticVec3::ZERO,
            SemanticRotation3D::IDENTITY,
            SemanticVec3::new(2.0, 1.0, 0.5),
        )
        .unwrap();
        let instance = instance(
            world,
            [0.5, 0.25, 0.0, 1.0],
            SemanticSpatialMaterial::PointLit,
        )
        .unwrap();
        assert_eq!(instance.normals[0], [0.5, 0.0, 0.0, 1.0]);
        assert_eq!(instance.normals[1], [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(instance.normals[2], [0.0, 0.0, 2.0, 1.0]);

        let without_normals = MeshResource::new(
            vec![
                SemanticVec3::ZERO,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::new(0.0, 1.0, 0.0),
            ],
            None,
            vec![0, 1, 2],
        )
        .unwrap();
        assert_eq!(
            validate_point_lit_normals(&without_normals, 3),
            Err(SpatialPrepareError::PointLitMeshNeedsNormals(3))
        );
    }
    #[test]
    fn rejected_spatial_prepare_preserves_painter_ranks_until_commit() {
        use super::{FrameChanges, FrameState, GeometryRef, SpatialGpuState, SpatialPathError};

        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let mut state = SpatialGpuState::default();
        let mut frame = FrameState {
            time: 0.0,
            objects: (0..2)
                .map(|index| noon_runtime::FrameObjectState {
                    fill_paint: None,
                    draw_enabled: true,
                    effects: None,
                    id: noon_core::ObjectId::new(index + 1),
                    content: noon_core::ObjectContentRef::Geometry(GeometryRef::circle(0.5)),
                    text_bounds: None,
                    transform: noon_core::Transform2D::IDENTITY,
                    style: noon_core::Style::default(),
                    z_index: 0.0,
                    appearance: 1.0,
                    spatial: None,
                })
                .collect(),
            presences: vec![true; 2],
            reveals: vec![1.0; 2],
            morphs: vec![0.0; 2],
            render_geometries: vec![None; 2],
            render_transforms: vec![None; 2],
            family_animations: Vec::new(),
            family_animation_plan_indices: Vec::new(),
        };
        let resources = noon_core::GeometryResourceArena::default();
        let texts = noon_core::TextResourceArena::default();
        let fonts = noon_core::FontResourceArena::default();
        let camera =
            super::super::Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(16.0, 9.0))
                .unwrap();
        let prepare = |state: &mut SpatialGpuState, frame: &FrameState, order: &[u32]| {
            state.prepare_frame(
                &device,
                &queue,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                [64, 64],
                frame,
                &FrameChanges::all(),
                super::SpatialResources {
                    geometries: &resources,
                    texts: &texts,
                    fonts: &fonts,
                    images: None,
                },
                order,
                camera,
            )
        };
        prepare(&mut state, &frame, &[1, 0]).unwrap();
        assert_eq!(state.paths.painter_rank(0), Some(1));
        assert_eq!(state.paths.painter_rank(1), Some(0));

        frame.objects[0].spatial = Some(Box::new(noon_compile::CompiledSpatialState {
            world: noon_core::SemanticWorldTransform3D::IDENTITY,
            camera_projection: None,
            camera_profile: None,
            camera_motions: None,
            material: SemanticSpatialMaterial::PointLit,
            point_light: false,
            composition_domain: noon_core::SemanticSpatialCompositionDomain::World,
            draw_kind: noon_compile::CompiledSpatialDrawKind::Planar,
            spatial_anchor_family: None,
            fixed_orientation_center: None,
            cairo_path_appearance: None,
        }));
        assert!(matches!(
            prepare(&mut state, &frame, &[0, 1]),
            Err(SpatialPrepareError::SpatialPath(
                SpatialPathError::UnsupportedMaterial
            ))
        ));
        let rejected_path_ranks = (state.paths.painter_rank(0), state.paths.painter_rank(1));

        // Reset the committed order before independently testing mesh rejection.
        let mut spatial = frame.objects[0].spatial.take().unwrap();
        prepare(&mut state, &frame, &[1, 0]).unwrap();
        spatial.material = SemanticSpatialMaterial::Unlit;
        spatial.draw_kind = noon_compile::CompiledSpatialDrawKind::Mesh;
        frame.objects[0].spatial = Some(spatial);
        assert!(matches!(
            prepare(&mut state, &frame, &[0, 1]),
            Err(SpatialPrepareError::MissingMesh(0))
        ));
        let rejected_mesh_ranks = (state.paths.painter_rank(0), state.paths.painter_rank(1));

        // Successful publication must update ranks even without a path lane.
        frame.objects[0].spatial = None;
        let stats = prepare(&mut state, &frame, &[0, 1]).unwrap();
        assert_eq!(
            (rejected_path_ranks, rejected_mesh_ranks),
            ((Some(1), Some(0)), (Some(1), Some(0))),
            "path and mesh rejection must independently preserve the committed order"
        );
        assert_eq!(state.paths.painter_rank(0), Some(0));
        assert_eq!(state.paths.painter_rank(1), Some(1));
        assert_eq!(stats.geometry_bytes, 0);
        assert_eq!(stats.instance_bytes, 0);
        assert!(!state.paths.is_active());
    }
    #[test]
    fn spatial_admission_uploads_the_camera_and_keeps_depth_order_current() {
        use super::{DepthDraw, FrameChanges, FrameState, SpatialGpuState};
        use noon_core::{
            Color, SemanticObjectRole, SemanticObjectState, SemanticPaint, SemanticProjection3D,
            SemanticStore, StoredGeometry,
        };

        let mut store = SemanticStore::new();
        let handle = store.insert_geometry_mesh(
            MeshResource::new(
                vec![
                    SemanticVec3::new(-1.0, -1.0, 0.0),
                    SemanticVec3::new(1.0, -1.0, 0.0),
                    SemanticVec3::new(0.0, 1.0, 0.0),
                ],
                None,
                vec![0, 1, 2],
            )
            .unwrap(),
        );
        let mut camera = SemanticObjectState::new(StoredGeometry::Circle { radius: 0.0 });
        camera.set_role(SemanticObjectRole::Camera3D);
        camera
            .set_camera_projection(Some(SemanticProjection3D::Orthographic {
                height: 6.0,
                near: 0.1,
                far: 30.0,
            }))
            .unwrap();
        camera.transform.translation = SemanticVec3::new(0.0, 0.0, 5.0);
        let camera = store.insert_semantic_object(camera);
        store.attach_semantic_object(camera).unwrap();
        for color in [Color::RED, Color::BLUE] {
            let mut face = SemanticObjectState::new(StoredGeometry::Resource(handle));
            face.style.fill = Some(SemanticPaint::Solid(color));
            face.style.fill_opacity = 0.5;
            face.style.stroke = None;
            let face = store.insert_semantic_object(face);
            store.attach_semantic_object(face).unwrap();
        }
        let (compiled, _) = noon_compile::lower_semantic_execution(
            &store,
            &mut noon_compile::SemanticExecutionIndex::new(),
        )
        .unwrap()
        .into_parts();
        let scene = noon_runtime::SceneInstance::new(compiled);
        let mut order = scene.painter_order().to_vec();
        let mut expected: Vec<_> = order
            .iter()
            .filter(|&&row| {
                scene.frame().objects[row as usize]
                    .spatial
                    .as_ref()
                    .is_some_and(|spatial| spatial.draw_kind.is_mesh())
            })
            .map(|&row| DepthDraw::Mesh(row as usize))
            .collect();
        assert_eq!(expected.len(), 2);
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let mut state = SpatialGpuState::default();
        let camera =
            super::super::Camera2D::new(noon_core::Vec2::ZERO, noon_core::Vec2::new(16.0, 9.0))
                .unwrap();
        let prepare = |state: &mut SpatialGpuState,
                       frame: &FrameState,
                       changes: &FrameChanges,
                       order: &[u32]| {
            state.prepare_frame(
                &device,
                &queue,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                [64, 64],
                frame,
                changes,
                super::SpatialResources {
                    geometries: scene.geometry_resources(),
                    texts: scene.text_resources(),
                    fonts: scene.font_resources(),
                    images: Some(scene.raster_image_resources()),
                },
                order,
                camera,
            )
        };
        let mut camera_only = scene.frame().clone();
        let face_rows: Vec<_> = expected.iter().map(|draw| draw.order_key().0).collect();
        for &row in &face_rows {
            camera_only.presences[row] = false;
        }
        prepare(&mut state, &camera_only, &FrameChanges::all(), &order).unwrap();
        assert!(state.gpu.is_none());
        let stats = prepare(
            &mut state,
            scene.frame(),
            &FrameChanges::objects(face_rows),
            &order,
        )
        .unwrap();
        assert_eq!(stats.camera_bytes, size_of::<[f32; 16]>());
        let observed_order = |state: &SpatialGpuState| {
            state
                .depth_order
                .iter()
                .map(|entry| entry.draw)
                .collect::<Vec<_>>()
        };
        assert_eq!(observed_order(&state), expected);
        let storage = (state.depth_order.as_ptr(), state.depth_order.capacity());
        order.reverse();
        expected.reverse();
        let stats = prepare(&mut state, scene.frame(), &FrameChanges::all(), &order).unwrap();
        assert_eq!(
            observed_order(&state),
            expected,
            "full publication must refresh depth ties"
        );
        assert_eq!(stats.bytes_uploaded(), 0);
        assert_eq!(stats.resident_meshes, 1);
        assert_eq!(stats.resident_instances, 2);

        // Pose changes override authored tie order; camera motion must refresh
        // those keys without rebuilding geometry or the ordering allocation.
        let mut frame = scene.frame().clone();
        let farther_row = expected[1].order_key().0;
        frame.objects[farther_row]
            .spatial
            .as_mut()
            .unwrap()
            .world
            .translation
            .z = -1.0;
        let stats = prepare(
            &mut state,
            &frame,
            &FrameChanges::objects(vec![farther_row]),
            &order,
        )
        .unwrap();
        expected.reverse();
        assert_eq!(observed_order(&state), expected);
        assert_eq!(stats.geometry_bytes, 0);

        let camera_row = frame
            .objects
            .iter()
            .position(|object| object.camera_projection().is_some())
            .unwrap();
        let world = &mut frame.objects[camera_row].spatial.as_mut().unwrap().world;
        world.translation.z = -5.0;
        world.rotation = noon_core::SemanticRotation3D::from_axis_angle(
            SemanticVec3::new(0.0, 1.0, 0.0),
            std::f64::consts::PI,
        )
        .unwrap();
        let stats = prepare(
            &mut state,
            &frame,
            &FrameChanges::objects(vec![camera_row]),
            &order,
        )
        .unwrap();
        expected.reverse();
        assert_eq!(observed_order(&state), expected);
        assert_eq!(stats.geometry_bytes, 0);
        assert_eq!(stats.instance_bytes, 0);
        assert_eq!(stats.camera_bytes, std::mem::size_of::<[f32; 16]>());
        assert_eq!(
            (state.depth_order.as_ptr(), state.depth_order.capacity()),
            storage
        );

        // A spatial Create fill joins the same ordered pass during its fade.
        let row = farther_row;
        let object = &mut frame.objects[row];
        object.content =
            noon_core::ObjectContentRef::Geometry(noon_core::GeometryRef::rectangle(2.0, 1.0));
        object.spatial.as_mut().unwrap().draw_kind = noon_compile::CompiledSpatialDrawKind::Planar;
        object.style = noon_core::Style {
            stroke: Some(Color::WHITE),
            ..noon_core::Style::default()
        };
        let changes = FrameChanges::objects(vec![row]);
        let path = DepthDraw::Path(super::DrawId { row, item: 0 });
        for (step, reveal) in [0.0, 0.25, 0.75, 1.0, 0.5, 0.0].into_iter().enumerate() {
            frame.reveals[row] = reveal;
            let stats = prepare(&mut state, &frame, &changes, &order).unwrap();
            assert_eq!(
                observed_order(&state).contains(&path),
                reveal > 0.0 && reveal < 1.0
            );
            if step > 0 {
                assert_eq!(stats.geometry_bytes, 0);
            }
        }
    }
}
