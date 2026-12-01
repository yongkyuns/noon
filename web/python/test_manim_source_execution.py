import asyncio
import ast
import inspect
import sys
import time
from types import SimpleNamespace
from pathlib import Path
import textwrap
from unittest.mock import patch
import unittest

from _manim_source_execution import (
    BARRIER_GLOBAL, bind_portable_construct, bind_portable_helpers, compile_authoring_source,
    has_portable_scene_methods,
    authoring_source_scope, cooperative_source_yield_scope, current_source_invocation,
)


def _nested_code_objects(code):
    for value in code.co_consts:
        if isinstance(value, type(code)):
            yield value
            yield from _nested_code_objects(value)


class SourceExecutionTests(unittest.IsolatedAsyncioTestCase):
    async def test_portable_source_cooperates_at_statements_loops_and_eager_comprehensions(self):
        from _manim_source_execution import BARRIER_GLOBAL, execute_authoring_module

        events, callbacks = [], []
        generators = []
        def record(*parts):
            events.append(parts[0] if len(parts) == 1 else tuple(parts))
            time.sleep(0.002)
        class TruthValue:
            def __init__(self, index): self.index = index
            def __bool__(self):
                record("truth", self.index)
                return self.index == 1
        def allowed(index):
            events.append(("filter", index))
            return TruthValue(index)
        def item(index): record("item", index); return index
        def set_item(index): record("set", index); return index
        def key(index): record("key", index); return index
        def value(index): record("value", index); return index + 10
        class Base:
            def play(self, label): events.append(("play", label))
        async def barrier(method, /, *args, **kwargs):
            method(*args, **kwargs)
            events.append("barrier-complete")
        async def checkpoint():
            events.append("yield")
            await asyncio.sleep(0)

        source = textwrap.dedent('''
            class Example(Base):
                def construct(self):
                    record("start")
                    values = [item(i) for i in range(2) if allowed(i)]
                    pairs = {key(i): value(i) for i in range(1)}
                    members = {set_item(i) for i in range(1)}
                    for i in range(2):
                        record("loop", i)
                    def deferred():
                        events.append("deferred")
                    deferred_lambda = lambda: events.append("lambda")
                    deferred_generator = (i for i in range(2))
                    callbacks.extend((deferred, deferred, deferred_lambda))
                    generators.append(deferred_generator)
                    self.play("once")
                    events.append((values, pairs, members))
        ''')
        code, pairs = compile_authoring_source(source)
        namespace = {"Base": Base, "events": events, "callbacks": callbacks,
                     "generators": generators,
                     "record": record, "allowed": allowed, "item": item,
                     "set_item": set_item, "key": key, "value": value,
                     BARRIER_GLOBAL: barrier}
        await execute_authoring_module(code, namespace)
        scene = namespace["Example"]()
        portable = bind_portable_construct(scene.construct, pairs)
        self.assertIsNotNone(portable)
        self.assertFalse(inspect.iscoroutinefunction(scene.construct))
        with cooperative_source_yield_scope(checkpoint):
            await portable()

        expected_source_events = [
            "start", ("filter", 0), ("truth", 0), ("filter", 1), ("truth", 1), ("item", 1),
            ("key", 0), ("value", 0), ("set", 0), ("loop", 0), ("loop", 1),
            ("play", "once"), "barrier-complete", ([1], {0: 10}, {0}),
        ]
        self.assertEqual([event for event in events if event != "yield"], expected_source_events)
        self.assertGreaterEqual(events.count("yield"), 6)
        self.assertLess(events.index("start"), events.index("yield"))
        self.assertLess(events.index(("filter", 0)), events.index(("filter", 1)))
        self.assertLess(events.index(("key", 0)), events.index(("value", 0)))
        self.assertEqual(len(callbacks), 3)
        self.assertIs(callbacks[0], callbacks[1])
        self.assertFalse(inspect.iscoroutinefunction(callbacks[0]))
        self.assertFalse(inspect.iscoroutinefunction(callbacks[2]))
        self.assertEqual(next(generators[0]), 0)
        self.assertEqual(next(generators[0]), 1)
        self.assertNotIn("deferred", events)
        callbacks[0]()
        self.assertEqual(events[-1], "deferred")
        callbacks[2]()
        self.assertEqual(events[-1], "lambda")

    async def test_portable_source_checkpoint_is_noop_without_host_callback(self):
        from _manim_source_execution import execute_authoring_module
        events = []
        class Base:
            def play(self, value): events.append(("play", value))
        namespace = {"events": events, "Base": Base}
        code, pairs = compile_authoring_source('''class Example(Base):
    def construct(self):
        events.append("before")
        for item in range(2):
            events.append(item)
        events.append("after")
        self.play(1)
''')
        await execute_authoring_module(code, namespace)
        scene = namespace["Example"]()
        portable = bind_portable_construct(scene.construct, pairs)
        async def barrier(method, /, *args, **kwargs): method(*args, **kwargs)
        namespace[BARRIER_GLOBAL] = barrier
        with authoring_source_scope():
            await portable()
        self.assertEqual(events, ["before", 0, 1, "after", ("play", 1)])

    async def test_host_wait_does_not_consume_source_checkpoint_quantum(self):
        from _manim_source_execution import await_source_checkpoint
        clock = [0.0]
        yields = []
        async def checkpoint():
            yields.append(clock[0])
            clock[0] += 0.01
        with patch("_manim_source_execution.perf_counter", side_effect=lambda: clock[0]):
            with cooperative_source_yield_scope(checkpoint):
                clock[0] = 0.002
                await await_source_checkpoint()
                await await_source_checkpoint()
        self.assertEqual(yields, [0.002])

    async def test_module_barrier_path_cooperates_between_source_statements(self):
        from _manim_source_execution import MODULE_BARRIER_GLOBAL, execute_authoring_module
        events = []
        def record(value):
            events.append(value)
            time.sleep(0.002)
        class Scene:
            def wait(self, duration): events.append(("wait", duration))
        async def barrier(method, /, *args, **kwargs): method(*args, **kwargs)
        async def checkpoint():
            events.append("yield")
            await asyncio.sleep(0)
        source = 'record("module-start")\nscene.wait(1)\nrecord("module-end")\n'
        code, pairs = compile_authoring_source(source)
        self.assertFalse(pairs)
        namespace = {"record": record, "scene": Scene(), MODULE_BARRIER_GLOBAL: barrier}
        with cooperative_source_yield_scope(checkpoint):
            with authoring_source_scope():
                await execute_authoring_module(code, namespace)
        self.assertEqual([event for event in events if event != "yield"],
                         ["module-start", ("wait", 1), "module-end"])
        self.assertGreaterEqual(events.count("yield"), 1)

    async def test_module_checkpoints_preserve_docstring_and_future_imports(self):
        from _manim_source_execution import MODULE_BARRIER_GLOBAL, execute_authoring_module
        events = []
        class Scene:
            def wait(self, duration): events.append(("wait", duration))
        async def barrier(method, /, *args, **kwargs): method(*args, **kwargs)
        source = '''"""Module documentation."""
from __future__ import annotations
from __future__ import generator_stop
scene.wait(1)
value: MissingName = 2
'''
        code, pairs = compile_authoring_source(source)
        self.assertFalse(pairs)
        namespace = {"scene": Scene(), MODULE_BARRIER_GLOBAL: barrier}
        await execute_authoring_module(code, namespace)
        self.assertEqual(namespace["__doc__"], "Module documentation.")
        self.assertEqual(namespace["__annotations__"], {"value": "MissingName"})
        self.assertEqual(events, [("wait", 1)])

    async def test_explicit_module_preparation_finishes_before_scene_definition(self):
        from _manim_source_execution import execute_authoring_module
        for portable in (False, True):
            with self.subTest(portable=portable):
                events = []
                release = asyncio.Event()
                async def prepare():
                    events.append("preparing")
                    await release.wait()
                    events.append("prepared")
                source = textwrap.dedent("""
                    await prepare()
                    class Example:
                        events.append("defined")
                        def construct(self):
                            self.wait(0.2)
                """)
                code, pairs = compile_authoring_source(source, portable=portable)
                namespace = {"prepare": prepare, "events": events}
                task = asyncio.create_task(execute_authoring_module(code, namespace))
                await asyncio.sleep(0)
                self.assertEqual(events, ["preparing"])
                self.assertNotIn("Example", namespace)
                release.set()
                await task
                self.assertEqual(events, ["preparing", "prepared", "defined"])
                self.assertEqual(bool(pairs), portable)
                self.assertFalse(inspect.iscoroutinefunction(namespace["Example"].construct))

    async def test_source_invocation_restores_cleanup_after_failure(self):
        cleanups = []
        self.assertIsNone(current_source_invocation())
        with authoring_source_scope():
            ordinary = current_source_invocation()
            ordinary.cleanup.callback(cleanups.append, "ordinary")
            with self.assertRaisesRegex(RuntimeError, "source failed"):
                with authoring_source_scope():
                    nested = current_source_invocation()
                    self.assertIsNot(nested, ordinary)
                    nested.cleanup.callback(cleanups.append, "nested")
                    await asyncio.sleep(0)
                    raise RuntimeError("source failed")
            self.assertIs(current_source_invocation(), ordinary)
            self.assertEqual(cleanups, ["nested"])
        self.assertEqual(cleanups, ["nested", "ordinary"])
        self.assertIsNone(current_source_invocation())

    async def test_source_invocations_are_isolated_between_tasks(self):
        async def observe():
            with authoring_source_scope():
                invocation = current_source_invocation()
                await asyncio.sleep(0)
                self.assertIs(current_source_invocation(), invocation)
                return invocation
        first, second = await asyncio.gather(observe(), observe())
        self.assertIsNot(first, second)
        self.assertIsNone(current_source_invocation())

    def compile_scene(self, source, namespace=None):
        namespace = {} if namespace is None else namespace
        code, pairs = compile_authoring_source(textwrap.dedent(source))
        exec(code, namespace)
        scene = namespace["Example"]()
        return scene, bind_portable_construct(scene.construct, pairs), namespace

    async def test_each_barrier_waits_before_later_source_runs(self):
        events = []
        release = asyncio.Event()

        class Base:
            def play(self, *args, **kwargs):
                events.append(("play", args, kwargs))

            def wait(self, duration):
                events.append(("wait", duration))

        async def await_barrier(method, *args, **kwargs):
            method(*args, **kwargs)
            await release.wait()
            events.append("completed")

        scene, portable, _ = self.compile_scene('''
            class Example(Base):
                def construct(self):
                    events.append("before")
                    self.play(argument(), *[2], run_time=keyword())
                    events.append("after play")
                    self.wait(0.5)
                    events.append("after wait")
        ''', {"Base": Base, "events": events,
              "argument": lambda: events.append("argument") or 1,
              "keyword": lambda: events.append("keyword") or 3,
              BARRIER_GLOBAL: await_barrier})
        self.assertFalse(inspect.iscoroutinefunction(scene.construct))
        self.assertTrue(inspect.iscoroutinefunction(portable))
        task = asyncio.create_task(portable())
        await asyncio.sleep(0)
        self.assertEqual(events, ["before", "argument", "keyword", ("play", (1, 2), {"run_time": 3})])
        release.set()
        await task
        self.assertEqual(events[-5:], ["completed", "after play", ("wait", 0.5), "completed", "after wait"])

    async def test_same_class_helpers_suspend_in_order_without_replacing_methods(self):
        import noon
        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            import _manim_scene

        events = []
        release = asyncio.Event()

        def wait(scene, duration):
            async def pending():
                events.append(duration)
                await release.wait()
            return pending()

        source = textwrap.dedent('''
            class Example(Scene):
                def inner(self, duration=0.5):
                    self.wait(duration)
                    return "inner"
                def outer(self):
                    return self.inner()
                def construct(self):
                    events.append(self.outer())
        ''')
        code, pairs = compile_authoring_source(source)
        namespace = {"Scene": noon.Scene, "events": events, BARRIER_GLOBAL: _manim_scene.await_source_barrier}
        exec(code, namespace)
        scene = namespace["Example"]()
        scene._canonical_authoring_context = object()
        original = scene.outer.__func__
        self.assertIsNone(bind_portable_construct(scene.outer, pairs))
        with patch.object(noon.Scene, "wait", wait):
            task = asyncio.create_task(_manim_scene.execute_construct(scene, portable_constructs=pairs))
            await asyncio.sleep(0)
            self.assertEqual(events, [0.5])
            self.assertIs(scene.outer.__func__, original)
            self.assertFalse(inspect.iscoroutinefunction(scene.inner))
            release.set()
            await task
        self.assertEqual(events, [0.5, "inner"])
        self.assertFalse(hasattr(scene, _manim_scene._PORTABLE_HELPERS))

        scene.inner = type(scene).inner  # A bare instance function is not bound.
        self.assertIsNone(bind_portable_helpers(scene.construct, pairs))
        scene.inner = lambda: "override"
        self.assertIsNone(bind_portable_helpers(scene.construct, pairs))
        await _manim_scene.execute_construct(scene, portable_constructs=pairs)
        self.assertEqual(events[-1], "override")

    def test_unreachable_helper_graph_preserves_live_construct(self):
        scene, portable, _ = self.compile_scene('''
            if False:
                class Unreachable:
                    def construct(self):
                        self.step()
                    def step(self):
                        self.wait(1)
            class Example:
                def construct(self):
                    self.wait(1)
        ''')
        self.assertIsNotNone(portable)
        self.assertIs(portable.__self__, scene)

    async def test_effect_preparation_suspends_before_later_source_calls(self):
        events, release = [], asyncio.Event()
        class Target:
            def add_effect(self, name): events.append(name)
        async def barrier(method, *args, **kwargs):
            method(*args, **kwargs)
            await release.wait()
        from _manim_source_execution import MODULE_BARRIER_GLOBAL
        _, portable, _ = self.compile_scene("""
            class Example:
                def construct(self):
                    targets[0].add_effect("material")
                    events.append("continued")
        """, {"targets": [Target()], "events": events, MODULE_BARRIER_GLOBAL: barrier})
        task = asyncio.create_task(portable())
        await asyncio.sleep(0)
        self.assertEqual(events, ["material"])
        release.set()
        await task
        self.assertEqual(events, ["material", "continued"])

    async def test_resource_results_suspend_in_assignments_and_chained_calls(self):
        events, release = [], asyncio.Event()
        class Target:
            def add_effect(self):
                events.append("material")
                return self
            def move_to(self):
                events.append("moved")
                return self
        class Base:
            def add(self, value):
                events.append("member")
                return value
        async def barrier(method, *args, **kwargs):
            value = method(*args, **kwargs)
            await release.wait()
            return value
        from _manim_source_execution import MODULE_BARRIER_GLOBAL
        target = Target()
        _, portable, _ = self.compile_scene("""
            class Example(Base):
                def construct(self):
                    bound = self.add(target.add_effect().move_to())
                    assert bound is target
                    events.append("continued")
        """, {"Base": Base, "target": target, "events": events, MODULE_BARRIER_GLOBAL: barrier})
        task = asyncio.create_task(portable())
        await asyncio.sleep(0)
        self.assertEqual(events, ["material"])
        release.set()
        await task
        self.assertEqual(events, ["material", "moved", "member", "continued"])

        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            from _manim_scene import await_module_source_barrier
        class UserAwaitable:
            def __await__(self): raise AssertionError("arbitrary return value was awaited")
        value = UserAwaitable()
        class Other:
            def add_effect(self): return value
        self.assertIs(await await_module_source_barrier(Other().add_effect), value)

    async def test_move_along_path_is_an_ordered_source_barrier(self):
        events = []
        release = asyncio.Event()

        class Base:
            def play(self, *animations, **kwargs):
                events.append((animations, kwargs))

        async def barrier(method, *args, **kwargs):
            method(*args, **kwargs)
            await release.wait()
            events.append("path complete")

        _, portable, _ = self.compile_scene("""
            class Example(Base):
                def construct(self):
                    self.play(MoveAlongPath(dot, graph, rate_func=linear))
                    events.append("after path")
        """, {
            "Base": Base,
            "MoveAlongPath": lambda target, path, **kwargs: (target, path, kwargs),
            "dot": object(),
            "graph": object(),
            "linear": "linear",
            "events": events,
            BARRIER_GLOBAL: barrier,
        })
        task = asyncio.create_task(portable())
        await asyncio.sleep(0)
        self.assertEqual(len(events), 1)
        self.assertIsInstance(events[0][0][0], tuple)
        self.assertEqual(events[0][0][0][2], {"rate_func": "linear"})
        self.assertFalse(task.done())
        release.set()
        await task
        self.assertEqual(events[-2:], ["path complete", "after path"])

    async def test_globals_closure_defaults_and_definition_effects_are_not_replayed(self):
        effects = []
        async def await_barrier(method, *args, **kwargs):
            return method(*args, **kwargs)
        scene, portable, _ = self.compile_scene('''
            effects.append("module")
            def factory():
                closed = [7]
                class Example:
                    effects.append("class")
                    def construct(self, default=effects.append("default") or 2, *, kw=3):
                        self.wait(closed[0] + default + kw)
                    def wait(self, value):
                        effects.append(value)
                return Example
            Example = factory()
        ''', {"effects": effects, BARRIER_GLOBAL: await_barrier})
        self.assertEqual(effects, ["module", "class", "default"])
        await portable()
        self.assertEqual(effects, ["module", "class", "default", 12])
        self.assertEqual(scene.construct.__func__.__defaults__, (2,))

    async def test_loop_branches_exception_and_finally_order(self):
        events = []
        class Base:
            def play(self, number):
                events.append(number)
                if number == 2:
                    raise ValueError("stop")
        async def barrier(method, *args, **kwargs):
            return method(*args, **kwargs)
        _, portable, _ = self.compile_scene('''
            class Example(Base):
                def construct(self):
                    try:
                        for i in range(4):
                            if i:
                                self.play(i)
                    except ValueError as error:
                        events.append(str(error))
                    finally:
                        events.append("finally")
        ''', {"Base": Base, "events": events, BARRIER_GLOBAL: barrier})
        await portable()
        self.assertEqual(events, [1, 2, "stop", "finally"])

    async def test_cancellation_does_not_continue_or_replay(self):
        events = []
        class Base:
            def wait(self, duration):
                events.append("admitted")
        async def barrier(method, *args, **kwargs):
            method(*args, **kwargs)
            await asyncio.Event().wait()
        _, portable, _ = self.compile_scene('''
            class Example(Base):
                def construct(self):
                    try:
                        self.wait(1)
                        events.append("late")
                    finally:
                        events.append("finally")
        ''', {"Base": Base, "events": events, BARRIER_GLOBAL: barrier})
        task = asyncio.create_task(portable())
        await asyncio.sleep(0)
        task.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await task
        self.assertEqual(events, ["admitted", "finally"])

    def test_indirect_and_ambiguous_constructs_keep_original_execution(self):
        bodies = [
            "p = self.play\np(1)",
            "result = self.play(1)",
            "self.play(1)\nhelper(self)",
            "self.play(1)\nself.helper()",
            "self.play(1)\nsuper().construct()",
            "self.play(1)\nself.play = replacement",
            "self.play(1)\nself.add = replacement",
            "self.play(1)\ndel self.clear",
            "self.play(1)\nself.__dict__['wait'] = replacement",
            "self.play(1)\nyield 2",
            "self.play(1)\nf = lambda: self.wait(1)",
            "self.play(1)\ndef helper():\n    self.wait(1)",
            "self.play(1)\neval('self.wait(1)')",
            "self.play(1)\n_noon_await_source_barrier = 1",
        ]
        for body in bodies:
            with self.subTest(body=body):
                source = "class Example:\n    def construct(self):\n" + textwrap.indent(body, "        ")
                _, pairs = compile_authoring_source(source)
                self.assertEqual(pairs, {})
        _, pairs = compile_authoring_source("class Example:\n    async def construct(self):\n        await self.wait(1)\n")
        self.assertEqual(pairs, {})

    def test_raster_image_gallery_uses_portable_continuation(self):
        source = Path(__file__).with_name("examples").joinpath("raster_image.py").read_text()
        _, pairs = compile_authoring_source(source, filename="raster_image.py")
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "RasterImage.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

    def test_character_showcases_use_portable_continuations(self):
        examples = Path(__file__).with_name("examples")
        for filename, scene_name, methods in (
            ("showcase_character_rigs.py", "CharacterRigs", ("construct", "_add_bird")),
            ("showcase_shape_characters.py", "ShapeCharacters", ("construct", "_bind_outline")),
            ("showcase_drawn_sleeve_fold.py", "DrawnSleeveFold", ("construct",)),
            ("showcase_retarget_blink.py", "RetargetBlink", ("construct",)),
        ):
            with self.subTest(filename=filename):
                _, pairs = compile_authoring_source((examples / filename).read_text(), filename=filename)
                self.assertCountEqual([code.co_qualname for code in pairs],
                                      [f"{scene_name}.{method}" for method in methods])
                self.assertTrue(all(code.co_flags & inspect.CO_COROUTINE for code in pairs.values()))

    def test_initial_audio_declaration_keeps_the_ordinary_scene_portable(self):
        source = textwrap.dedent('''
            from noon import *

            class AudioWithOrdinaryPlay(Scene):
                def construct(self):
                    self.audio(
                        AudioSource.small_discovery(),
                        duration=3.0,
                        gain=0.5,
                        fade_in=0.5,
                        fade_out=0.5,
                    )
                    self.play(Create(Circle(radius=0.5)), run_time=1.0)
                    self.wait(2.0)
        ''').lstrip()
        _, pairs = compile_authoring_source(source, filename="audio_with_ordinary_play.py")
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "AudioWithOrdinaryPlay.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

    def test_showcases_with_sections_use_portable_continuations(self):
        examples = Path(__file__).with_name("examples")
        for filename, scene_name in (
            ("showcase_wave_interference.py", "WaveInterference"),
            ("showcase_editorial_cover.py", "EditorialCover"),
            ("showcase_night_freight.py", "NightFreight"),
        ):
            with self.subTest(filename=filename):
                _, pairs = compile_authoring_source(examples.joinpath(filename).read_text(), filename=filename)
                self.assertEqual(len(pairs), 1)
                original, portable = next(iter(pairs.items()))
                self.assertEqual(original.co_qualname, scene_name + ".construct")
                self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

    def test_section_overrides_cannot_hide_uncompiled_barriers(self):
        import noon
        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            from _manim_scene import _portable_scene_methods

        scene = object.__new__(noon.Scene)
        methods = _portable_scene_methods(scene)
        self.assertIs(methods.get("next_section"), noon.Scene.next_section)
        self.assertTrue(has_portable_scene_methods(scene, **methods))
        scene.next_section = lambda *args: scene.wait(1)
        self.assertFalse(has_portable_scene_methods(scene, **methods))

        class Override(noon.Scene):
            def next_section(self, *args):
                return self.wait(1)

        class Descriptor(noon.Scene):
            @property
            def next_section(self):
                raise AssertionError("admission invoked authored descriptor")

        for scene_type in (Override, Descriptor):
            with self.subTest(scene_type=scene_type):
                self.assertFalse(has_portable_scene_methods(object.__new__(scene_type), **methods))

    def test_zoomed_scene_gallery_uses_portable_continuation(self):
        source = Path(__file__).with_name("examples").joinpath("zoomed_scene.py").read_text()
        _, pairs = compile_authoring_source(source, filename="zoomed_scene.py")
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "RetainedZoom.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

    def test_following_graph_camera_uses_portable_continuation(self):
        filename = "manim_example_following_graph_camera.py"
        source = Path(__file__).with_name("examples").joinpath(filename).read_text()
        _, pairs = compile_authoring_source(source, filename=filename)
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "FollowingGraphCamera.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

    def test_spatial_gallery_uses_portable_camera_barriers(self):
        examples = Path(__file__).with_name("examples")
        for filename in ("showcase_spatial_scene.py", "showcase_three_d_axes.py"):
            with self.subTest(filename=filename):
                _, pairs = compile_authoring_source(examples.joinpath(filename).read_text())
                self.assertEqual(len(pairs), 1)
                self.assertIn(BARRIER_GLOBAL, next(iter(pairs.values())).co_names)

        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            from _manim_scene import _portable_scene_methods
            from _noon_spatial import ThreeDScene

            scene = object.__new__(ThreeDScene)
            methods = _portable_scene_methods(scene, ("move_camera",))
            self.assertTrue(has_portable_scene_methods(scene, **methods))
            scene.move_camera = lambda **kwargs: scene.wait(1)
            self.assertFalse(has_portable_scene_methods(scene, **methods))
            self.assertTrue(has_portable_scene_methods(scene, **_portable_scene_methods(scene, ("wait",))))

    def test_unrelated_camera_method_in_callback_keeps_portable_construct(self):
        _, pairs = compile_authoring_source(textwrap.dedent('''
            class Example(Scene):
                def construct(self):
                    def updater(camera):
                        camera.move_camera()
                    self.wait(0.1)
        '''))
        self.assertEqual(len(pairs), 1)

    def test_timed_supplementary_camera_fixtures_are_portable(self):
        examples = Path(__file__).with_name("examples")
        filenames = (
            "manim_example_fixed_in_frame_mobject_test.py",
            "manim_example_three_d_camera_rotation.py",
            "manim_example_three_d_camera_illusion_rotation.py",
            "manim_example_following_graph_camera.py",
            "manim_example_moving_zoomed_scene_around.py",
        )
        for filename in filenames:
            with self.subTest(filename=filename):
                source = examples.joinpath(filename).read_text()
                code, pairs = compile_authoring_source(source, filename=filename)
                constructs = [
                    item for item in _nested_code_objects(code)
                    if item.co_name == "construct"
                ]
                self.assertEqual(len(constructs), 1)
                original = constructs[0]
                explicit_async = bool(original.co_flags & inspect.CO_COROUTINE)
                compiled_portable = original in pairs and bool(
                    pairs[original].co_flags & inspect.CO_COROUTINE
                )
                self.assertTrue(explicit_async or compiled_portable)
                if explicit_async:
                    tree = ast.parse(source, filename=filename)
                    construct = next(
                        node for node in ast.walk(tree)
                        if isinstance(node, ast.AsyncFunctionDef)
                        and node.name == "construct"
                    )
                    parents = {
                        child: parent
                        for parent in ast.walk(construct)
                        for child in ast.iter_child_nodes(parent)
                    }
                    for node in ast.walk(construct):
                        if (
                            isinstance(node, ast.Call)
                            and isinstance(node.func, ast.Attribute)
                            and isinstance(node.func.value, ast.Name)
                            and node.func.value.id == "self"
                            and node.func.attr in {"play", "wait", "move_camera"}
                        ):
                            self.assertIsInstance(parents.get(node), ast.Await)

    def test_static_camera_surface_fixtures_select_native_point_lighting(self):
        examples = Path(__file__).with_name("examples")
        for filename in (
            "manim_example_three_d_light_source_position.py",
            "manim_example_three_d_surface_plot.py",
        ):
            with self.subTest(filename=filename):
                tree = ast.parse(examples.joinpath(filename).read_text(), filename=filename)
                surfaces = [
                    node for node in ast.walk(tree)
                    if isinstance(node, ast.Call)
                    and isinstance(node.func, ast.Name)
                    and node.func.id == "Surface"
                ]
                self.assertEqual(len(surfaces), 1)
                options = {keyword.arg: keyword.value for keyword in surfaces[0].keywords}
                self.assertIsInstance(options.get("shade_in_3d"), ast.Constant)
                self.assertIs(options["shade_in_3d"].value, False)
                self.assertIsInstance(options.get("point_lit"), ast.Constant)
                self.assertIs(options["point_lit"].value, True)

    def test_click_indicate_gallery_uses_portable_continuation(self):
        source = Path(__file__).with_name("examples").joinpath("showcase_pointer_selection.py").read_text()
        _, pairs = compile_authoring_source(source, filename="showcase_pointer_selection.py")
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "PointerSelection.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

    def test_moving_zoomed_example_uses_portable_continuation(self):
        source = Path(__file__).with_name("examples").joinpath(
            "manim_example_moving_zoomed_scene_around.py").read_text()
        _, pairs = compile_authoring_source(source, filename="moving_zoomed.py")
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "MovingZoomedSceneAround.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

        import noon
        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            from _manim_scene import _portable_scene_methods
        scene = object.__new__(noon.Scene)
        methods = _portable_scene_methods(scene)
        self.assertTrue(has_portable_scene_methods(scene, **methods))
        for name in ("add_foreground_mobject", "add_foreground_mobjects"):
            with self.subTest(name=name):
                self.assertIs(methods[name], getattr(noon.Scene, name))
                setattr(scene, name, lambda *args: scene.wait(1))
                self.assertFalse(has_portable_scene_methods(scene, **methods))
                delattr(scene, name)

    def test_translation_drag_gallery_uses_portable_continuation_and_canonical_drag_binding(self):
        source = Path(__file__).with_name("examples").joinpath("showcase_translation_drag.py").read_text()
        _, pairs = compile_authoring_source(source, filename="showcase_translation_drag.py")
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "TranslationDrag.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)

        import noon
        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            from _manim_scene import _portable_scene_methods
        scene = object.__new__(noon.Scene)
        methods = _portable_scene_methods(scene)
        self.assertIs(methods.get("set_drag_targets"), noon.Scene.set_drag_targets)
        self.assertTrue(has_portable_scene_methods(scene, **methods))
        scene.set_drag_targets = lambda *args: scene.wait(1)
        self.assertFalse(has_portable_scene_methods(scene, **methods))

    def test_click_binding_overrides_cannot_hide_uncompiled_barriers(self):
        import noon
        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            from _manim_scene import _portable_scene_methods

        scene = object.__new__(noon.Scene)
        methods = _portable_scene_methods(scene)
        self.assertIs(methods.get("on_click"), noon.Scene.on_click)
        self.assertTrue(has_portable_scene_methods(scene, **methods))
        scene.on_click = lambda *args: scene.wait(1)
        self.assertFalse(has_portable_scene_methods(scene, **methods))

        class Override(noon.Scene):
            def on_click(self, *args):
                return self.wait(1)

        class Descriptor(noon.Scene):
            @property
            def on_click(self):
                raise AssertionError("admission invoked authored descriptor")

        for scene_type in (Override, Descriptor):
            with self.subTest(scene_type=scene_type):
                self.assertFalse(has_portable_scene_methods(object.__new__(scene_type), **methods))

    def test_decorators_are_not_replayed_or_unwrapped(self):
        effects = []
        def decorate(function):
            effects.append("decorated")
            return function
        code, pairs = compile_authoring_source('class Example:\n    @decorate\n    def construct(self):\n        self.wait(1)\n')
        namespace = {"decorate": decorate}
        exec(code, namespace)
        self.assertEqual(effects, ["decorated"])
        self.assertIsNone(bind_portable_construct(namespace["Example"]().construct, pairs))

    def test_errors_keep_original_source_line(self):
        with self.assertRaises(SyntaxError) as caught:
            compile_authoring_source("class Example:\n    def construct(self):\n        self.play(\n", "user-scene.py")
        self.assertEqual(caught.exception.filename, "user-scene.py")
        self.assertEqual(caught.exception.lineno, 3)

    def test_transform_matching_shapes_gallery_uses_portable_continuations(self):
        source = Path(__file__).with_name("examples").joinpath(
            "ordinary_transform_matching_shapes.py"
        ).read_text()
        _, pairs = compile_authoring_source(source, filename="ordinary_transform_matching_shapes.py")
        self.assertEqual(len(pairs), 1)
        original, portable = next(iter(pairs.items()))
        self.assertEqual(original.co_qualname, "OrdinaryTransformMatchingShapes.construct")
        self.assertTrue(portable.co_flags & inspect.CO_COROUTINE)


    def test_static_async_and_export_source_never_allocates_an_ast(self):
        cases = [
            ("\n".join(f"value_{i} = {i}" for i in range(1000)), True),
            ("class Example:\n    def construct(self):\n        self.add(1)\n", True),
            ("class Example:\n    async def construct(self):\n        await self.wait(1)\n", True),
            ("class Example:\n    def construct(self):\n        self.wait(1)\n", False),
        ]
        for source, portable in cases:
            with self.subTest(source=source[:60], portable=portable):
                with patch("_manim_source_execution.ast.parse", side_effect=AssertionError("AST allocated")):
                    code, pairs = compile_authoring_source(source, portable=portable)
                self.assertEqual(pairs, {})
                self.assertEqual(code, compile(source, "<string>", "exec", dont_inherit=True))

    def test_instance_class_and_rebound_method_overrides_are_not_admitted(self):
        class Base:
            def play(self, *args): pass
            def wait(self, *args): pass
        scene = Base()
        self.assertTrue(has_portable_scene_methods(scene, play=Base.play, wait=Base.wait))
        for name in ("play", "wait"):
            for replacement in (lambda *args: None, getattr(Base(), name)):
                with self.subTest(name=name, replacement=replacement):
                    scene = Base()
                    setattr(scene, name, replacement)
                    self.assertFalse(has_portable_scene_methods(scene, play=Base.play, wait=Base.wait))
        class Override(Base):
            def wait(self, *args): pass
        self.assertFalse(has_portable_scene_methods(Override(), play=Base.play, wait=Base.wait))

    async def test_unmatched_portable_construct_keeps_ordinary_fallback(self):
        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            import _manim_scene
        import noon

        events = []

        class Example(noon.Scene):
            def construct(self):
                events.append("ordinary")

        scene = Example()
        scene._canonical_authoring_context = object()
        # A truthy pair map exercises portable admission, while an unmatched
        # construct must never be inspected as if it were portable.
        await _manim_scene.execute_construct(scene, portable_constructs={object(): object()})
        self.assertEqual(events, ["ordinary"])

    async def test_source_invocation_stops_module_candidate_before_scene_lifecycle(self):
        import noon
        with patch.dict(sys.modules, {"js": SimpleNamespace(noonResolveAnimationOptions=lambda *args: None)}):
            import _manim_scene

        events = []
        class Example(noon.Scene):
            def __init__(self):
                events.append(("init", _manim_scene._default_synchronous_continuation_candidate(self)))
                super().__init__()
            def setup(self):
                events.append(("setup", _manim_scene._default_synchronous_continuation_candidate(self)))
            def construct(self):
                events.append(("construct", _manim_scene._default_synchronous_continuation_candidate(self)))
            def tear_down(self):
                events.append(("tear_down", _manim_scene._default_synchronous_continuation_candidate(self)))

        with authoring_source_scope():
            self.assertTrue(_manim_scene._default_synchronous_continuation_candidate(
                Example.__new__(Example)))
        scene = Example()
        await _manim_scene.execute_construct(scene)
        self.assertEqual(events, [
            ("init", False), ("setup", False), ("construct", True), ("tear_down", False),
        ])

    def test_admission_does_not_invoke_descriptors_or_dynamic_lookup(self):
        effects = []
        class Base:
            def play(self, *args): pass
            def wait(self, *args): pass
        class Descriptor(Base):
            @property
            def wait(self):
                effects.append("get wait")
                return lambda *args: None
        class Dynamic(Base):
            def __getattribute__(self, name):
                effects.append(name)
                return super().__getattribute__(name)
        for scene in (Descriptor(), Dynamic()):
            self.assertFalse(has_portable_scene_methods(scene, play=Base.play, wait=Base.wait))
        self.assertEqual(effects, [])

    def test_membership_overrides_cannot_hide_uncompiled_barriers(self):
        class Base:
            def play(self, *args): pass
            def wait(self, *args): pass
            def add(self, *args): pass
            def remove(self, *args): pass
            def clear(self, *args): pass
        methods = {name: getattr(Base, name) for name in ("play", "wait", "add", "remove", "clear")}
        self.assertTrue(has_portable_scene_methods(Base(), **methods))
        for name in ("add", "remove", "clear"):
            with self.subTest(name=name):
                overridden = type("Example", (Base,), {name: lambda self: self.wait(1)})
                self.assertFalse(has_portable_scene_methods(overridden(), **methods))

    async def test_lambda_callbacks_keep_identity_closure_and_synchronous_results(self):
        events = []
        class Base:
            def play(self, callback):
                self.callback = callback
                self.assertion = callback(3)
            def wait(self, duration):
                events.append(self.callback(4))
        async def barrier(method, *args, **kwargs):
            return method(*args, **kwargs)
        scene, portable, _ = self.compile_scene('''
            class Example(Base):
                def construct(self):
                    value = 2
                    callback = lambda item: item + value
                    events.append(callback)
                    self.play(callback)
                    value = 7
                    self.wait(1)
                    events.append(callback)
        ''', {"Base": Base, "events": events, BARRIER_GLOBAL: barrier})
        self.assertIsNotNone(portable)
        await portable()
        self.assertEqual(scene.assertion, 5)
        self.assertEqual(events[1], 11)
        self.assertIs(events[0], events[2])
        self.assertIs(events[0], scene.callback)
        self.assertFalse(inspect.iscoroutinefunction(scene.callback))

    async def test_nested_callback_definitions_and_defaults_run_once(self):
        events = []
        class Base:
            def play(self, callback):
                events.append(callback(2))
            def wait(self, duration): pass
        async def barrier(method, *args, **kwargs):
            return method(*args, **kwargs)
        _, portable, _ = self.compile_scene('''
            class Example(Base):
                def construct(self):
                    offset = 3
                    def callback(value, scale=events.append("default") or 4):
                        return value * scale + offset
                    self.play(callback)
                    offset = 5
                    self.play(callback)
                    self.wait(0.5)
        ''', {"Base": Base, "events": events, BARRIER_GLOBAL: barrier})
        self.assertEqual(events, [])
        await portable()
        self.assertEqual(events, ["default", 11, 13])

    def test_callbacks_with_hidden_scene_barriers_or_introspection_stay_original(self):
        bodies = [
            "lambda: other.wait(1)", "lambda: globals()['self']", "lambda: self",
            "lambda: helper(self)", "lambda: eval('scene.play(1)')",
        ]
        for callback in bodies:
            with self.subTest(callback=callback):
                _, pairs = compile_authoring_source(
                    f"class Example:\n    def construct(self):\n        f = {callback}\n        self.wait(1)\n"
                )
                self.assertEqual(pairs, {})
        _, pairs = compile_authoring_source('''class Example:
    def construct(self):
        def helper():
            return other.play(1)
        self.wait(1)
''')
        self.assertEqual(pairs, {})

    async def test_module_scene_context_survives_barriers_and_restores_after_failure(self):
        from contextvars import ContextVar
        from types import SimpleNamespace
        import sys

        active = ContextVar("test_authoring_scene", default="outer")
        reactive = SimpleNamespace(_enter_authoring_scene=active.set, _leave_authoring_scene=active.reset)
        with patch.dict(sys.modules, {"_manim_reactive": reactive}):
            with self.assertRaisesRegex(RuntimeError, "source failed"):
                with authoring_source_scope():
                    invocation = current_source_invocation()
                    invocation.select_authoring_scene("first")
                    await asyncio.sleep(0)
                    self.assertEqual(active.get(), "first")
                    invocation.select_authoring_scene("second")
                    self.assertEqual(active.get(), "second")
                    with authoring_source_scope():
                        current_source_invocation().select_authoring_scene("nested")
                        await asyncio.sleep(0)
                        self.assertEqual(active.get(), "nested")
                    self.assertEqual(active.get(), "second")
                    invocation.select_authoring_scene("first")
                    self.assertEqual(active.get(), "first")
                    raise RuntimeError("source failed")
            self.assertEqual(active.get(), "outer")

    async def test_module_barriers_preserve_namespace_definition_effects_and_order(self):
        from _manim_source_execution import MODULE_BARRIER_GLOBAL, execute_authoring_module
        events = []
        release = asyncio.Event()
        class Base:
            def play(self, value, **kwargs):
                events.append((value, kwargs))
        async def barrier(method, /, *args, **kwargs):
            method(*args, **kwargs)
            await release.wait()
            events.append("done")
        code, pairs = compile_authoring_source(textwrap.dedent('''
            events.append("module")
            class Example(Base):
                events.append("class")
                def construct(self, value=events.append("default") or 1):
                    self.play(value)
            scene = Example()
            scene.play(7, method=9)
            after = 42
            result = scene
        '''))
        namespace = {"Base": Base, "events": events,
                     BARRIER_GLOBAL: barrier, MODULE_BARRIER_GLOBAL: barrier}
        task = asyncio.create_task(execute_authoring_module(code, namespace))
        await asyncio.sleep(0)
        self.assertEqual(events, ["module", "class", "default", (7, {"method": 9})])
        self.assertNotIn("after", namespace)
        release.set()
        await task
        self.assertEqual(namespace["after"], 42)
        self.assertIs(namespace["result"], namespace["scene"])
        portable = bind_portable_construct(namespace["scene"].construct, pairs)
        self.assertIsNotNone(portable)
        await portable()
        self.assertEqual(events, ["module", "class", "default", (7, {"method": 9}), "done", (1, {}), "done"])

    async def test_module_cancellation_unwinds_scope_without_later_source_or_replay(self):
        from _manim_source_execution import MODULE_BARRIER_GLOBAL, execute_authoring_module
        events = []
        class Base:
            def wait(self, value): events.append(value)
        async def barrier(method, /, *args, **kwargs):
            method(*args, **kwargs)
            await asyncio.Event().wait()
        code, _ = compile_authoring_source('''try:
    scene.wait(1)
    events.append("late")
finally:
    events.append("finally")
''')
        async def run():
            with authoring_source_scope():
                current_source_invocation().cleanup.callback(events.append, "cleanup")
                await execute_authoring_module(code, {"scene": Base(), "events": events, MODULE_BARRIER_GLOBAL: barrier})
        task = asyncio.create_task(run())
        await asyncio.sleep(0)
        task.cancel()
        with self.assertRaises(asyncio.CancelledError): await task
        self.assertEqual(events, [1, "finally", "cleanup"])
        self.assertIsNone(current_source_invocation())

    async def test_module_dispatch_does_not_await_arbitrary_return_values(self):
        from _manim_source_execution import MODULE_BARRIER_GLOBAL, execute_authoring_module
        events = []
        class Returned:
            def __await__(self):
                events.append("unexpected await")
                yield
        class Other:
            def play(self):
                events.append("called")
                return Returned()
        async def barrier(method, /, *args, **kwargs):
            return method(*args, **kwargs)
        source = 'other.play()\nevents.append("after")'
        code, _ = compile_authoring_source(source)
        await execute_authoring_module(code, {"other": Other(), "events": events, MODULE_BARRIER_GLOBAL: barrier})
        self.assertEqual(events, ["called", "after"])
        with patch("_manim_source_execution.ast.parse", side_effect=AssertionError("AST allocated")):
            code, pairs = compile_authoring_source(source, portable=False)
        self.assertFalse(code.co_flags & inspect.CO_COROUTINE)
        self.assertEqual(pairs, {})

    def test_module_compiler_leaves_deferred_calls_and_return_values_untouched(self):
        for source in [
            'def helper():\n    scene.play(1)\n',
            'class Other:\n    def helper(self):\n        scene.play(1)\n',
            'result = other.wait(1)',
        ]:
            with self.subTest(source=source):
                code, pairs = compile_authoring_source(source)
                self.assertFalse(code.co_flags & inspect.CO_COROUTINE)
                self.assertEqual(pairs, {})
