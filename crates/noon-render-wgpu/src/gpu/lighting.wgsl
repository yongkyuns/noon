const MAX_POINT_LIGHTS: u32 = 8u;
struct Lighting {
    position_enabled: vec4<f32>,
    color_intensity: vec4<f32>,
};
@group(0) @binding(1) var<uniform> lights: array<Lighting, MAX_POINT_LIGHTS>;
