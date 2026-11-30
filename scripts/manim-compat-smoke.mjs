import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import playwright from "playwright";
import { browserArgs, resolveQualifiedBackend } from "./manim-raster-support.mjs";

const requestedBackend = process.env.NOON_COMPAT_BACKEND;
assert.ok(requestedBackend === undefined || ["webgpu", "webgl"].includes(requestedBackend),
  "NOON_COMPAT_BACKEND must be webgpu or webgl");

const { chromium } = playwright;
const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "..");
const familyClassQueriesSource = await readFile(
  path.join(repoRoot, "web/python/examples/manim_parity_family_class_queries.py"),
  "utf8",
);
const familyRootPointsSource = await readFile(
  path.join(repoRoot, "web/python/examples/manim_parity_family_root_points.py"),
  "utf8",
);
const familySlicesSource = await readFile(
  path.join(repoRoot, "web/python/examples/manim_parity_family_slices.py"),
  "utf8",
);
const objectQueriesSource = await readFile(
  path.join(repoRoot, "web/python/examples/manim_parity_object_queries.py"),
  "utf8",
);
const objectMembersSource = await readFile(
  path.join(repoRoot, "web/python/examples/manim_parity_object_members.py"), "utf8",
);
const objectMemberControlsFixture = JSON.parse(await readFile(
  path.join(repoRoot, "fixtures/manim-v0.21/object-members.json"), "utf8"));
const objectMemberControlsSource = `import json
OBJECT_MEMBER_CASES = json.loads(${JSON.stringify(JSON.stringify(objectMemberControlsFixture.cases))})
${await readFile(path.join(repoRoot, "scripts/manim_object_members_observation.py"), "utf8")}
${await readFile(path.join(repoRoot, "web/python/examples/manim_parity_object_member_controls.py"), "utf8")}`;
const pathKeywordFixture = JSON.parse(await readFile(
  path.join(repoRoot, "fixtures/manim-v0.21/path-keywords.json"), "utf8"));
const pathKeywordSource = `import json
PATH_KEYWORD_CASES = json.loads(${JSON.stringify(JSON.stringify(pathKeywordFixture.cases))})
QUADRATIC_PRECISION_CASES = json.loads(${JSON.stringify(JSON.stringify(pathKeywordFixture.quadraticPrecisionCases))})
${await readFile(path.join(repoRoot, "scripts/manim_path_keyword_observation.py"), "utf8")}
${await readFile(path.join(repoRoot, "web/python/examples/manim_parity_path_keyword_controls.py"), "utf8")}`;
const queryHookFixture = JSON.parse(await readFile(
  path.join(repoRoot, "fixtures/manim-v0.21/query-hooks.json"), "utf8"));
const pointListFixture = JSON.parse(await readFile(
  path.join(repoRoot, "fixtures/manim-v0.21/point-list-insertion.json"), "utf8"));
const pointListOracle = JSON.parse(await readFile(
  path.join(repoRoot, "fixtures/manim-v0.21/point-list-insertion-oracle.json"), "utf8"));
const pointListSource = `import json
POINT_LIST_CASES = json.loads(${JSON.stringify(JSON.stringify(pointListFixture.cases))})
POINT_LIST_ORACLE = json.loads(${JSON.stringify(JSON.stringify(pointListOracle))})
${await readFile(path.join(repoRoot, "scripts/manim_point_list_observation.py"), "utf8")}
${await readFile(path.join(repoRoot, "web/python/examples/manim_parity_point_list_controls.py"), "utf8")}`;
const scalarPathFixture = JSON.parse(await readFile(
  path.join(repoRoot, "fixtures/manim-v0.21/scalar-path-precision.json"), "utf8"));
const scalarPathSource = `import json
SCALAR_PATH_PRECISION_CASES = json.loads(${JSON.stringify(JSON.stringify(scalarPathFixture.cases))})
MUTABLE_STRIDE_CLOSING_CASES = json.loads(${JSON.stringify(JSON.stringify(scalarPathFixture.mutableStrideClosingCases))})
${await readFile(path.join(repoRoot, "scripts/manim_scalar_path_observation.py"), "utf8")}
${await readFile(path.join(repoRoot, "scripts/manim_mutable_stride_closing_observation.py"), "utf8")}
${await readFile(path.join(repoRoot, "web/python/examples/manim_parity_scalar_path_precision.py"), "utf8")}`;
const pointAppendFixture = JSON.parse(await readFile(
  path.join(repoRoot, "fixtures/manim-v0.21/point-append.json"), "utf8"));
const pointAppendSource = `import json
POINT_APPEND_CASES = json.loads(${JSON.stringify(JSON.stringify(pointAppendFixture.cases))})
POINT_APPEND_FAMILY_CASES = json.loads(${JSON.stringify(JSON.stringify(pointAppendFixture.familyCases))})
POINT_APPEND_HOOK_CASES = json.loads(${JSON.stringify(JSON.stringify(pointAppendFixture.hookCases))})
${await readFile(path.join(repoRoot, "scripts/manim_point_append_observation.py"), "utf8")}
${await readFile(path.join(repoRoot, "web/python/examples/manim_parity_point_append_coercion.py"), "utf8")}`;
const queryHooksSource = `import json\nQUERY_HOOK_CASES = json.loads(${JSON.stringify(JSON.stringify(queryHookFixture.cases))})\n${await readFile(
  path.join(repoRoot, "web/python/examples/manim_parity_query_hooks.py"), "utf8")}`;
const uncreateSource = await readFile(
  path.join(repoRoot, "web/python/examples/ordinary_uncreate_options.py"),
  "utf8",
);
const matchingShapesSource = await readFile(
  path.join(repoRoot, "web/python/examples/ordinary_transform_matching_shapes.py"),
  "utf8",
);
const latexCreateSource = await readFile(
  path.join(repoRoot, "web/python/examples/showcase_latex_create.py"),
  "utf8",
);
const spatialMeshAdaptersSource = `
from noon import *

class SpatialMeshAdapterSmoke(ThreeDScene):
    async def construct(self):
        meshes = [
            Sphere(center=(-2.4, 0, 0), radius=0.35, resolution=(8, 6),
                   fill_opacity=1, checkerboard_colors=False, stroke_width=0,
                   shade_in_3d=False),
            Cube(side_length=0.55, fill_opacity=1, stroke_width=0, shade_in_3d=False),
            Prism(dimensions=(0.6, 0.45, 0.7), fill_opacity=1, stroke_width=0,
                  shade_in_3d=False),
            Cylinder(radius=0.25, height=0.7, direction=(0, 0, 1),
                     show_ends=True, resolution=8, fill_opacity=1,
                     checkerboard_colors=False, stroke_width=0, shade_in_3d=False),
            Cone(base_radius=0.3, height=0.7, direction=(0, 0, 1), show_base=True,
                 v_range=(0, 2 * PI), u_min=0, checkerboard_colors=False,
                 resolution=8, fill_opacity=1, stroke_width=0, shade_in_3d=False),
            Torus(major_radius=0.3, minor_radius=0.1, resolution=(8, 6),
                  fill_opacity=1, checkerboard_colors=False, stroke_width=0,
                  shade_in_3d=False),
            Dot3D(point=(2.4, 0, 0), radius=0.08, resolution=(8, 8),
                  stroke_width=0, shade_in_3d=False),
        ]
        meshes[0].rotate(PI / 2, axis=(0, 0, 1), about_point=(0, 0, 0))
        assert all(abs(actual - expected) < 1e-7
                   for actual, expected in zip(meshes[0].get_center(), (0, -2.4, 0)))
        meshes[0].rotate(-PI / 2, axis=(0, 0, 1), about_point=(0, 0, 0))
        meshes[0].scale(1.2).scale(1 / 1.2)
        # The wrapper Cylinder/Cone are retained families because their Circle
        # caps publish beside the UV side cells. Keep the single-mesh endpoint
        # contract exercised through the low-level mesh factory below.
        pose_mesh = Mesh3D.cylinder(radius=0.25, height=0.7, segments=8,
                                    color=BLUE, show_ends=True)
        assert tuple(pose_mesh.world_transform[:3]) == (0, 0, 0)
        for index, mesh in enumerate(meshes[1:-1], start=1):
            mesh.move_to((index * 0.8 - 2.4, 0, 0))
        for index, mesh in enumerate(meshes):
            assert all(abs(actual - expected) < 1e-7 for actual, expected in
                       zip(mesh.get_center(), (index * 0.8 - 2.4, 0, 0))), (index, mesh.get_center())
        # Cube and Prism retain six ordered faces. Cylinder and capped Cone
        # retain one UV side cell per grid cell plus ordinary Circle cap leaves.
        handles = []
        for index, mesh in enumerate(meshes):
            family = getattr(mesh, "_semantic_family_handle", None)
            if index in (1, 2):
                assert family is not None and int(family.memberCount) == 6
                assert len(mesh.submobjects) == 6
                handles.extend(member._semantic_handle for member in mesh.submobjects)
            elif index == 3:
                assert family is not None and int(family.memberCount) == 66
                assert len(mesh.submobjects) == 66  # 8x8 side cells + two caps
                handles.extend(member._semantic_handle for member in mesh.submobjects)
            elif index == 4:
                assert family is not None and int(family.memberCount) == 65
                assert len(mesh.submobjects) == 65  # 8x8 side cells + one base cap
                handles.extend(member._semantic_handle for member in mesh.submobjects)
            else:
                assert family is None and mesh._semantic_handle is not None
                handles.append(mesh._semantic_handle)
        handles.append(pose_mesh._semantic_handle)
        assert len(handles) == 147 and all(handle is not None for handle in handles)
        identities = [(int(handle.semanticSlot), int(handle.semanticGeneration))
                      for handle in handles]
        assert len(set(identities)) == len(handles)
        # Capped Surface families use shared affine edits and aggregate bounds
        # centers, but intentionally do not expose one world_transform endpoint.
        for index in (3, 4):
            mesh = meshes[index]
            center = tuple(mesh.get_center())
            mesh.shift((0.1, -0.2, 0.3))
            assert all(abs(actual - expected) < 1e-7 for actual, expected in
                       zip(mesh.get_center(), (center[0] + 0.1, center[1] - 0.2, center[2] + 0.3)))
            mesh.move_to(center)
            assert all(abs(actual - expected) < 1e-7 for actual, expected in
                       zip(mesh.get_center(), center))
            mesh.rotate(PI / 2, axis=(0, 0, 1), about_point=center)
            assert all(abs(actual - expected) < 1e-7 for actual, expected in
                       zip(mesh.get_center(), center))
        self.add_world_mobjects(*meshes, pose_mesh)

        start_camera = self._camera_endpoint()
        self.begin_ambient_camera_rotation(rate=0.4, about="theta")
        await self.wait(0.5)
        self.stop_ambient_camera_rotation()
        stopped_camera = self._camera_endpoint()
        assert abs(stopped_camera[1] - (start_camera[1] + 0.2)) < 1e-8
        self.set_camera_orientation(theta=stopped_camera[1] + 0.15)
        edited_camera = self._camera_endpoint()
        assert abs(edited_camera[1] - (stopped_camera[1] + 0.15)) < 1e-12

        # Detached construction after a wait must query its authored mesh bounds;
        # it has no effective runtime row until it joins the live scene.
        line = Line3D(start=(3, 3, 2), end=(3, 3, 4), thickness=0.04,
                      resolution=8, checkerboard_colors=False,
                      stroke_width=0, shade_in_3d=False)
        assert all(abs(actual - expected) < 1e-7
                   for actual, expected in zip(line.get_center(), (3, 3, 3)))
        start_pose = line.world_transform[:3]
        line.move_to((1, 2, 0))
        assert all(abs(actual - expected) < 1e-7
                   for actual, expected in zip(line.world_transform[:3],
                                               (start_pose[0] - 2, start_pose[1] - 1, start_pose[2] - 3)))
        assert all(abs(actual - expected) < 1e-7
                   for actual, expected in zip(line.get_center(), (1, 2, 0)))

        await self.play(
            WorldTransformTo(meshes[0], translation=(-1.8, 0.2, 0.1)),
            WorldTransformTo(pose_mesh, translation=(0.2, 0.1, 0.3)),
            run_time=0.25, rate_func=linear,
        )
        assert all(abs(actual - expected) < 1e-8
                   for actual, expected in zip(meshes[0].world_transform[:3], (-1.8, 0.2, 0.1)))
        assert all(abs(actual - expected) < 1e-7
                   for actual, expected in zip(pose_mesh.get_center(), (0.2, 0.1, 0.65)))
        pose_mesh.rotate(PI / 2, axis=(0, 1, 0)).scale(1.2)
        assert all(abs(actual - expected) < 1e-7
                   for actual, expected in zip(pose_mesh.get_center(), (0.2, 0.1, 0.65)))
        pose_mesh.move_to((0.2, 0.1, 0))
        assert all(abs(actual - expected) < 1e-7
                   for actual, expected in zip(pose_mesh.get_center(), (0.2, 0.1, 0)))
`;
const port = 4175;
const baseUrl = `http://127.0.0.1:${port}`;

let serverOutput = "";
const server = spawn(
  "python3",
  ["-m", "http.server", String(port), "--bind", "127.0.0.1", "--directory", repoRoot],
  { cwd: repoRoot, stdio: ["ignore", "pipe", "pipe"] },
);
server.stdout.on("data", (chunk) => (serverOutput += chunk));
server.stderr.on("data", (chunk) => (serverOutput += chunk));

async function waitForServer() {
  let lastError = null;
  for (let attempt = 0; attempt < 80; attempt += 1) {
    try {
      const response = await fetch(`${baseUrl}/web/manim-compat-smoke.html`);
      if (response.ok) return;
      lastError = new Error(`HTTP ${response.status}`);
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`Manim compatibility smoke server did not start: ${lastError}\n${serverOutput}`);
}

const foundationSource = `
from noon import *

class Demo(Scene):
    def construct(self):
        assert abs(smooth(0.25) - 0.07010372) < 1e-7
        assert abs(smooth(0.5) - 0.5) < 1e-12
        assert abs(smooth(0.75) - 0.92989628) < 1e-7
        assert abs(rush_into(0.5) - 2.0 * smooth(0.25)) < 1e-12
        assert abs(rush_from(0.5) - (2.0 * smooth(0.75) - 1.0)) < 1e-12
        assert abs(there_and_back(0.25) - smooth(0.5)) < 1e-12
        calls = []
        marker = object()
        def user_rate(t, arg, *, token):
            assert arg is marker and token is marker
            calls.append(t)
            return t
        reduced = not_quite_there(user_rate, proportion=0.5)
        compressed = squish_rate_func(user_rate, a=0.2, b=0.8)
        assert calls == []
        assert reduced(0.5, marker, token=marker) == 0.25
        assert abs(compressed(0.5, marker, token=marker) - 0.5) < 1e-12
        assert len(calls) == 2
        def forbidden(*args, **kwargs):
            raise AssertionError("equal endpoints must not call user code")
        assert squish_rate_func(forbidden, a=0.3, b=0.3)(object()) == 0.3
        assert not_quite_there()(0.5) == 0.35

        import _manim_compat as _compat_impl
        assert not hasattr(_compat_impl._ir, "Circle")
        shared_constructed = Circle(radius=0.33)
        assert abs(shared_constructed.radius - 0.33) < 1e-12

        circle = Circle(radius=0.6, color=BLUE)
        square = Square(side_length=1.0, color=PINK).next_to(circle, RIGHT)
        assert isinstance(circle, Circle)
        assert isinstance(circle, VMobject)
        assert type(circle.copy()) is Circle

        self.play(
            Create(circle),
            Create(square),
            run_time=1.25,
            rate_func=smooth,
        )
        self.play(
            circle.animate.shift((0.0, 1.0, 0.0)),
            run_time=0.75,
            rate_func=linear,
        )
        self.play(circle.animate.set_y(1.5), run_time=0.4, rate_func=linear)
        self.play(FadeIn(Circle(radius=0.2, color=GREEN)), run_time=0.25)

`;

// Public Cross must be a real two-Line family over Rust-owned matcher geometry.
const crossAdapterSource = `
from noon import *

class CrossAdapterSmoke(Scene):
    def construct(self):
        target = Rectangle(width=2.0, height=1.0)
        cross = Cross(target, scale_factor=1.5, stroke_width=6.0)
        assert isinstance(cross, VGroup) and len(cross) == 2
        assert all(isinstance(member, Line) for member in cross)
        assert cross[0] is not cross[1]
        assert abs(cross[0].get_start()[0] + 1.5) < 1e-6
        assert abs(cross[0].get_start()[1] - 0.75) < 1e-6
        assert abs(cross[0].get_end()[0] - 1.5) < 1e-6
        assert abs(cross[0].get_end()[1] + 0.75) < 1e-6
        assert abs(cross[1].get_start()[0] - 1.5) < 1e-6
        assert abs(cross[1].get_end()[0] + 1.5) < 1e-6
        assert all(abs(member.style["stroke_width"] - 0.06) < 1e-6 for member in cross)
        copied = cross.copy()
        assert isinstance(copied, VGroup) and len(copied) == 2
        assert copied[0]._semantic_handle.semanticSlot != cross[0]._semantic_handle.semanticSlot
        assert len(Cross()) == 2
        self.add(cross)
        self.wait(0.3)
`;

// Ordinary groups use the same shared family lifecycle as Text families.
const groupFadeSource = `
from noon import *

class GroupFadeLive(Scene):
    def construct(self):
        intro = VGroup(
            Circle(radius=0.18, color=BLUE),
            Square(side_length=0.36, color=PINK),
        ).arrange(RIGHT, buff=0.2)
        self.play(FadeIn(intro), run_time=0.25)
        self.play(FadeOut(intro), run_time=0.25)
`;

const phaseBSource = `
from noon import *

class GroupMembershipLive(Scene):
    def construct(self):
        left = Circle(radius=0.35, color=BLUE)
        right = Square(side_length=0.7, color=PINK)
        pair = VGroup(left, right).arrange(RIGHT, buff=0.4)

        assert int(pair._semantic_family_handle.memberCount) == 2
        pair.add(left)
        assert len(pair) == 2
        assert list(pair) == [right, left]
        assert int(pair._semantic_family_handle.memberCount) == 2
        layout = pair._semantic_family_handle.layout()
        assert abs(float(layout.width) - pair.width) < 1e-12
        assert abs(float(layout.height) - pair.height) < 1e-12
        alias = VGroup(left)
        assert int(alias._semantic_family_handle.memberCount) == 1

        duplicate = VGroup(left, alias, left)
        assert list(duplicate) == [alias, left]
        spare = Circle(radius=0.1)
        cycle = VGroup(pair)
        before = list(pair.submobjects)
        try:
            pair.add(spare, cycle)
            raise AssertionError("authored cyclic batch must fail")
        except Exception as error:
            assert "cycle" in str(error).lower()
        assert pair.submobjects == before
        assert int(pair._semantic_family_handle.memberCount) == 2

        assert isinstance(pair, Mobject)
        assert isinstance(pair, VMobject)
        assert not isinstance(pair, Group)
        self.add(pair)
        assert len(self.mobjects) == 1 and self.mobjects[0] is pair

        # Family transforms are qualified by the live AnimateParity case below.
        self.wait(0.5)
        self.remove(pair)
        assert self.mobjects == []

        self.wait(0.1)
        self.add(pair)
        assert len(self.mobjects) == 1 and self.mobjects[0] is pair

        replacement = Circle(radius=0.2, color=GREEN)
        self.replace(pair, replacement)
        assert len(self.mobjects) == 1 and self.mobjects[0] is replacement

        self.wait(0.4)
        self.clear()
        assert self.mobjects == []

`;

const defaultVmobjectStyleSource = `
from noon import *

class DefaultVmobjectStyle(Scene):
    def construct(self):
        circle = Circle()
        assert abs(circle.get_fill_opacity() - 0.0) < 1e-12
        assert abs(circle.get_stroke_opacity() - 1.0) < 1e-12
        assert abs(circle.style["stroke_width"] - 0.04) < 1e-9
        assert circle.style["stroke_width_mode"] == "screen_space"
        assert circle.style["stroke_join"] == "miter"
        assert circle.style["stroke_cap"] == "auto"
        assert abs(circle.style["fill"]["red"] - RED.red) < 1e-7
        assert abs(circle.style["stroke"]["red"] - RED.red) < 1e-7

        explicit = Square(stroke_width=10)
        assert abs(explicit.style["stroke_width"] - 0.10) < 1e-9
        explicit.set_stroke(width=20)
        assert abs(explicit.style["stroke_width"] - 0.20) < 1e-9

        filled = Circle(fill_color=PINK, fill_opacity=0.5)
        assert abs(filled.get_fill_opacity() - 0.5) < 1e-12
        assert abs(filled.style["stroke_width"] - 0.04) < 1e-9
        self.add(circle, explicit, filled)
`;

const animateParitySource = `
from noon import *

class AnimateParity(Scene):
    def construct(self):
        detached = Circle(radius=0.25, color=BLUE)
        self.play(
            detached.animate(run_time=2.0, rate_func=linear)
                .shift(RIGHT)
                .set_y(1.0)
        )
        assert len(self.mobjects) == 1 and self.mobjects[0] is detached
        assert abs(detached.get_center()[0] - 1) < 1e-6
        assert abs(detached.get_center()[1] - 1) < 1e-6

        square = Square(side_length=0.4, color=PINK)
        self.play(
            square.animate(run_time=2.0).shift(UP),
            detached.animate(run_time=0.5, rate_func=linear).shift(LEFT),
        )

        pair = VGroup(
            Circle(radius=0.15, color=GREEN),
            Square(side_length=0.3, color=RED),
        ).arrange(RIGHT, buff=0.15)
        spare = Circle(radius=0.1)
        cycle = VGroup(pair)
        before_members = list(pair.submobjects)
        try:
            pair.add(spare, cycle)
        except Exception:
            pass
        else:
            raise AssertionError("cyclic live family batch must fail")
        assert pair.submobjects == before_members
        for member in pair:
            self.add(member)
        self.play(pair.animate(run_time=1.2, lag_ratio=0.5).shift(UP))

        override = Circle(radius=0.2, color=PURPLE)
        self.play(
            override.animate(run_time=3.0, rate_func=linear).shift(RIGHT),
            run_time=0.4,
            rate_func=smooth,
        )

        assert abs(override.get_center()[0] - 1) < 1e-6
        assert abs(detached.get_center()[0]) < 1e-6
        assert abs(square.get_center()[1] - 1) < 1e-6
        assert abs(pair.get_center()[1] - 1) < 1e-6

        late_args = Circle().animate
        late_args.shift(RIGHT)
        try:
            late_args(run_time=2.0)
            raise AssertionError("animation kwargs after method access must fail")
        except ValueError as error:
            assert "before accessing methods" in str(error)

        duplicate_args = Circle().animate(run_time=1.0)
        try:
            duplicate_args(rate_func=linear)
            raise AssertionError("animation kwargs can only be passed once")
        except ValueError as error:
            assert "only be passed once" in str(error)
`;

const queryTransformSource = `
from noon import *

class SharedQueryTransforms(Scene):
    def construct(self):
        box = Rectangle(width=2.0, height=1.0).shift(RIGHT * 0.7 + UP * 0.3)
        assert abs(box.get_left()[0] + 0.3) < 1e-9
        assert abs(box.get_right()[0] - 1.7) < 1e-9
        assert abs(box.get_top()[1] - 0.8) < 1e-9
        assert abs(box.get_x(LEFT) + 0.3) < 1e-9

        box.set_coord(-1.5, 0, LEFT).set_coord(1.25, 1, UP)
        assert abs(box.get_left()[0] + 1.5) < 1e-9
        assert abs(box.get_top()[1] - 1.25) < 1e-9
        box.width = 3.0
        box.stretch_to_fit_height(2.0)
        assert abs(box.width - 3.0) < 1e-9
        assert abs(box.height - 2.0) < 1e-9

        target = Circle(radius=0.4).shift(RIGHT * 1.2 + DOWN * 0.4)
        box.match_x(target).match_y(target)
        assert abs(box.get_x() - target.get_x()) < 1e-9
        assert abs(box.get_y() - target.get_y()) < 1e-9

        orbit = Square(side_length=0.5).shift(RIGHT * 1.5 + UP * 0.5)
        orbit.rotate_about_origin(PI / 2)
        assert abs(orbit.get_x() + 0.5) < 1e-9
        assert abs(orbit.get_y() - 1.5) < 1e-9
        self.add(box, target, orbit)
`;

const rateFunctionSource = `
from noon import *

class SharedRateFunctions(Scene):
    def construct(self):
        circle = Circle(radius=0.2, color=BLUE)
        self.add(circle)
        self.play(circle.animate.shift(RIGHT), run_time=0.2)
        self.play(circle.animate.shift(LEFT), run_time=0.2, rate_func=rush_into)
        self.play(circle.animate.shift(RIGHT), run_time=0.2, rate_func=rush_from)
        self.play(circle.animate.shift(LEFT), run_time=0.2, rate_func=there_and_back)
        for rate in [smoothstep, smootherstep, smoothererstep, slow_into, double_smooth]:
            self.play(circle.animate.shift(RIGHT), run_time=0.2, rate_func=rate)
`;

const concurrentFamilySource = `
from noon import *

class ConcurrentRetainedFamilies(Scene):
    def construct(self):
        short = Text("AB")
        long = Text("ABCDEFGHIJKLMNOPQRST")
        self.play(Write(short), Write(long), rate_func=linear)
        assert short in self.mobjects
        assert long in self.mobjects
`;

const plainTextLifecycleSource = `
from noon import *

class PlainTextLifecycle(Scene):
    def construct(self):
        text = Text("AB")
        self.add(text)
        self.play(Write(text), run_time=1.0, rate_func=linear)
        assert text in self.mobjects
        self.play(Unwrite(text), run_time=1.0, rate_func=linear)
        assert text not in self.mobjects
`;

const overlappingFamilySource = `
from noon import *

class OverlappingRetainedFamilies(Scene):
    def construct(self):
        text = Text("AB")
        self.add(text)
        self.play(Write(text), Unwrite(text), rate_func=linear)
`;

const mixedFamilyOrdinarySource = `
from noon import *

class MixedFamilyOrdinary(Scene):
    def construct(self):
        circle = Circle(radius=0.28, color=BLUE).shift(LEFT)
        text = Text("AB")
        self.play(circle.animate.shift(RIGHT), Write(text), rate_func=linear)
        assert circle in self.mobjects
        assert text in self.mobjects
`;

const mixedFamilyOrdinaryEditedSource = `
from noon import *

class MixedFamilyOrdinaryEdited(Scene):
    def construct(self):
        text = Text("EDITED")
        square = Square(side_length=0.5, color=PINK).shift(LEFT)
        circle = Circle(radius=0.22, color=GREEN).shift(RIGHT)
        self.play(
            Write(text),
            square.animate.shift(UP),
            circle.animate.shift(LEFT),
            run_time=1.5,
            rate_func=linear,
        )
        assert text in self.mobjects
        assert square in self.mobjects
        assert circle in self.mobjects
`;

let browser = null;
try {
  await waitForServer();
  browser = await chromium.launch({
    channel: "chromium",
    headless: true,
    args: requestedBackend ? browserArgs(requestedBackend) : ["--disable-dev-shm-usage"],
  });
  const page = await browser.newPage();
  const errors = [];
  page.on("pageerror", (error) => errors.push(`pageerror: ${error}`));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(`console: ${message.text()}`);
  });

  await page.goto(`${baseUrl}/web/manim-compat-smoke.html`, { waitUntil: "load" });
  await page.waitForFunction(() => window.noonManimCompat, null, { timeout: 30_000 });
  await page.evaluate(() => window.noonManimCompat.ready());

  const sceneOnlyAuthoring = await page.evaluate(async () => {
    const { PythonAuthoringClient } = await import("./authoring-client.js");
    const client = new PythonAuthoringClient();
    try {
      await client.ready();
      let patchError = null;
      try {
        await client.run("result = {'version': 1, 'sequence': 0, 'patches': []}");
      } catch (error) {
        patchError = String(error);
      }
      const coldNamespace = await client.run(`
from noon import *
import sys
assert "numpy" not in sys.modules
import __future__
import importlib.metadata as metadata
assert annotations is __future__.annotations
assert PackageNotFoundError is metadata.PackageNotFoundError
assert version is metadata.version
for cls, group, base in [(Mobject, Group, Mobject), (Group, Group, Mobject),
                         (VMobject, VGroup, VMobject), (VGroup, VGroup, VMobject),
                         (Circle, VGroup, VMobject), (Square, VGroup, VMobject)]:
    value = object.__new__(cls)
    assert value.get_group_class() is group
    assert value.get_mobject_type_class() is base
    assert cls.get_mobject_type_class() is base
assert Group.__bases__ == (Mobject,)
assert VGroup.__bases__ == (VMobject,)
assert VGroup.__mro__ == (VGroup, VMobject, Mobject, object)
assert isinstance(object.__new__(VGroup), VMobject)
assert not isinstance(object.__new__(VGroup), Group)
from pathlib import Path
import tempfile
import os
from unittest.mock import patch
path = Path("movie.mp4")
assert add_extension_if_not_present(path, ".mp4") is path
assert add_extension_if_not_present(path, ".png") == Path("movie.mp4.png")
with tempfile.TemporaryDirectory() as directory:
    info = Path(directory) / "noon_namespace_fixture-1.2.3.dist-info"
    info.mkdir()
    (info / "METADATA").write_text("Metadata-Version: 2.1\\nName: noon-namespace-fixture\\nVersion: 1.2.3\\n")
    with patch.object(sys, "path", [directory, *sys.path]):
        assert version("noon-namespace-fixture") == "1.2.3"
        try:
            version("noon-namespace-absent")
        except PackageNotFoundError as error:
            assert error.name == "noon-namespace-absent"
        else:
            raise AssertionError("missing distribution must raise PackageNotFoundError")
    target = Path(directory) / "nested" / "target"
    assert guarantee_existence(target) == target.resolve(strict=True)
    (target / "old.txt").write_text("remove")
    assert guarantee_empty_existence(target) == target.resolve(strict=True)
    assert list(target.iterdir()) == []
    (target / "picture.png").write_text("keep")
    assert seek_full_path_from_defaults("picture", target, [".svg", ".png"]) == target / "picture.png"
    executable = target / "tool"
    executable.write_text("user data")
    assert ensure_executable(executable) == os.access(executable, os.X_OK)
    os.utime(executable, times=(1000000000.0, 1100000000.0))
    with patch("time.time", return_value=1234567890.0):
        assert modify_atime(str(executable)) is None
    assert executable.stat().st_atime == 1234567890.0
    assert executable.stat().st_mtime == 1100000000.0
assert choose(6, 2) == 15
assert interpolate(0, 8, 0.25) == 2
assert integer_interpolate(0, 8, 0.25) == (2, 0.0)
assert mid(0, 8) == 4
assert clip(5, 10, 0) == 10
assert batch_by_property([1, 1, 2, 1], lambda value: value) == [([1, 1], 1), ([2], 2), ([1], 1)]
assert list(uniq_chain([1, 2, 1], iter([2, 3]))) == [1, 2, 3]
assert hash_obj({"a": [1, 2], "b": {3, 4}}) == hash_obj({"b": {4, 3}, "a": (1, 2)})
assert lingering(0.4) == 0.5
assert lingering(0.9) == 1.0
assert lingering is __import__("_manim_rate_functions").lingering
assert "numpy" not in sys.modules
assert (PURE_RED.red, PURE_RED.green, PURE_RED.blue) == (1.0, 0.0, 0.0)
assert (PURE_GREEN.red, PURE_GREEN.green, PURE_GREEN.blue) == (0.0, 1.0, 0.0)
assert SVGNAMES.ALICEBLUE == color_from_hex(0xEFF7FF)
assert X11.ALICEBLUE == color_from_hex(0xF0F8FF)
assert DVIPSNAMES.RED == color_from_hex(0xED1B23)
assert AS2700.B11_RICH_BLUE == color_from_hex(0x2B3770)
assert BS381.BS381_101 == color_from_hex(0x94BFAC)
assert XKCD.AMBER == color_from_hex(0xFEB308)
assert XKCD.AMBER is XKCD.AMBER
assert "numpy" not in sys.modules
result = Scene()
`);
      const arrayNamespace = await client.run(`
from noon import stretch_array_to_length as stretch, Scene
import sys
assert "numpy" in sys.modules
from noon import typing as mt
assert mt.ManimFloat is __import__("numpy").float64
assert mt.CubicBezierPoints == mt.Point3D_Array
assert mt.ManimTextLabel == "Text | MathTex | Typst"
assert mt.StrPath == str | __import__("os").PathLike[str]
array = __import__("numpy").array([[1, 2], [3, 4]])
stretched = stretch(array, 3)
assert stretched.tolist() == [[1, 2], [1, 2], [3, 4]]
assert stretched.dtype == array.dtype
from noon import inverse_interpolate, match_interpolate
assert inverse_interpolate(0, 8, 2) == 0.25
assert match_interpolate(0, 100, 0, 8, 2) == 25
from noon import normalize, center_of_mass, angle_of_vector, complex_func_to_R3_func, cross2d
assert normalize([3, 4]).tolist() == [0.6, 0.8]
assert center_of_mass([[0, 1], [2, 3]]).tolist() == [1, 2]
assert angle_of_vector([0, 1]) == __import__("numpy").pi / 2
assert complex_func_to_R3_func(lambda z: z*z)([1, 2, 9]).tolist() == [-3, 4, 0]
assert cross2d(array[0], array[1]) == -2
from noon import quaternion_mult, quaternion_conjugate, cartesian_to_spherical, thick_diagonal
quaternion = [1, 2, 3, 4]
assert quaternion_mult(quaternion) is quaternion
assert quaternion_conjugate(quaternion).tolist() == [1, -2, -3, -4]
assert cartesian_to_spherical([0, 0, 0]).tolist() == [0, 0, 0]
from noon import get_unit_normal
assert get_unit_normal([1, 0, 0], [0, 1, 0]).tolist() == [0, 0, 1]
assert get_unit_normal([0, 0, 0], [0, 0, 0]).tolist() == [0, -1, 0]
assert thick_diagonal(3, 1).tolist() == [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
from noon import line_intersection, find_intersection
np = __import__("numpy")
from noon import NumberLine
_line = NumberLine([-2, 2], length=4, include_ticks=False)
_ticks = _line.get_tick_range()
assert isinstance(_ticks, np.ndarray) and _ticks.dtype == np.dtype(float)
assert (_ticks + 1).tolist() == [-1, 0, 1, 2, 3]
assert np.allclose(tuple(_line @ 1), [1, 0])
assert abs((_line @ 1) @ _line - 1) < 1e-6
_line.rotate_about_number(1, np.pi / 2)
assert np.allclose(tuple(_line @ 1), [1, 0], atol=1e-6)
assert np.allclose(tuple(_line @ 2), [1, 1], atol=1e-6)
_line.rotate_about_zero(-np.pi / 2)
assert np.allclose(tuple(_line @ 0), [1, -1], atol=1e-6)
assert np.allclose(tuple(_line @ 2), [3, -1], atol=1e-6)
assert line_intersection([[0, 0, 0], [2, 2, 0]], [[0, 2, 0], [2, 0, 0]]).tolist() == [1, 1, 0]
assert find_intersection(np.array([[0, 0, 0]]), np.array([[1, 0, 0]]),
                         np.array([[1, 2, 3]]), np.array([[0, 1, 0]]))[0].tolist() == [1, 0, 0]

assert not __import__("numpy").shares_memory(stretched, array)
try:
    stretch(array, 1)
except Warning:
    pass
else:
    raise AssertionError("stretch must preserve the pinned Warning exception")
result = Scene()
`);
      const numericalNamespace = await client.run(`
from noon import binary_search as search, sigmoid as logistic, Scene
import numpy as np
calls = []
def value(x):
    calls.append(x)
    return x
assert search(value, 0, 0, 1) == 0
assert calls == [0, 0.5, 1]
assert logistic(np.array([0, 1], dtype=np.float32)).dtype == np.float32
result = Scene()
`);
      const angleNamespace = await client.run(`
from noon import Angle, Scene
angle = Angle.from_three_points((1, 0, 0), (0, 0, 0), (0, 1, 0))
assert isinstance(angle, Angle)
assert angle.lines[0].get_start()[0] == 0
assert angle.lines[0].get_start()[1] == 0
assert angle.lines[0].get_end()[0] == 1
assert angle.lines[0].get_end()[1] == 0
assert angle.lines[1].get_end()[0] == 0
assert angle.lines[1].get_end()[1] == 1
assert abs(angle.get_value(degrees=True) - 90) < 1e-9
result = Scene()
`);
      const numpyNamespace = await client.run(`
from noon import *
import sys
assert np.__name__ == "numpy"
assert "numpy" in sys.modules
value = float(np.log(np.e))
assert abs(value - 1.0) < 1e-12
result = Scene()
`);
      const result = await client.run(
        "import noon\nassert not hasattr(noon, 'PatchBatch')\nresult = noon.Scene()",
      );
      return {
        patchError,
        coldNamespace: Boolean(coldNamespace.semanticExecution),
        arrayNamespace: Boolean(arrayNamespace.semanticExecution),
        numericalNamespace: Boolean(numericalNamespace.semanticExecution),
        angleNamespace: Boolean(angleNamespace.semanticExecution),
        numpyNamespace: Boolean(numpyNamespace.semanticExecution),
        sharedScene: Boolean(result.semanticExecution),
        terminated: client.terminated,
      };
    } finally {
      client.terminate();
    }
  });
  assert.match(sceneOnlyAuthoring.patchError, /Python authoring result must be a noon.Scene/);
  assert.equal(sceneOnlyAuthoring.coldNamespace, true, "cold star-import authoring must not load NumPy");
  assert.equal(sceneOnlyAuthoring.arrayNamespace, true, "aliased array helper loads NumPy before the real Python worker call");
  assert.equal(sceneOnlyAuthoring.numericalNamespace, true, "user numerical helpers execute in the actual worker");
  assert.equal(sceneOnlyAuthoring.angleNamespace, true, "Angle.from_three_points executes through shared geometry");
  assert.equal(sceneOnlyAuthoring.numpyNamespace, true, "implicit np must resolve to real NumPy before execution");
  assert.equal(sceneOnlyAuthoring.sharedScene, true, "worker accepts a shared Scene after an invalid result");
  assert.equal(sceneOnlyAuthoring.terminated, false, "ordinary authoring errors keep the worker reusable");

  // #958/#61 prerequisite: every geometry wrapper has store-scoped identity,
  // including independent copies/targets after the JS store wrapper is released.
  const handleOwnership = await page.evaluate(async () => {
    const wasm = await import("./pkg/noon_web.js");
    await wasm.default();
    const store = new wasm.WasmAuthoringStore();
    const otherStore = new wasm.WasmAuthoringStore();
    const circle = store.createManimCircle(0.6);
    const foreign = otherStore.createManimCircle(0.6);
    const batch = (...members) => {
      const request = new wasm.WasmSceneMembershipBatch("add");
      for (const member of members) request.appendMobject("", member);
      return request;
    };
    const family = store.createFamily(batch(), 0);
    const copy = circle.cloneHandle();
    const target = circle.targetEditor();
    const identity = (handle) => `${handle.semanticSlot}:${handle.semanticGeneration}`;
    // These public operations share the Rust foreign-store cause. Check the
    // structured boundary while preserving the atomicity and lifetime evidence.
    const rejectsForeignAuthoring = (operation) => {
      try { operation(); } catch (error) {
        if (!(error instanceof Error) || error.noonErrorVersion !== 1 ||
            error.category !== "foreign_handle" || error.code !== "authoring.foreign_store") {
          throw error;
        }
        return true;
      }
      return false;
    };
    const sameNumericId = identity(circle) === identity(foreign);
    const foreignAddRejected = rejectsForeignAuthoring(() => family.editMembership(batch(circle, foreign)));
    if (family.memberCount !== 0) throw new Error("failed authored batch partially committed");
    family.editMembership(batch(circle, copy, target));
    const layout = family.layout();
    const foreignFamily = otherStore.createFamily(batch(foreign), 0);
    const foreignLayout = foreignFamily.layout();
    const layoutBefore = [circle.centerX, copy.centerX, target.centerX, family.memberCount];
    const requireUnchangedLayout = () => {
      const after = [circle.centerX, copy.centerX, target.centerX, family.memberCount];
      if (!after.every((value, index) => Object.is(value, layoutBefore[index]))) {
        throw new Error("rejected foreign placement changed local state");
      }
    };
    const foreignObjectPlacementRejected = rejectsForeignAuthoring(() => layout.moveToMobject(foreign, 0, 0, 1, 1));
    requireUnchangedLayout();
    const foreignFamilyPlacementRejected = rejectsForeignAuthoring(() => layout.moveToFamily(foreignLayout, 0, 0, 1, 1));
    requireUnchangedLayout();
    // Retry both exact placement entrypoints with valid local targets. The
    // copies start at the same center, so these controls preserve the layout.
    layout.moveToMobject(copy, 0, 0, 1, 1);
    layout.moveToFamily(layout, 0, 0, 1, 1);
    requireUnchangedLayout();
    store.free();
    otherStore.free();
    // Observations retain their semantic store; one operation applies all members.
    layout.shiftBy(1, 0);
    const memberCount = family.memberCount;
    for (const handle of [layout, family, foreignLayout, foreignFamily]) handle.free();
    // Only mobject wrappers now retain the store; copy/target mutation still works.
    copy.shift(2, 0);
    target.shift(-1, 0);
    const result = {
      sameNumericId,
      foreignAddRejected,
      foreignObjectPlacementRejected,
      foreignFamilyPlacementRejected,
      identities: [circle, copy, target].map(identity),
      centers: [circle.centerX, copy.centerX, target.centerX],
      memberCount,
    };
    for (const handle of [circle, copy, target, foreign]) handle.free();
    return result;
  });
  assert.equal(handleOwnership.sameNumericId, true, "independent stores may reuse numeric IDs");
  assert.equal(handleOwnership.foreignAddRejected, true);
  assert.equal(handleOwnership.foreignObjectPlacementRejected, true);
  assert.equal(handleOwnership.foreignFamilyPlacementRejected, true);
  assert.equal(new Set(handleOwnership.identities).size, 3, "copy/target allocate fresh identities");
  assert.deepEqual(handleOwnership.centers, [1, 3, 0], "copies/targets retain independent state");
  assert.equal(handleOwnership.memberCount, 3, "failed cross-store operations leave membership intact");

  // #1272 R1: the real WASM consuming boundary must preserve a rejected player,
  // not just the receiving context. Test foreign stores and roots with equal
  // transport session numbers, then return each recovered player to its owner.
  const playerOwnership = await page.evaluate(async () => {
    const wasm = await import("./pkg/noon_web.js");
    await wasm.default();
    const store = new wasm.WasmAuthoringStore();
    const foreignStore = new wasm.WasmAuthoringStore();
    const contexts = [store.createSceneContext(), store.createSceneContext(), foreignStore.createSceneContext()];
    const players = contexts.map(context => context.createExecutionPlayer(1, 41));
    const phases = () => contexts.map(context => context.liveExecutionOwnership());
    const before = phases();
    const messages = [];
    for (const index of [1, 2]) {
      let rejected = false;
      try {
        contexts[0].returnExecutionPlayer(players[index]);
      } catch (error) {
        if (!(error instanceof Error) || error.noonErrorVersion !== 1 ||
            error.category !== "ownership" || error.code !== "ownership.foreign_scene" ||
            typeof error.takePlayer !== "function") throw error;
        messages.push(error.message);
        players[index] = error.takePlayer();
        rejected = true;
      }
      if (!rejected) throw new Error("foreign execution player return was accepted");
    }
    const afterFailures = phases();
    const snapshots = players.map(player => JSON.parse(player.initialDeltaJson()));
    contexts.forEach((context, index) => context.returnExecutionPlayer(players[index]));
    const afterReturns = phases();
    for (const context of contexts) context.free();
    store.free();
    foreignStore.free();
    return { before, afterFailures, afterReturns, messages, sessions: snapshots.map(snapshot => snapshot.session) };
  });
  assert.deepEqual(playerOwnership.before, ["transferred", "transferred", "transferred"]);
  assert.deepEqual(playerOwnership.afterFailures, playerOwnership.before);
  assert.deepEqual(playerOwnership.afterReturns, ["returned", "returned", "returned"]);
  assert.deepEqual(playerOwnership.sessions, [41, 41, 41]);
  assert.equal(playerOwnership.messages.length, 2);
  assert.ok(playerOwnership.messages.every(message => typeof message === "string" && message.length > 0));

  const foundation = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    foundationSource,
  );
  assert.ok(Math.abs(foundation.duration - 2.65) < 1e-9);
  assert.equal(foundation.metrics.objectCount, 3, "introducer animations bind objects through shared membership");
  assert.ok(foundation.metrics.presentedFrames > 0);
  assert.ok(Math.abs(foundation.frame.objects[0].center[1] - 1.5) < 1e-6);
  assert.ok(foundation.frame.objects.slice(0, 2).every(object => object.reveal === 1));

  const groupFades = await page.evaluate(
    pythonSource => window.noonManimCompat.runLive(pythonSource), groupFadeSource,
  );
  assert.equal(groupFades.metrics.objectCount, 0, "family FadeOut detaches the shared root");
  assert.ok(groupFades.metrics.presentedFrames > 0);
  assert.equal(groupFades.duration, 0.5);

  const crossAdapter = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    crossAdapterSource,
  );
  assert.equal(crossAdapter.duration, 0.3, "Cross must preserve normal authored timing");
  assert.equal(crossAdapter.metrics.objectCount, 2, "Cross must retain two Line leaves");
  assert.ok(crossAdapter.metrics.presentedFrames > 0, "Cross must render through the shared runtime");

  const uncreate = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    uncreateSource,
  );
  assert.equal(uncreate.duration, 4, "Uncreate options must preserve sequential authored timing");
  assert.equal(uncreate.metrics.objectCount, 1, "only remover=False target should remain live");
  assert.ok(uncreate.metrics.presentedFrames > 0, "shared Uncreate options must present");

  const matchingShapes = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    matchingShapesSource,
  );
  assert.ok(
    Math.abs(matchingShapes.duration - 2.1) < 1e-9,
    "public matching-shapes lifecycle must preserve TransformMatchingShapes, Indicate, and hold timing",
  );
  assert.ok(
    matchingShapes.metrics.presentedFrames > 0,
    "public matching-shapes lifecycle must present through Pyodide/WASM",
  );

  const phaseB = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    phaseBSource,
  );
  assert.equal(phaseB.duration, 1, "membership edits preserve continuation timing");
  assert.equal(phaseB.metrics.objectCount, 0, "clear removes the final root");
  assert.ok(phaseB.metrics.presentedFrames > 0, "shared group membership must render");

  const defaultVmobjectStyle = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    defaultVmobjectStyleSource,
  );
  assert.equal(defaultVmobjectStyle.metrics.objectCount, 3);
  assert.ok(defaultVmobjectStyle.metrics.presentedFrames > 0);
  const defaultStyle = defaultVmobjectStyle.frame.objects[0];
  assert.equal(defaultStyle.fill.alpha, 0);
  assert.equal(defaultStyle.stroke.alpha, 1);
  assert.ok(Math.abs(defaultStyle.stroke_width - 0.04) < 1e-7);
  assert.equal(defaultStyle.stroke_width_mode, "screen_space");
  assert.equal(defaultStyle.stroke_join, "miter");
  assert.equal(defaultStyle.stroke_cap, "auto");

  const animateParity = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    animateParitySource,
  );
  assert.ok(Math.abs(animateParity.duration - 5.6) < 1e-9);
  assert.ok(animateParity.metrics.presentedFrames > 0, "shared family animate must render");

  const queryTransforms = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    queryTransformSource,
  );
  assert.equal(queryTransforms.metrics.objectCount, 3);
  assert.ok(queryTransforms.metrics.presentedFrames > 0);
  assert.ok(queryTransforms.frame.objects.every(object => object.bounds.width > 0 && object.bounds.height > 0));

  // Runtime samples qualify both easing interiors and the returning endpoint.
  const ratePage = await browser.newPage();
  ratePage.on("pageerror", error => errors.push(String(error)));
  const times = [0.05, 0.1, 0.15, 0.2, 0.3, 0.5, 0.65, 0.7, 0.75, 0.8,
    0.85, 0.9, 1.0, 1.05, 1.1, 1.2, 1.25, 1.3, 1.4];
  await ratePage.goto(`${baseUrl}/web/manim-raster-host.html`);
  await ratePage.waitForFunction(() => typeof window.noonHostRaster?.ready === "function");
  const sharedRates = await ratePage.evaluate(async ({ source, times }) => {
    await window.noonHostRaster.ready();
    await window.noonHostRaster.load(source, 2);
    const samples = [];
    for (let index = 0; index < times.length; index += 1) {
      const metrics = await window.noonHostRaster.renderThrough(index, times);
      samples.push({ metrics, frame: await window.noonHostRaster.debugFrame() });
    }
    return samples;
  }, { source: rateFunctionSource, times });
  const expectedX = [0.070103716545108, 0.5, 0.929896283454892, 1,
    0.859792566910216, 0.859792566910216, 0.5, 0, 0.5, 1,
    1.15625, 1.5, 2, 2.103515625, 2.5, 3, 3.070556640625, 3.5, 4];
  for (const [index, { frame, metrics }] of sharedRates.entries()) {
    assert.ok(Math.abs(frame.objects[0].center[0] - expectedX[index]) < 1e-5,
      `shared rate function at ${times[index]}s: ${frame.objects[0].center[0]} != ${expectedX[index]}`);
    assert.ok(metrics.presented && metrics.drawCalls > 0);
    assert.ok(Math.abs(metrics.time - times[index]) < 1e-9);
  }
  await ratePage.close();

  let overlapError = null;
  try {
    await page.evaluate(
      (pythonSource) => window.noonManimCompat.runLive(pythonSource),
      overlappingFamilySource,
    );
  } catch (error) {
    overlapError = String(error);
  }
  assert.match(
    overlapError ?? "",
    /ConflictingObjectDrivers/,
    "same-Text concurrent Write/Unwrite must reject atomically before lifecycle mutation",
  );

  // Plain Text Write/Unwrite and mixed ordinary compositions execute through the
  // shared semantic session. Source assertions cover membership at completion;
  // these public reports cover authored timing and stable live canvas ownership.
  const sharedSources = [
    concurrentFamilySource,
    plainTextLifecycleSource,
    mixedFamilyOrdinarySource,
    mixedFamilyOrdinaryEditedSource,
    familyClassQueriesSource,
    familyRootPointsSource,
    familySlicesSource,
    objectQueriesSource,
    objectMembersSource,
    objectMemberControlsSource,
    pathKeywordSource,
    queryHooksSource,
    pointListSource,
    scalarPathSource,
    pointAppendSource,
  ];
  const sharedText = await page.evaluate(
    (sources) => window.noonManimCompat.runLiveSources(sources),
    sharedSources,
  );
  assert.equal(sharedText.sameCanvas, true, "plain Text reruns must retain the mounted canvas");
  if (requestedBackend) {
    const expected = requestedBackend === "webgpu" ? "WebGPU" : "WebGL2";
    for (const result of sharedText.results) {
      resolveQualifiedBackend(expected, result.metrics.backend);
    }
  }
  const reportFor = source => sharedText.results[sharedSources.indexOf(source)];
  console.log(`Pinned ordinary membership controls passed: ${objectMemberControlsFixture.cases.length} cases in authored/live phases; backend ${reportFor(objectMemberControlsSource).metrics.backend}.`);
  console.log(`Pinned path keyword controls passed: ${pathKeywordFixture.cases.length} keyword and ${pathKeywordFixture.quadraticPrecisionCases.length} precision cases in authored/live phases; backend ${reportFor(pathKeywordSource).metrics.backend}.`);
  console.log(`Pinned point-list insertion controls passed: ${pointListFixture.cases.length} same-platform cases in authored/live phases; backend ${reportFor(pointListSource).metrics.backend}.`);
  console.log(`Pinned scalar path precision controls passed: ${scalarPathFixture.cases.length} scalar and ${scalarPathFixture.mutableStrideClosingCases.length} mutable-stride closing cases in authored/live phases; backend ${reportFor(scalarPathSource).metrics.backend}.`);
  console.log(`Pinned point append controls passed: ${pointAppendFixture.cases.length} caller and ${pointAppendFixture.hookCases.length} hook cases in authored/live phases; backend ${reportFor(pointAppendSource).metrics.backend}.`);
  assert.deepEqual(
    sharedText.results.map((result) => result.duration),
    [2, 2, 1, 1.5, 0.4, 0.75, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5],
    "shared Text composition must preserve child-default and explicit play timing",
  );
  assert.deepEqual(
    sharedText.results.map((result) => result.metrics.objectCount),
    [2, 0, 2, 3, 2, 4, 6, 5, 6, 0, 0, 0, 0, 0, 0],
    "Write/Unwrite and mixed composition must publish final scene membership",
  );
  for (const result of sharedText.results) {
    assert.ok(result.metrics.presentedFrames > 0, "shared Text composition must present");
  }

  const latexCreate = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    latexCreateSource,
  );
  assert.equal(latexCreate.duration, 3.5, "MathTex Create must preserve authored timing");
  assert.equal(latexCreate.metrics.objectCount, 4, "MathTex Create/Write must retain both equations and labels");
  assert.ok(latexCreate.metrics.presentedFrames > 0, "MathTex Create must present");

  const spatialMeshAdapters = await page.evaluate(
    (pythonSource) => window.noonManimCompat.runLive(pythonSource),
    spatialMeshAdaptersSource,
  );
  assert.equal(spatialMeshAdapters.metrics.objectCount, 148,
    "solid adapters must retain UV side cells, three Circle caps, and one camera");
  assert.ok(spatialMeshAdapters.metrics.presentedFrames > 0);
  assert.ok(spatialMeshAdapters.metrics.drawCalls > 0,
    "mesh adapters must reach the real retained renderer");
  const meshRows = spatialMeshAdapters.frame.objects.filter(object =>
    ["mesh", "surface_grid"].includes(object.spatial?.draw_kind));
  assert.equal(meshRows.length, 144);
  assert.equal(meshRows.filter(object => object.spatial.draw_kind === "surface_grid").length, 3,
    "compact parametric grids must retain their grid topology");
  const capRows = spatialMeshAdapters.frame.objects.filter(object =>
    object.spatial?.draw_kind === "planar" && !object.spatial.camera_projection);
  assert.equal(capRows.length, 3, "capped primitives must retain ordinary Circle leaves");
  assert.ok(capRows.every(object => object.spatial.composition_domain === "world"));
  assert.equal(spatialMeshAdapters.frame.objects.filter(object => object.spatial?.camera_projection).length, 1);
  assert.ok(meshRows.every(object => object.spatial?.composition_domain === "world"),
    "the worker frame must retain mesh draw kinds rather than flattening adapters to planar paths");
  assert.ok(spatialMeshAdapters.frame.objects.some(object =>
    object.spatial.translation[0] === -1.8 && object.spatial.translation[1] === 0.2),
  "the worker must publish the WorldTransformTo endpoint from the shared timeline");

  let zError = null;
  try {
    await page.evaluate(
      (pythonSource) => window.noonManimCompat.runLive(pythonSource),
      `from noon import *\nresult = Scene()\nLine((0, 0, 1), (1, 0, 0))`,
    );
  } catch (error) {
    zError = String(error);
  }
  assert.match(zError ?? "", /z must be 0/, "non-zero z should fail explicitly");

  assert.deepEqual(errors, [], `browser errors while testing Manim compatibility:\n${errors.join("\n")}`);
  console.log(
    "Manim compatibility smoke passed: construct discovery, shape classes, scene/group semantics, callable and chained animate builders, detached animate auto-add, per-animation timing, play overrides, concurrent shared Text Write, shared Text Write/Unwrite lifecycle, MathTex Create, mixed Text/ordinary composition, shared detached query/dimension transforms, Angle.from_three_points, typed spatial mesh adapters and camera motion, z=0 vectors, and shared deterministic Manim rate-function lowering.",
  );
} finally {
  await browser?.close();
  server.kill("SIGTERM");
}
