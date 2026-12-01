struct Camera {
    center: vec2<f32>,
    clip_scale: vec2<f32>,
    viewport_size: vec2<f32>,
    padding: vec2<f32>,
};

@group(0) @binding(0)
var<uniform> camera: Camera;

const POLYGON_COVERAGE_FLAG: u32 = 33554432u;
const POLYGON_QUAD_FLAG: u32 = 67108864u;
const POLYGON_CORNER_SHIFT: u32 = 27u;
const POLYGON_TIGHT_FLAG: u32 = 536870912u;
const STROKE_FLOW_FLAG: u32 = 1073741824u;
const DOT_OWNER: u32 = 5u;
const PATH_PROGRESS_MASK: u32 = 33554431u;
const PATH_BACKGROUND_STROKE_FLAG: u32 = 2147483648u;

struct PathVertexInput {
    @location(0) local: vec2<f32>,
    @location(1) target_local: vec2<f32>,
    @location(2) surface_and_progress: vec2<u32>,
    @location(3) translation: vec2<f32>,
    @location(4) scale: vec2<f32>,
    @location(5) rotation: f32,
    @location(6) fill: vec4<f32>,
    @location(7) stroke: vec4<f32>,
    @location(8) metrics: vec2<f32>,
    @location(9) flags: vec2<u32>,
    @location(10) path_params: vec2<f32>,
    @location(11) polygon_b: vec4<f32>,
    @location(12) polygon_c: vec4<f32>,
    @location(13) polygon_d: vec4<f32>,
    @location(14) background_stroke: vec4<f32>,
    @location(15) stroke_flow: vec4<f32>,
};

struct PathVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) path_progress: f32,
    @location(2) reveal: f32,
    @location(3) is_stroke: f32,
    @location(10) path_distance: f32,
    @location(11) @interpolate(flat) stroke_flow: vec4<f32>,
    @location(12) flow_local: vec2<f32>,
    @location(4) @interpolate(flat) polygon_a: vec2<f32>,
    @location(5) @interpolate(flat) polygon_b: vec2<f32>,
    @location(6) @interpolate(flat) polygon_c: vec2<f32>,
    @location(7) @interpolate(flat) polygon_d: vec2<f32>,
    @location(8) @interpolate(flat) polygon_count: u32,
};

struct CompactPathVertexInput {
    @location(0) local: vec2<f32>,
    @location(1) target_local: vec2<f32>,
    @location(2) surface_and_progress: vec2<u32>,
    @location(3) translation: vec2<f32>,
    @location(4) scale: vec2<f32>,
    @location(5) rotation: f32,
    @location(6) fill: vec4<f32>,
    @location(7) stroke: vec4<f32>,
    @location(8) metrics: vec2<f32>,
    @location(9) flags: vec2<u32>,
    @location(10) path_params: vec2<f32>,
    @location(14) background_stroke: vec4<f32>,
    @location(15) stroke_flow: vec4<f32>,
};

// Ordinary tessellated paths never use polygon coverage. Keep their stage
// interface small instead of transporting four unused polygon corners and
// routing every fragment through the polygon clipping shader.
struct CompactPathVertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) path_progress: f32,
    @location(2) reveal: f32,
    @location(3) is_stroke: f32,
    @location(10) path_distance: f32,
    @location(11) @interpolate(flat) stroke_flow: vec3<f32>,
};

fn transform_path_point(local: vec2<f32>, input: PathVertexInput) -> vec2<f32> {
    let c = cos(input.rotation);
    let s = sin(input.rotation);
    let scaled = local * input.scale;
    return vec2<f32>(
        c * scaled.x - s * scaled.y,
        s * scaled.x + c * scaled.y,
    ) + input.translation;
}

fn world_to_pixel(world: vec2<f32>) -> vec2<f32> {
    let clip = (world - camera.center) * camera.clip_scale;
    return vec2<f32>(
        (clip.x + 1.0) * camera.viewport_size.x * 0.5,
        (1.0 - clip.y) * camera.viewport_size.y * 0.5,
    );
}

fn pixel_to_clip(pixel: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        pixel.x * 2.0 / camera.viewport_size.x - 1.0,
        1.0 - pixel.y * 2.0 / camera.viewport_size.y,
    );
}

// Expand a convex stroke quad by a pixel guard along its own perimeter. This
// keeps thin diagonal strokes thin instead of shading their entire bounding box.
fn padded_stroke_corner(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, d: vec2<f32>, corner: u32) -> vec2<f32> {
    var p = a;
    var previous = d;
    var next = b;
    switch corner {
        case 1u: { p = b; previous = a; next = c; }
        case 2u: { p = c; previous = b; next = d; }
        case 3u: { p = d; previous = c; next = a; }
        default: {}
    }
    let incoming = p - previous;
    let outgoing = next - p;
    let incoming_length = length(incoming);
    let outgoing_length = length(outgoing);
    let ab = b - a;
    let ac = c - a;
    let ad = d - a;
    let area = ab.x * ac.y - ab.y * ac.x + ac.x * ad.y - ac.y * ad.x;
    if min(incoming_length, outgoing_length) > 0.000001 && abs(area) > 0.000001 {
        let winding = select(-1.0, 1.0, area > 0.0);
        let n0 = vec2<f32>(incoming.y, -incoming.x) * (winding / incoming_length);
        let n1 = vec2<f32>(outgoing.y, -outgoing.x) * (winding / outgoing_length);
        let bisector = n0 + n1;
        let denominator = dot(bisector, n0);
        if denominator > 0.000001 {
            return p + bisector * (1.25 / denominator);
        }
    }
    let minimum = min(a, min(b, min(c, d))) - vec2<f32>(1.25);
    let maximum = max(a, max(b, max(c, d))) + vec2<f32>(1.25);
    return mix(minimum, maximum, vec2<f32>(
        select(0.0, 1.0, corner == 1u || corner == 2u),
        select(0.0, 1.0, corner >= 2u)));
}

// The common authored phase uses one quotient. Large finite phases use binary
// remainder so phase/period never overflows. Float bits select the initial
// divisor without ES 3.10 decomposition built-ins. The 278-step bounds cover
// every f32 exponent difference, including subnormals; only vertices run this.
// Keep these pure stages shallow: Naga recursively validates control-flow
// blocks on the browser's WASM stack before compiling a WebGL shader.
fn scaled_phase_remainder(value: f32, divisor: f32, exponent: i32) -> f32 {
    var remainder = value;
    var scaled_period = divisor;
    var power = exponent;
    for (var step = 0u; step < 278u && power >= 0; step += 1u) {
        if remainder >= scaled_period { remainder -= scaled_period; }
        scaled_period *= 0.5;
        power -= 1;
    }
    return remainder;
}

fn positive_phase_remainder(value: f32, period: f32) -> f32 {
    if value < period { return value; }
    let quotient = value / period;
    if quotient < 1024.0 { return value - floor(quotient) * period; }
    let numerator_bits = bitcast<u32>(value);
    let denominator_bits = bitcast<u32>(period);
    if (denominator_bits & 0x7f800000u) != 0u {
        // Both operands are positive and normal here. Keep the
        // divisor's significand and move it to the numerator's binade.
        var scaled_bits = (numerator_bits & 0x7f800000u)
            | (denominator_bits & 0x007fffffu);
        if scaled_bits > numerator_bits { scaled_bits -= 0x00800000u; }
        let power = i32(scaled_bits >> 23u) - i32(denominator_bits >> 23u);
        return scaled_phase_remainder(value, bitcast<f32>(scaled_bits), power);
    }
    // Subnormals have no implicit leading bit. Exact doubling normalizes
    // them without assuming that bit or overflowing.
    var scaled_period = period;
    var power = 0;
    for (var step = 0u; step < 278u; step += 1u) {
        if scaled_period > value * 0.5 { break; }
        scaled_period *= 2.0;
        power += 1;
    }
    return scaled_phase_remainder(value, scaled_period, power);
}

fn physical_phase_remainder(value: f32, period: f32) -> f32 {
    var remainder = positive_phase_remainder(abs(value), period);
    if value < 0.0 && remainder > 0.0 { remainder = period - remainder; }
    return select(remainder, 0.0, remainder >= period);
}

// Keep corner recovery outside the coverage-mode branches. Naga validates each
// function separately, so the switch does not deepen the browser's WASM stack.
fn tessellated_path_point(local: vec2<f32>, input: PathVertexInput, morph: f32, packed_stroke: bool) -> vec2<f32> {
    if !packed_stroke { return local; }
    let corner = (input.surface_and_progress.x >> POLYGON_CORNER_SHIFT) & 3u;
    switch corner {
        case 1u: { return mix(input.polygon_b.xy, input.polygon_b.zw, morph); }
        case 2u: { return mix(input.polygon_c.xy, input.polygon_c.zw, morph); }
        case 3u: { return mix(input.polygon_d.xy, input.polygon_d.zw, morph); }
        default: { return local; }
    }
}

fn path_vertex(input: PathVertexInput) -> PathVertexOutput {
    let is_stroke = (input.surface_and_progress.x & 1u) == 1u;
    let encoded_progress = (input.surface_and_progress.x & PATH_PROGRESS_MASK) >> 1u;
    var path_progress = f32(encoded_progress) / 16777215.0;
    let morph = clamp(input.path_params.y, 0.0, 1.0);
    let reveal = clamp(input.path_params.x, 0.0, 1.0);
    let local = mix(input.local, input.target_local, morph);
    let packed_polygon = (input.surface_and_progress.x & POLYGON_COVERAGE_FLAG) != 0u;
    // Partial stroke reveals retain the original tessellation and progress
    // interpolation. Fully revealed static strokes use area coverage.
    let foreground = is_stroke && (input.surface_and_progress.x & PATH_BACKGROUND_STROKE_FLAG) == 0u
        && (input.flags.y & 1u) != 0u;
    let distance = bitcast<f32>(input.surface_and_progress.y);
    let flow_piece = (input.surface_and_progress.x & STROKE_FLOW_FLAG) != 0u;
    let patterned = foreground && input.stroke_flow.y > 0.0 && (distance >= 0.0 || flow_piece);
    let dot_piece = flow_piece && packed_polygon;
    var flow = vec4<f32>(0.0);
    if patterned && flow_piece {
        flow = input.stroke_flow;
        let contour = input.polygon_d.xy;
        if contour.y > 0.0 {
            let repeats = max(1.0, floor(contour.y / flow.y + 0.5));
            let fitted_period = contour.y / repeats;
            flow.x *= fitted_period / flow.y;
            flow.y = fitted_period;
        }
        // Phase stays physical until this per-contour reduction. Reducing by
        // the authored period on the CPU would change speed on fitted loops.
        // Reduce operands separately: even two finite physical coordinates can
        // overflow when subtracting a large positive prefix from negative phase.
        let relative = physical_phase_remainder(flow.z, flow.y)
            - physical_phase_remainder(contour.x, flow.y);
        flow.z = select(relative, relative + flow.y, relative < 0.0);
    }
    // A padded coverage quad is not the original distance interpolation domain.
    // For patterned foreground only, recover the original tessellation corners,
    // just as the existing partial reveal does. Fill/rail/ordinary strokes retain
    // their unchanged area coverage path.
    let exact_polygon = packed_polygon && !flow_piece && (!is_stroke || reveal >= 1.0) && !patterned;

    var output: PathVertexOutput;
    output.flow_local = vec2<f32>(0.0);
    if dot_piece {
        let start = input.polygon_b.xy;
        let end = input.polygon_b.zw;
        let delta = end - start;
        let tangent = delta / max(length(delta), 0.00000001);
        let along = tangent * input.stroke_flow.w;
        let across = vec2<f32>(-tangent.y, tangent.x) * input.stroke_flow.w;
        let a = world_to_pixel(transform_path_point(start - along - across, input));
        let b = world_to_pixel(transform_path_point(end + along - across, input));
        let c = world_to_pixel(transform_path_point(end + along + across, input));
        let d = world_to_pixel(transform_path_point(start - along + across, input));
        let corner = (input.surface_and_progress.x >> POLYGON_CORNER_SHIFT) & 3u;
        let pixel = padded_stroke_corner(a, b, c, d, corner);
        let world = pixel_to_clip(pixel) / camera.clip_scale + camera.center;
        let translated = world - input.translation;
        let cosine = cos(input.rotation);
        let sine = sin(input.rotation);
        let safe_scale = select(vec2<f32>(-0.00000001), vec2<f32>(0.00000001), input.scale >= vec2<f32>(0.0));
        let scale = select(input.scale, safe_scale, abs(input.scale) < vec2<f32>(0.00000001));
        output.flow_local = vec2<f32>(cosine * translated.x + sine * translated.y,
            -sine * translated.x + cosine * translated.y) / scale;
        let progress = dot(output.flow_local - start, delta) / max(dot(delta, delta), 0.0000000000000001);
        path_progress = mix(input.polygon_c.z, input.polygon_c.w, progress);
        output.position = vec4<f32>(pixel_to_clip(pixel), 0.0, 1.0);
        output.polygon_a = start;
        output.polygon_b = end;
        output.polygon_c = input.polygon_c.xy - vec2<f32>(input.polygon_d.x);
        output.polygon_d = input.polygon_d.yw;
        output.polygon_count = DOT_OWNER;
    } else if exact_polygon {
        let a = world_to_pixel(transform_path_point(local, input));
        let b = world_to_pixel(transform_path_point(mix(input.polygon_b.xy, input.polygon_b.zw, morph), input));
        let c = world_to_pixel(transform_path_point(mix(input.polygon_c.xy, input.polygon_c.zw, morph), input));
        let d = world_to_pixel(transform_path_point(mix(input.polygon_d.xy, input.polygon_d.zw, morph), input));
        let is_quad = (input.surface_and_progress.x & POLYGON_QUAD_FLAG) != 0u;
        let minimum = min(a, min(b, min(c, d))) - vec2<f32>(1.0);
        let maximum = max(a, max(b, max(c, d))) + vec2<f32>(1.0);
        let corner = (input.surface_and_progress.x >> POLYGON_CORNER_SHIFT) & 3u;
        // Matches TRIANGLE_QUAD and TRIANGLE_QUAD_INDICES: lower-left,
        // lower-right, upper-right, upper-left.
        let quad_position = vec2<f32>(
            select(0.0, 1.0, corner == 1u || corner == 2u),
            select(0.0, 1.0, corner >= 2u),
        );
        var pixel = mix(minimum, maximum, quad_position);
        if (input.surface_and_progress.x & POLYGON_TIGHT_FLAG) != 0u {
            pixel = padded_stroke_corner(a, b, c, d, corner);
        }
        output.position = vec4<f32>(pixel_to_clip(pixel), 0.0, 1.0);
        output.polygon_a = a;
        output.polygon_b = b;
        output.polygon_c = c;
        output.polygon_d = d;
        output.polygon_count = select(3u, 4u, is_quad);
    } else {
        let point = tessellated_path_point(local, input, morph, packed_polygon && is_stroke && !flow_piece);
        let world = transform_path_point(point, input);
        output.position = vec4<f32>((world - camera.center) * camera.clip_scale, 0.0, 1.0);
        output.polygon_a = vec2<f32>(0.0);
        output.polygon_b = vec2<f32>(0.0);
        output.polygon_c = vec2<f32>(0.0);
        output.polygon_d = vec2<f32>(0.0);
        output.polygon_count = 0u;
    }

    let fill_enabled = (input.flags.x & 1u) != 0u;
    let stroke_enabled = (input.flags.y & 1u) != 0u;
    let is_background_stroke = (input.surface_and_progress.x & PATH_BACKGROUND_STROKE_FLAG) != 0u;
    let derive_creation_stroke = reveal < 1.0 && fill_enabled && !stroke_enabled && !is_background_stroke;
    let authored_enabled = is_background_stroke || select(fill_enabled, stroke_enabled, is_stroke);
    var enabled = authored_enabled || (is_stroke && derive_creation_stroke);
    if flow_piece {
        let dotted_foreground = patterned && input.stroke_flow.w > 0.0;
        enabled = enabled && select(!dotted_foreground, dotted_foreground, dot_piece);
        enabled = enabled && (!dot_piece || all(input.scale != vec2<f32>(0.0)));
    }
    let authored_color = select(
        select(input.fill, input.stroke, is_stroke),
        input.background_stroke,
        is_background_stroke,
    );
    let color = select(authored_color, input.fill, is_stroke && derive_creation_stroke);
    var creation_outline_alpha = 1.0;
    if is_stroke && derive_creation_stroke {
        creation_outline_alpha = 1.0 - smoothstep(0.75, 1.0, reveal);
    }
    output.color = select(
        vec4<f32>(0.0),
        cairo_source_color(color, input.metrics.y * creation_outline_alpha),
        enabled,
    );
    output.path_progress = path_progress;
    output.reveal = reveal;
    output.is_stroke = select(0.0, 1.0, is_stroke);
    output.path_distance = select(distance - input.polygon_d.x, input.polygon_d.z, dot_piece);
    output.stroke_flow = flow;
    return output;
}

@vertex
fn vs_path_compact(input: CompactPathVertexInput) -> CompactPathVertexOutput {
    let is_stroke = (input.surface_and_progress.x & 1u) == 1u;
    let encoded_progress = (input.surface_and_progress.x & PATH_PROGRESS_MASK) >> 1u;
    let path_progress = f32(encoded_progress) / 16777215.0;
    let reveal = clamp(input.path_params.x, 0.0, 1.0);
    let local = mix(input.local, input.target_local, clamp(input.path_params.y, 0.0, 1.0));
    let c = cos(input.rotation);
    let s = sin(input.rotation);
    let scaled = local * input.scale;
    let world = vec2<f32>(c * scaled.x - s * scaled.y, s * scaled.x + c * scaled.y) + input.translation;
    let fill_enabled = (input.flags.x & 1u) != 0u;
    let stroke_enabled = (input.flags.y & 1u) != 0u;
    let is_background_stroke = (input.surface_and_progress.x & PATH_BACKGROUND_STROKE_FLAG) != 0u;
    let derive_creation_stroke = reveal < 1.0 && fill_enabled && !stroke_enabled && !is_background_stroke;
    let authored_enabled = is_background_stroke || select(fill_enabled, stroke_enabled, is_stroke);
    let enabled = authored_enabled || (is_stroke && derive_creation_stroke);
    let authored_color = select(
        select(input.fill, input.stroke, is_stroke),
        input.background_stroke,
        is_background_stroke,
    );
    let color = select(authored_color, input.fill, is_stroke && derive_creation_stroke);
    var creation_outline_alpha = 1.0;
    if is_stroke && derive_creation_stroke {
        creation_outline_alpha = 1.0 - smoothstep(0.75, 1.0, reveal);
    }
    var output: CompactPathVertexOutput;
    output.position = vec4<f32>((world - camera.center) * camera.clip_scale, 0.0, 1.0);
    output.color = select(
        vec4<f32>(0.0),
        cairo_source_color(color, input.metrics.y * creation_outline_alpha),
        enabled,
    );
    output.path_progress = path_progress;
    output.reveal = reveal;
    output.is_stroke = select(0.0, 1.0, is_stroke);
    output.path_distance = bitcast<f32>(input.surface_and_progress.y);
    output.stroke_flow = select(vec3<f32>(0.0), input.stroke_flow.xyz,
        is_stroke && !is_background_stroke && stroke_enabled && output.path_distance >= 0.0);
    return output;
}

fn revealed_path_color(color: vec4<f32>, reveal: f32, is_stroke: f32, progress: f32, edge: f32) -> vec4<f32> {
    if reveal <= 0.0 {
        return vec4<f32>(0.0);
    }
    if reveal >= 1.0 {
        return color;
    }
    if is_stroke < 0.5 {
        // Bring in the fill while the authored border is revealed.
        return color * smoothstep(0.0, 1.0, reveal);
    }
    return color * (1.0 - smoothstep(reveal, reveal + edge, progress));
}

// Periodic box integration in the original physical-distance coordinate.
// The derivative is evaluated uniformly by each fragment entry before branches.
fn stroke_flow_coverage(distance: f32, flow: vec3<f32>, edge: f32) -> f32 {
    let period = flow.y;
    if period <= 0.0 {
        return 1.0;
    }
    if edge >= period * 16.0 {
        return flow.x / period;
    }
    let width = max(edge, 0.000001);
    let start = fract((distance - flow.z - width * 0.5) / period) * period;
    let end = start + width;
    let full_periods = floor(end / period);
    let remainder = end - full_periods * period;
    let covered = full_periods * flow.x + min(remainder, flow.x) - min(start, flow.x);
    return clamp(covered / width, 0.0, 1.0);
}

// Centers belong to [start,end), except the last open segment includes its
// endpoint. The whole Euclidean disc is painted by that one owner, including
// the part beyond a bend or closed seam. Geometry is independent of phase and
// repeat count; nearest-center lookup is constant work per fragment.
fn dot_owner_coverage(input: PathVertexOutput, pixel_width: vec2<f32>, pixel_area: f32) -> f32 {
    let flow = input.stroke_flow;
    if flow.y <= 0.0 || flow.w <= 0.0 { return 0.0; }
    let limits = input.polygon_c;
    let first = ceil((limits.x - flow.z) / flow.y);
    var last = ceil((limits.y - flow.z) / flow.y) - 1.0;
    if input.path_distance > 0.5 {
        last = floor((limits.y - flow.z) / flow.y);
    }
    if input.polygon_d.y > 0.5 {
        // The final closed owner receives the last of the fitted repeats even
        // when a center rounds exactly to L while approaching the seam.
        last = max(0.0, floor(input.polygon_d.x / flow.y + 0.5) - 1.0);
    }
    if last < first { return 0.0; }
    let delta = input.polygon_b - input.polygon_a;
    let projected = dot(input.flow_local - input.polygon_a, delta) / max(dot(delta, delta), 0.0000000000000001);
    let coordinate = mix(limits.x, limits.y, projected);
    let index = clamp(floor((coordinate - flow.z) / flow.y + 0.5), first, last);
    let center_distance = flow.z + index * flow.y;
    let center = mix(input.polygon_a, input.polygon_b, (center_distance - limits.x) / (limits.y - limits.x));
    let offset = input.flow_local - center;
    let radial = length(offset);
    let normal = select(vec2<f32>(1.0, 0.0), abs(offset) / max(radial, 0.00000001), radial > 0.00000001);
    let edge = max(0.5 * dot(normal, pixel_width), 0.000001);
    let coverage = 1.0 - smoothstep(flow.w - edge, flow.w + edge, radial);
    // A minified disc cannot cover more of one pixel than its whole area.
    // This also keeps a center-on-pixel subpixel dot from becoming opaque.
    let area_bound = 3.141592653589793 * flow.w * flow.w / max(pixel_area, 0.0000000000000001);
    return min(coverage, area_bound);
}

fn retained_stroke_coverage(input: PathVertexOutput, distance_edge: f32, pixel_dx: vec2<f32>, pixel_dy: vec2<f32>) -> f32 {
    if input.polygon_count == DOT_OWNER {
        let pixel_area = abs(pixel_dx.x * pixel_dy.y - pixel_dx.y * pixel_dy.x);
        return dot_owner_coverage(input, abs(pixel_dx) + abs(pixel_dy), pixel_area);
    }
    return stroke_flow_coverage(input.path_distance, input.stroke_flow.xyz, distance_edge);
}

@fragment
fn fs_path_compact(input: CompactPathVertexOutput) -> @location(0) vec4<f32> {
    let edge = max(fwidth(input.path_progress), 0.00001);
    let pattern = stroke_flow_coverage(input.path_distance, input.stroke_flow, fwidth(input.path_distance));
    return revealed_path_color(input.color, input.reveal, input.is_stroke, input.path_progress, edge) * pattern;
}

fn path_color(input: PathVertexOutput) -> vec4<f32> {
    // Fragment derivatives must execute in uniform control flow. `reveal` is an
    // interpolated input, so evaluate fwidth before any reveal-dependent branch.
    let edge = max(fwidth(input.path_progress), 0.00001);
    let pattern = retained_stroke_coverage(input, fwidth(input.path_distance), dpdx(input.flow_local), dpdy(input.flow_local));

    if input.reveal <= 0.0 {
        return vec4<f32>(0.0);
    }
    if input.polygon_count != 0u && input.polygon_count != DOT_OWNER {
        // The conservative quad covers every MSAA sample of candidate pixels.
        // Coverage is applied once from the exact pixel-box intersection rather
        // than multiplied by the hardware triangle sample mask.
        let pixel_minimum = floor(input.position.xy);
        let a = input.polygon_a - pixel_minimum;
        let b = input.polygon_b - pixel_minimum;
        let c = input.polygon_c - pixel_minimum;
        let d = input.polygon_d - pixel_minimum;
        let coverage = polygon_pixel_coverage(a, b, c, d, input.polygon_count);
        return revealed_path_color(input.color, input.reveal, input.is_stroke, input.path_progress, edge) * pattern * coverage;
    }
    return revealed_path_color(input.color, input.reveal, input.is_stroke, input.path_progress, edge) * pattern;
}

// Keep the bounded stroke integral in its own fragment entry. Ordinary curves
// and partially revealed tessellations do not inherit the clipping kernel's
// register footprint through a mixed covered-path batch.
fn path_stroke_color(input: PathVertexOutput) -> vec4<f32> {
    let edge = max(fwidth(input.path_progress), 0.00001);
    let pattern = retained_stroke_coverage(input, fwidth(input.path_distance), dpdx(input.flow_local), dpdy(input.flow_local));
    if input.reveal <= 0.0 {
        return vec4<f32>(0.0);
    }
    var coverage = 1.0;
    if input.polygon_count != 0u && input.polygon_count != DOT_OWNER {
        let pixel_minimum = floor(input.position.xy);
        coverage = polygon_perimeter_pixel_coverage(
            input.polygon_a - pixel_minimum,
            input.polygon_b - pixel_minimum,
            input.polygon_c - pixel_minimum,
            input.polygon_d - pixel_minimum,
            input.polygon_count,
        );
    }
    return revealed_path_color(input.color, input.reveal, input.is_stroke, input.path_progress, edge) * pattern * coverage;
}

@vertex
fn vs_path(input: PathVertexInput) -> PathVertexOutput {
    return path_vertex(input);
}
@fragment
fn fs_path(input: PathVertexOutput) -> @location(0) vec4<f32> {
    return path_color(input);
}
@fragment
fn fs_path_stroke(input: PathVertexOutput) -> @location(0) vec4<f32> {
    return path_stroke_color(input);
}
