"""Night Tide, an original six-second motion loop built from animated mattes."""

from noon import *


NIGHT_TIDE = """
fn edge(distance: f32) -> f32 {
    return 1.0 - smoothstep(-0.014, 0.014, distance);
}

fn stripe(y: f32, lower: f32, upper: f32) -> f32 {
    return edge(max(lower - y, y - upper));
}

fn shade(input: NoonShaderInput, params: NoonShaderParameters) -> vec4<f32> {
    let tau = 6.28318530718;
    let phase = tau * fract(params.phase);
    let p = (input.position - vec2<f32>(0.5)) * vec2<f32>(16.0, 8.0);
    let radius = length(p);

    // Uncoated paper and a faint orbit around the inked circular window.
    let paper = mix(vec3<f32>(0.84, 0.79, 0.70), vec3<f32>(0.97, 0.94, 0.87),
                    1.0 - smoothstep(0.0, 8.0, length(p * vec2<f32>(0.8, 1.0))));
    let orbital_ink = vec3<f32>(0.33, 0.26, 0.25);
    let orbit = 2.83;
    let marker = orbit * vec2<f32>(cos(phase + 2.25), sin(phase + 2.25));
    var background = mix(paper, orbital_ink, 0.38 * edge(abs(radius - orbit) - 0.007));
    background = mix(background, vec3<f32>(0.87, 0.30, 0.19),
                     edge(length(p - marker) - 0.073));

    let sky = mix(vec3<f32>(0.075, 0.094, 0.19), vec3<f32>(0.21, 0.22, 0.39),
                  smoothstep(-2.57, 2.57, p.y));
    let swell = 0.45 * sin(1.18 * p.x - phase) + 0.10 * cos(2.15 * p.x + 2.0 * phase);
    let drift = 0.29 * cos(1.5 * p.x + phase + 0.7);
    let horizon = 0.49 + swell;
    let undertow = -0.90 + drift;

    // Composite the waves, subtract the disk, then clip the result to the window.
    let window = edge(radius - 2.57);
    let eclipse_center = vec2<f32>(1.40 * cos(phase - 1.65),
                                   -0.33 + 0.67 * sin(phase - 1.65));
    let eclipse = length(p - eclipse_center) - 0.79;
    let available = 1.0 - edge(eclipse);
    let coral = mix(vec3<f32>(0.96, 0.31, 0.22), vec3<f32>(0.98, 0.54, 0.28),
                    0.5 + 0.5 * cos(phase + 0.9));
    let gold = vec3<f32>(1.0, 0.74, 0.40);
    let aqua = vec3<f32>(0.35, 0.73, 0.70);
    let deep = vec3<f32>(0.24, 0.41, 0.59);
    var ink = sky;
    ink = mix(ink, deep, edge(p.y - undertow - 0.57));
    ink = mix(ink, aqua, stripe(p.y, undertow - 0.44, undertow + 0.06));
    ink = mix(ink, coral, stripe(p.y, horizon - 0.86, horizon));
    ink = mix(ink, gold, stripe(p.y, horizon - 0.21, horizon));
    ink = mix(sky, ink, available);
    // The hairline remains visible as the disk crosses dark or light bands.
    ink = mix(ink, vec3<f32>(1.0, 0.84, 0.62), 0.47 * edge(abs(eclipse) - 0.014));
    return vec4<f32>(mix(background, ink, window), 1.0);
}
"""


class NightTide(Scene):
    def construct(self):
        panel = Rectangle(width=16, height=8, fill=WHITE, fill_opacity=1, stroke=None)
        program = WgslEffectProgram(
            NIGHT_TIDE, coordinates="local",
            parameters=[ShaderParameter.scalar("phase", default=0, minimum=0, maximum=1)],
        )
        phase = program.parameter("phase")
        panel.add_effect(ShaderEffect(program), name="tidal_mattes")
        self.add(panel)
        self.play(panel.animate.set_effect("tidal_mattes", parameters={phase: 0.5}),
                  run_time=3, rate_func=linear)
        self.play(panel.animate.set_effect("tidal_mattes", parameters={phase: 1}),
                  run_time=3, rate_func=linear)
