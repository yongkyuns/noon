const SHADER: &str = include_str!("../src/path.wgsl");

fn shader_function(name: &str) -> &'static str {
    let start = SHADER
        .find(&format!("fn {name}("))
        .expect("shader function");
    let function = &SHADER[start..];
    &function[..function.find("\n}").expect("function end")]
}

#[test]
fn reveal_derivative_runs_before_reveal_control_flow() {
    for entry in ["path_color", "fs_path_compact", "path_stroke_color"] {
        let fragment = shader_function(entry);
        let derivative = fragment
            .find("let edge = max(fwidth(input.path_progress)")
            .expect("path fragment must evaluate a reveal derivative");
        let reveal = fragment
            .find("revealed_path_color(")
            .expect("path fragment must apply shared reveal coverage");
        assert!(
            derivative < reveal,
            "derive coverage before reveal control flow"
        );
        if let Some(branch) = fragment.find("if ") {
            assert!(
                derivative < branch,
                "derive coverage before fragment branches"
            );
        }
    }
    for (entry, helper) in [
        ("fs_path", "path_color"),
        ("fs_path_stroke", "path_stroke_color"),
    ] {
        assert!(shader_function(entry).contains(&format!("return {helper}(input)")));
    }
    let reveal = shader_function("revealed_path_color");
    assert!(
        !reveal.contains("fwidth("),
        "the conditional helper takes a precomputed derivative"
    );
    assert!(reveal.contains("if reveal <= 0.0"));
    assert!(reveal.contains("if reveal >= 1.0"));
}

#[test]
fn fill_only_partial_reveal_derives_a_visible_outline() {
    assert!(SHADER.contains(
        "let derive_creation_stroke = reveal < 1.0 && fill_enabled && !stroke_enabled && !is_background_stroke;"
    ));
    assert!(
        SHADER.contains("let enabled = authored_enabled || (is_stroke && derive_creation_stroke);")
    );
    assert!(SHADER.contains("creation_outline_alpha = 1.0 - smoothstep(0.75, 1.0, reveal);"));
}

#[test]
fn partial_reveal_smoothly_fades_fill_instead_of_waiting_for_completion() {
    let reveal = shader_function("revealed_path_color");
    assert!(reveal.contains("if is_stroke < 0.5"));
    assert!(reveal.contains("return color * smoothstep(0.0, 1.0, reveal);"));
}

#[test]
fn phase_remainder_avoids_es_310_decomposition_builtins() {
    // Naga 30 emits ldexp directly in GLSL ES 3.00 and approximates frexp there.
    // Native shader execution and a WASM build cannot detect that WebGL2 gap.
    for helper in [
        "scaled_phase_remainder",
        "positive_phase_remainder",
        "physical_phase_remainder",
    ] {
        let phase: String = shader_function(helper).split_whitespace().collect();
        for builtin in ["frexp(", "ldexp("] {
            assert!(
                !phase.contains(builtin),
                "WebGL2 phase reduction cannot use {builtin} in {helper}"
            );
        }
    }
}

fn control_flow_depth(block: &wgpu::naga::Block) -> usize {
    use wgpu::naga::Statement;

    block
        .iter()
        .map(|statement| match statement {
            Statement::Block(child) => 1 + control_flow_depth(child),
            Statement::If { accept, reject, .. } => {
                1 + control_flow_depth(accept).max(control_flow_depth(reject))
            }
            Statement::Switch { cases, .. } => {
                1 + cases
                    .iter()
                    .map(|case| control_flow_depth(&case.body))
                    .max()
                    .unwrap_or(0)
            }
            Statement::Loop {
                body, continuing, ..
            } => 1 + control_flow_depth(body).max(control_flow_depth(continuing)),
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

#[test]
fn assembled_path_shaders_keep_webgl_validation_depth_bounded() {
    use wgpu::naga::valid::{Capabilities, ValidationFlags, Validator};

    // Naga's WASM validator reserves a large stack frame per nested IR block.
    // These complete assemblies had depths 3 and 4 before retained flow;
    // nesting another branch around path_vertex's corner switch overflowed
    // WebGL initialization. Calls validate separately, so pure helpers retain
    // the existing limits without increasing the browser's stack allocation.
    for (profile, color, linear) in [
        (
            "compatibility",
            include_str!("../src/cairo_color.wgsl"),
            false,
        ),
        ("linear", include_str!("../src/linear_color.wgsl"), true),
    ] {
        let path = [SHADER, color, include_str!("../src/polygon_coverage.wgsl")].join("\n");
        let working = format!(
            "const LINEAR_WORKING_COLOR: bool = {linear};\n{}",
            include_str!("../src/working_color.wgsl")
        );
        let paint = [
            path.as_str(),
            working.as_str(),
            include_str!("../src/gpu/raster_sampling.wgsl"),
            include_str!("../src/paint.wgsl"),
            include_str!("../src/paint_path.wgsl"),
        ]
        .join("\n");
        for (kind, source, maximum_depth) in [("path", &path, 3), ("paint", &paint, 4)] {
            let module = wgpu::naga::front::wgsl::parse_str(source).unwrap_or_else(|error| {
                panic!("{profile} {kind}: {}", error.emit_to_string(source))
            });
            Validator::new(ValidationFlags::all(), Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|error| panic!("{profile} {kind}: {error:?}"));
            for (name, function) in module
                .functions
                .iter()
                .map(|(_, function)| (function.name.as_deref().unwrap_or("unnamed"), function))
                .chain(
                    module
                        .entry_points
                        .iter()
                        .map(|entry| (entry.name.as_str(), &entry.function)),
                )
            {
                let depth = control_flow_depth(&function.body);
                assert!(
                    depth <= maximum_depth,
                    "{profile} {kind} {name}: Naga block depth {depth} exceeds {maximum_depth}"
                );
            }
        }
    }
}
