struct ImageMapping {
    u: vec4<f32>,
    v: vec4<f32>,
    sampling: u32,
    address: u32,
    grid: vec2<u32>,
};
@group(1) @binding(0) var<uniform> mapping: ImageMapping;
@group(2) @binding(0) var mesh_image: texture_2d<f32>;
struct TexturedVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world_position: vec3<f32>,
    @location(2) world_normal: vec3<f32>,
    @location(3) point_lit: f32,
    @location(4) uv: vec2<f32>,
};
fn textured_vertex(input: VertexInput, uv: vec2<f32>) -> TexturedVertex {
    let mesh = mesh_vertex(input);
    let point = vec3(uv, 1.0);
    return TexturedVertex(mesh.position, mesh.color, mesh.world_position, mesh.world_normal, mesh.point_lit,
        vec2(dot(mapping.u.xyz, point), dot(mapping.v.xyz, point)));
}
@vertex fn vs_texture(input: VertexInput, @builtin(vertex_index) index: u32) -> TexturedVertex {
    let stride = mapping.grid.y + 1u;
    return textured_vertex(input, vec2<f32>(vec2(index / stride, index % stride)) / vec2<f32>(mapping.grid));
}
@vertex fn vs_texture_uv(input: VertexInput, @location(10) uv: vec2<f32>) -> TexturedVertex {
    return textured_vertex(input, uv);
}
fn texture_sample_color(input: TexturedVertex) -> vec4<f32> {
    if mapping.u.w == 1.0 && (any(input.uv < vec2(0.0)) || any(input.uv > vec2(1.0))) { discard; }
    let color = raster_sample(mesh_image, input.uv, textureDimensions(mesh_image), mapping.sampling, mapping.address, 1.0);
    if color.a <= 0.0 { discard; }
    return mesh_shading(VertexOutput(input.position, input.color, input.world_position, input.world_normal, input.point_lit, 0.0),
        vec4(color.rgb / color.a, color.a * input.color.a));
}
@fragment fn fs_texture(input: TexturedVertex) -> @location(0) vec4<f32> {
    return texture_sample_color(input);
}
@fragment fn capture_texture(input: TexturedVertex) -> LayerSample {
    return layer_sample(texture_sample_color(input), input.position.z, false, false);
}
