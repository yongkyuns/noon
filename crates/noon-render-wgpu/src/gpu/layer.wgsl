// All captures use premultiplied color and window-space depth.
struct LayerSample {
    @location(0) color: vec4<f32>,
    @location(1) depth: u32,
};

fn layer_sample(color: vec4<f32>, z: f32, edge: bool, premultiplied: bool) -> LayerSample {
    // Match the fixed overlay bias used by the screen-space border pipeline.
    let adjusted = max(0., z - select(0., 16. / 16777215., edge));
    let rgb = select(color.rgb * color.a, color.rgb, premultiplied);
    return LayerSample(vec4(rgb, color.a), bitcast<u32>(adjusted));
}
