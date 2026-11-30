// Seek-safe playback approximation. Estimate a local screen displacement
// between two sharp scene pictures, then integrate along the displacement.
@group(0) @binding(0) var sharp: texture_2d<f32>;
@group(0) @binding(1) var prior: texture_2d<f32>;
@group(0) @binding(2) var flow: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;
struct MotionBlurUniform {
    camera: vec4f,
    strength: f32,
}
@group(0) @binding(4) var<uniform> parameters: MotionBlurUniform;

@vertex
fn fullscreen(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4f {
    let xy = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
    return vec4f(xy[vertex], 0, 1);
}

fn intensity(tex: texture_2d<f32>, p: vec2i, limit: vec2i) -> f32 {
    return dot(textureLoad(tex, clamp(p, vec2i(0), limit), 0).rgb, vec3f(0.30, 0.56, 0.14));
}

fn sample_patch(tex: texture_2d<f32>, p: vec2i, limit: vec2i) -> vec4f {
    return vec4f(
        intensity(tex, p + vec2i(-3, -3), limit),
        intensity(tex, p + vec2i( 3, -3), limit),
        intensity(tex, p + vec2i(-3,  3), limit),
        intensity(tex, p + vec2i( 3,  3), limit)
    );
}

fn error_at(sample_color: vec4f, p: vec2i, offset: vec2i, limit: vec2i) -> f32 {
    let difference = abs(sample_color - sample_patch(prior, p + offset, limit));
    // Resolve ambiguous matches toward the shortest flow, e.g. along an edge.
    return dot(difference, vec4f(0.25)) + 0.00027 * dot(abs(vec2f(offset)), vec2f(1));
}

@fragment
fn estimate(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let limit = vec2i(textureDimensions(sharp)) - vec2i(1);
    let p = min(vec2i(pos.xy) * 6 + vec2i(3), limit);
    let sample_color = sample_patch(sharp, p, limit);
    let no_motion = error_at(sample_color, p, vec2i(0), limit);
    var best_error = no_motion;
    var best = vec2i(0);
    if no_motion > 0.012 {
        // Reproject the effective 2D camera first. A close match gives a
        // consistent vector on thin lines and repeating patterns. Independent
        // movement still uses the same bounded image search below.
        let centered = vec2f(p) - 0.5 * vec2f(limit + vec2i(1));
        let hint = parameters.camera.xy + centered * parameters.camera.zw;
        if all(abs(hint) <= vec2f(64.0)) && dot(hint, hint) >= 1.0 {
            let prior_center = vec2f(p) + hint;
            if any(prior_center < vec2f(3.0)) || any(prior_center > vec2f(limit) - 3.0) {
                return vec4f(vec2f(128.0 / 255.0), 0.0, 1.0);
            }
            let camera_error = error_at(sample_color, p, vec2i(round(hint)), limit);
            if camera_error < 0.026 && camera_error + 0.012 < no_motion {
                return vec4f((clamp(hint, vec2f(-20.0), vec2f(20.0)) + 128.0) / 255.0, 0.0, 1.0);
            }
        }
        // Search a wider neighborhood before refining. Small greedy searches
        // can lock onto a nearby window or miss a fast-moving silhouette.
        for (var y = -2; y <= 2; y++) {
            for (var x = -2; x <= 2; x++) {
                if x == 0 && y == 0 { continue; }
                let candidate = vec2i(x, y) * 16;
                let error = error_at(sample_color, p, candidate, limit);
                if error < best_error {
                    best_error = error;
                    best = candidate;
                }
            }
        }
        for (var level = 0; level < 2; level++) {
            let step = array(5, 1)[level];
            let center = best;
            for (var y = -1; y <= 1; y++) {
                for (var x = -1; x <= 1; x++) {
                    if x == 0 && y == 0 { continue; }
                    let candidate = center + vec2i(x, y) * step;
                    let error = error_at(sample_color, p, candidate, limit);
                    if error < best_error {
                        best_error = error;
                        best = candidate;
                    }
                }
            }
        }
    }
    // Similar pictures and unreliable matches leave the sharp picture alone.
    let trust = smoothstep(0.010, 0.042, no_motion - best_error)
              * (1.0 - smoothstep(0.045, 0.17, best_error));
    return vec4f((vec2f(best) * trust + 128.0) / 255.0, 0.0, 1.0);
}

fn to_linear(value: vec3f) -> vec3f {
    return select(pow((value + 0.055) / 1.055, vec3f(2.4)),
                  value / 12.92, value <= vec3f(0.04045));
}

fn to_encoded(value: vec3f) -> vec3f {
    return select(1.055 * pow(max(value, vec3f(0.0)), vec3f(1.0 / 2.4)) - 0.055,
                  12.92 * value, value <= vec3f(0.0031308));
}

fn displacement_at(uv: vec2f) -> vec2f {
    return textureSampleLevel(flow, linear_sampler, uv, 0).xy * 255.0 - 128.0;
}

fn exposed(pos: vec2f, linear_store: bool) -> vec4f {
    let size = vec2f(textureDimensions(sharp));
    let pixel = textureLoad(sharp, vec2i(pos), 0);
    var displacement = displacement_at(pos / size);
    if dot(displacement, displacement) < 4.0 {
        // A moving edge can uncover a pixel without leaving a reliable match
        // at that pixel. Borrow nearby motion only if the picture changed here.
        let previous_pixel = textureLoad(prior, vec2i(pos), 0);
        let change = dot(abs(previous_pixel.rgb - pixel.rgb), vec3f(0.30, 0.56, 0.14));
        if change > 0.035 {
            let offsets = array(vec2f(-6, 0), vec2f(6, 0), vec2f(0, -6), vec2f(0, 6));
            for (var i = 0; i < 4; i++) {
                let candidate = displacement_at((pos + offsets[i]) / size);
                if dot(candidate, candidate) > dot(displacement, displacement) {
                    displacement = candidate;
                }
            }
        }
    }
    if dot(displacement, displacement) < 0.75 {
        return vec4f(select(pixel.rgb, to_linear(pixel.rgb), linear_store), pixel.a);
    }
    var rgb = to_linear(pixel.rgb);
    var alpha = pixel.a;
    // Scale the bounded exposure after estimating motion, so strength
    // has the same meaning on a fast pan as on a moving object.
    let axis_motion = max(abs(displacement.x), abs(displacement.y));
    let radius = displacement * min(1.68, 28.0 / axis_motion) * parameters.strength;
    let half_taps = clamp(i32(ceil(max(abs(radius.x), abs(radius.y)) / 2.0)), 1, 14);
    for (var i = 1; i <= half_taps; i++) {
        let tap = radius * (f32(i) / f32(half_taps)) / size;
        let a = textureSampleLevel(sharp, linear_sampler, pos / size + tap, 0);
        let b = textureSampleLevel(sharp, linear_sampler, pos / size - tap, 0);
        rgb += to_linear(a.rgb) + to_linear(b.rgb);
        alpha += a.a + b.a;
    }
    let samples = f32(half_taps * 2 + 1);
    rgb /= samples;
    return vec4f(select(to_encoded(rgb), rgb, linear_store), alpha / samples);
}

@fragment
fn blur_linear(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return exposed(pos.xy, true);
}

@fragment
fn blur_encoded(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return exposed(pos.xy, false);
}

@fragment
fn copy_linear(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let pixel = textureLoad(sharp, vec2i(pos.xy), 0);
    return vec4f(to_linear(pixel.rgb), pixel.a);
}

@fragment
fn copy_encoded(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return textureLoad(sharp, vec2i(pos.xy), 0);
}
