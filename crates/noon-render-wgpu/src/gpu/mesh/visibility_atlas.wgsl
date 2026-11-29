// Each packed tile contains one material fragment per pixel. Tile lists retain
// the authored order for fragments with the same depth.
@group(0) @binding(0) var pixels: texture_2d<f32>;
@group(0) @binding(1) var depths: texture_2d<u32>;
@group(0) @binding(2) var headers: texture_2d<u32>;
@group(0) @binding(3) var<uniform> atlas: vec4<u32>;

struct CopyOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) offset: vec2<i32>,
};

fn tile_origin(slot: u32) -> vec2<u32> {
    let columns = atlas.x / atlas.z;
    return vec2(slot % columns, slot / columns) * atlas.z;
}

@vertex fn copy_vertex(@builtin(vertex_index) index: u32, @location(0) source: vec2<u32>,
                       @location(1) slot: u32) -> CopyOutput {
    let corners = array<vec2<u32>, 6>(vec2(0u, 0u), vec2(1u, 0u), vec2(1u, 1u),
                                     vec2(0u, 0u), vec2(1u, 1u), vec2(0u, 1u));
    let destination = tile_origin(slot);
    let uv = vec2<f32>(destination + corners[index] * atlas.z) / vec2<f32>(atlas.xy);
    return CopyOutput(vec4(uv * vec2(2., -2.) + vec2(-1., 1.), 0., 1.),
                      vec2<i32>(source) - vec2<i32>(destination));
}

struct CopyPixel {
    @location(0) color: vec4<f32>,
    @location(1) depth: u32,
};

@fragment fn copy_pixel(input: CopyOutput) -> CopyPixel {
    let p = vec2<i32>(input.position.xy) + input.offset;
    return CopyPixel(textureLoad(pixels, p, 0), textureLoad(depths, p, 0).x);
}

@vertex fn fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32((i << 1u) & 2u) * 2. - 1., f32(i & 2u) * 2. - 1., 0., 1.);
}

fn sample_address(slot: u32, local: vec2<u32>) -> vec2<i32> {
    return vec2<i32>(tile_origin(slot) + local);
}

// Unbounded overlap. Each fragment contributes its premultiplied color times
// the fraction transmitted by every layer in front of it.
fn deep_color(span: vec2<u32>, local: vec2<u32>) -> vec4<f32> {
    var result = vec4(0.);
    for (var i = 0u; i < span.y; i++) {
        let address = sample_address(span.x + i, local);
        let color = textureLoad(pixels, address, 0);
        if color.a == 0. { continue; }
        let depth = textureLoad(depths, address, 0).x;
        var transmission = 1.;
        for (var j = 0u; j < span.y; j++) {
            let other = sample_address(span.x + j, local);
            let z = textureLoad(depths, other, 0).x;
            if z < depth || (z == depth && j > i) {
                transmission *= 1. - textureLoad(pixels, other, 0).a;
            }
        }
        result += transmission * color;
    }
    return result;
}

@fragment fn resolve(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let span = textureLoad(headers, vec2<i32>(pixel / atlas.z), 0).xy;
    let local = pixel % vec2(atlas.z);
    var colors: array<vec4<f32>, 8>;
    var depths_at_pixel: array<u32, 8>;
    var count = 0u;
    for (var i = 0u; i < span.y; i++) {
        let address = sample_address(span.x + i, local);
        let color = textureLoad(pixels, address, 0);
        if color.a == 0. { continue; }
        if count == 8u { return deep_color(span, local); }
        let depth = textureLoad(depths, address, 0).x;
        var j = count;
        while j > 0u {
            if depths_at_pixel[j - 1u] >= depth { break; }
            colors[j] = colors[j - 1u];
            depths_at_pixel[j] = depths_at_pixel[j - 1u];
            j--;
        }
        colors[j] = color;
        depths_at_pixel[j] = depth;
        count++;
    }
    var result = vec4(0.);
    for (var i = 0u; i < count; i++) {
        result = colors[i] + (1. - colors[i].a) * result;
    }
    return result;
}
