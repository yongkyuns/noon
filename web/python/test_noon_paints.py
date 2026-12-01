"""Language boundary routing; shared Rust/native/browser tests own paint semantics."""
import copy
import sys
import types
import unittest
from unittest.mock import Mock, patch

import noon
# Keep type identities stable when patch.dict restores each fake JS host.
import _noon_paints
import _manim_semantic_handles as handles
import _manim_updaters as updaters


class PaintFacadeTests(unittest.TestCase):
    def test_flow_uses_one_rust_value_for_constructor_target_and_live_edits(self):
        definition = object()
        js = types.ModuleType("js")
        js.noonStrokeFlow = Mock(return_value=definition)
        handle, context = Mock(), Mock()
        value = object.__new__(noon.Mobject)
        with patch.dict(sys.modules, {"js": js}), \
             patch.object(handles, "_handle_for", return_value=handle), \
             patch.object(handles, "_is_shared_family", return_value=False), \
             patch.object(handles, "_path_authoring_context", return_value=None):
            flow = noon.StrokeFlow(0.25, 0.35, phase=-8.23)
            js.noonStrokeFlow.assert_called_once_with(0.25, 0.35, -8.23)
            self.assertIs(copy.copy(flow), flow)
            self.assertIs(copy.deepcopy(flow), flow)
            self.assertIs(value.set_stroke_flow(flow), value)
            handle.setStrokeFlow.assert_called_once_with(definition)
            self.assertIs(value.set_stroke_flow(None), value)
            handle.clearStrokeFlow.assert_called_once_with()
            dots = noon.StrokeFlow.dots(0.6, phase=12.5)
            self.assertEqual(js.noonStrokeFlow.call_args.args, (None, 0.6, 12.5))
            with patch.object(handles, "_path_authoring_context", return_value=context):
                value.set_stroke_flow(dots)
                context.setStrokeFlow.assert_called_once_with(handle, definition)
                value.set_stroke_flow(None)
                context.clearStrokeFlow.assert_called_once_with(handle)
            candidate = Mock()
            handles._apply_shared_constructor_options(candidate, {"stroke_flow": flow})
            candidate.setStrokeFlow.assert_called_once_with(definition)
            for factory in (lambda: noon.StrokeFlow(True, 0.1),
                            lambda: noon.StrokeFlow.dots("0.5"),
                            lambda: noon.StrokeFlow.dots(0.5, phase=True),
                            lambda: value.set_stroke_flow({"dash": 0.5})):
                with self.assertRaises(TypeError):
                    factory()
            with patch.object(handles, "_is_shared_family", return_value=True), \
                 self.assertRaises(NotImplementedError):
                value.set_stroke_flow(flow)
            token = updaters._ACTIVE_CANONICAL_CONTEXT.set(object())
            try:
                with self.assertRaises(NotImplementedError):
                    value.set_stroke_flow(flow)
            finally:
                updaters._ACTIVE_CANONICAL_CONTEXT.reset(token)

    def test_hatching_uses_shared_values_and_detached_and_scene_owned_fills(self):
        definition = object()
        js = types.ModuleType("js")
        js.noonHatchPaint = Mock(return_value=definition)
        ffi = types.ModuleType("pyodide.ffi")
        ffi.to_js = tuple
        handle, context = Mock(), Mock()
        value = object.__new__(noon.Mobject)
        with patch.dict(sys.modules, {"js": js, "pyodide.ffi": ffi}), \
             patch.object(handles, "_handle_for", return_value=handle), \
             patch.object(handles, "_is_shared_family", return_value=False), \
             patch.object(handles, "_path_authoring_context", return_value=None):
            paint = noon.HatchPaint(noon.Color(1, 0, 0, 0.5), spacing=0.4,
                                    width=0.08, angle=0.7, phase=(-0.173, 3.231), cross=True)
            js.noonHatchPaint.assert_called_once_with(
                0.4, 0.08, 0.7, (-0.173, 3.231), True,
                (1, 0, 0, 0.5, 0, 0, 0, 0),
            )
            self.assertIs(copy.copy(paint), paint)
            self.assertIs(copy.deepcopy(paint), paint)
            self.assertIs(value.set_fill(paint), value)
            handle.setFillHatch.assert_called_once_with(definition, None)
            with patch.object(handles, "_path_authoring_context", return_value=context):
                value.set_fill(paint, opacity=0.25)
                context.setFillHatch.assert_called_once_with(handle, definition, 0.25)
            updaters._canonical_vmobject_set_fill(value, paint, 0.5)
            self.assertEqual(handle.setFillHatch.call_args.args, (definition, 0.5))
            for options in ({"spacing": True}, {"width": False}, {"angle": True},
                            {"phase": (0, True)}, {"phase": "01"}, {"cross": 1}):
                with self.subTest(options=options), self.assertRaises(TypeError):
                    noon.HatchPaint(noon.Color(1, 0, 0), **options)
            token = updaters._ACTIVE_CANONICAL_CONTEXT.set(object())
            try:
                with self.assertRaises(NotImplementedError):
                    value.set_fill(paint)
            finally:
                updaters._ACTIVE_CANONICAL_CONTEXT.reset(token)

    def test_seeded_noise_routes_only_coercion_and_the_ordinary_fill_operation(self):
        definition = object()
        js = types.ModuleType("js")
        js.noonNoisePaint = Mock(return_value=definition)
        ffi = types.ModuleType("pyodide.ffi")
        ffi.to_js = tuple
        handle, context = Mock(), Mock()
        value = object.__new__(noon.Mobject)
        with patch.dict(sys.modules, {"js": js, "pyodide.ffi": ffi}), \
             patch.object(handles, "_handle_for", return_value=handle), \
             patch.object(handles, "_is_shared_family", return_value=False), \
             patch.object(handles, "_path_authoring_context", return_value=None):
            paint = noon.NoisePaint(noon.Color(1, 0, 0, 0.5), noon.Color(0, 0, 1),
                                    seed=4294967295, phase=(-0.173, 0.231))
            js.noonNoisePaint.assert_called_once_with(4294967295.0, (8.0, 8.0), (-0.173, 0.231),
                                                      (1, 0, 0, 0.5, 0, 0, 1, 1))
            self.assertIs(copy.copy(paint), paint)
            self.assertIs(copy.deepcopy(paint), paint)
            value.set_fill(paint)
            handle.setFillNoise.assert_called_once_with(definition, None)
            with patch.object(handles, "_path_authoring_context", return_value=context):
                value.set_fill(paint, opacity=0.25)
                context.setFillNoise.assert_called_once_with(handle, definition, 0.25)
            updaters._canonical_vmobject_set_fill(value, paint, 0.5)
            self.assertEqual(handle.setFillNoise.call_args.args, (definition, 0.5))
            with self.assertRaises(TypeError):
                noon.NoisePaint(noon.Color(1, 0, 0), noon.Color(0, 0, 1), seed=True)

    def test_radial_value_uses_the_shared_detached_and_scene_owned_fill_operation(self):
        definition = object()
        js = types.ModuleType("js")
        js.noonRadialGradient = Mock(return_value=definition)
        ffi = types.ModuleType("pyodide.ffi")
        ffi.to_js = tuple
        handle, context = Mock(), Mock()
        value = object.__new__(noon.Mobject)
        with patch.dict(sys.modules, {"js": js, "pyodide.ffi": ffi}), \
             patch.object(handles, "_handle_for", return_value=handle), \
             patch.object(handles, "_is_shared_family", return_value=False), \
             patch.object(handles, "_path_authoring_context", return_value=None):
            paint = noon.RadialGradient([(0, noon.Color(1, 0, 0)), (1, noon.Color(0, 0, 1))],
                                        center=(0.25, 0.75), radii=(0.5, 0.25))
            js.noonRadialGradient.assert_called_once_with((0.25, 0.75), (0.5, 0.25),
                                                        (0.0, 1, 0, 0, 1, 1.0, 0, 0, 1, 1))
            self.assertIs(copy.copy(paint), paint)
            self.assertIs(copy.deepcopy(paint), paint)
            self.assertIs(value.set_fill(paint), value)
            handle.setFillRadialGradient.assert_called_once_with(definition, None)
            with patch.object(handles, "_path_authoring_context", return_value=context):
                value.set_fill(paint, opacity=0.25)
                context.setFillRadialGradient.assert_called_once_with(handle, definition, 0.25)
            updaters._canonical_vmobject_set_fill(value, paint, 0.5)
            self.assertEqual(handle.setFillRadialGradient.call_args.args, (definition, 0.5))
            with self.assertRaises(TypeError):
                noon.RadialGradient([(0, noon.Color(1, 0, 0))], radii=(True, 0.5))

    def test_immutable_value_and_detached_and_scene_owned_fill_routing(self):
        definition = object()
        make = Mock(return_value=definition)
        js = types.ModuleType("js")
        js.noonLinearGradient = make
        ffi = types.ModuleType("pyodide.ffi")
        ffi.to_js = tuple
        handle, context = Mock(), Mock()
        value = object.__new__(noon.Mobject)
        with patch.dict(sys.modules, {"js": js, "pyodide.ffi": ffi}), \
             patch.object(handles, "_handle_for", return_value=handle), \
             patch.object(handles, "_is_shared_family", return_value=False), \
             patch.object(handles, "_path_authoring_context", return_value=None):
            paint = noon.LinearGradient([(0, noon.Color(1, 0, 0)), (1, noon.Color(0, 0, 1))])
            make.assert_called_once_with((0.0, 0.5), (1.0, 0.5), (0.0, 1, 0, 0, 1, 1.0, 0, 0, 1, 1))
            self.assertIs(copy.copy(paint), paint)
            self.assertIs(copy.deepcopy(paint), paint)
            self.assertIs(value.set_fill(paint), value)
            handle.setFillGradient.assert_called_once_with(definition, None)
            with patch.object(handles, "_path_authoring_context", return_value=context):
                self.assertIs(value.set_fill(paint, opacity=0.25), value)
                context.setFillGradient.assert_called_once_with(handle, definition, 0.25)
            # VMobject uses the same operation, including detached animate targets.
            updaters._canonical_vmobject_set_fill(value, paint, 0.5)
            self.assertEqual(handle.setFillGradient.call_args.args, (definition, 0.5))
            token = updaters._ACTIVE_CANONICAL_CONTEXT.set(object())
            try:
                with self.assertRaises(NotImplementedError):
                    value.set_fill(paint)
            finally:
                updaters._ACTIVE_CANONICAL_CONTEXT.reset(token)
            with self.assertRaises(TypeError):
                value.set_fill(paint, opacity=True)
            with self.assertRaises(TypeError):
                noon.LinearGradient([(True, noon.Color(1, 0, 0)), (1, noon.Color(0, 0, 1))])

    def test_image_values_share_pixels_and_route_detached_scene_owned_and_uv_only_edits(self):
        candidate = Mock()
        candidate.copy.return_value = cloned = Mock()
        factory = Mock()
        factory.rgba8.return_value = candidate
        mapping_definition = object()
        js = types.ModuleType("js")
        js.noonImageMapping = Mock(return_value=mapping_definition)
        js.noonImagePaintOptions = factory
        ffi = types.ModuleType("pyodide.ffi")
        ffi.to_js = tuple
        handle, context = Mock(), Mock()
        value = object.__new__(noon.Mobject)
        with patch.dict(sys.modules, {"js": js, "pyodide.ffi": ffi}), \
             patch.object(handles, "_handle_for", return_value=handle), \
             patch.object(handles, "_is_shared_family", return_value=False), \
             patch.object(handles, "_path_authoring_context", return_value=None):
            mapping = noon.ImageMapping(translation=(0.173, -0.231), scale=(-0.7, 1.2))
            paint = noon.ImagePaint([[[17, 73, 191, 128]]], mapping=mapping, sampling="linear")
            factory.rgba8.assert_called_once_with(1, 1, (17, 73, 191, 128))
            candidate.setSampling.assert_called_once_with("bilinear")
            candidate.setMapping.assert_called_once_with(mapping_definition)
            self.assertIs(copy.deepcopy(paint), paint)
            self.assertIs(copy.copy(mapping), mapping)
            changed = paint.with_mapping(mapping)
            self.assertIs(changed._definition, cloned)
            cloned.setMapping.assert_called_once_with(mapping_definition)
            value.set_fill(paint, opacity=0.25)
            handle.setFillImage.assert_called_once_with(candidate, 0.25)
            value.set_fill_image_mapping(mapping, opacity=0.75)
            handle.setFillImageMapping.assert_called_once_with(mapping_definition, 0.75)
            with patch.object(handles, "_path_authoring_context", return_value=context):
                value.set_fill(paint)
                context.setFillImage.assert_called_once_with(handle, candidate, None)
                value.set_fill_image_mapping(mapping)
                context.setFillImageMapping.assert_called_once_with(handle, mapping_definition, None)
            updaters._canonical_vmobject_set_fill(value, paint, 0.5)
            self.assertEqual(handle.setFillImage.call_args.args, (candidate, 0.5))
            self.assertEqual(factory.rgba8.call_count, 1, "mapping edits must not transfer pixel bytes")
            with self.assertRaises(TypeError):
                value.set_fill_image_mapping(object())
            with self.assertRaises(TypeError):
                value.set_fill_image_mapping(mapping, opacity=True)


    def test_image_bitmap_sampling_default_stays_with_the_shared_rust_value(self):
        candidate, handle = Mock(), Mock()
        factory = Mock()
        factory.fromImage.return_value = candidate
        js = types.ModuleType("js")
        js.noonImagePaintOptions = factory
        bitmap = object.__new__(noon.ImageMobject)
        with patch.dict(sys.modules, {"js": js}), \
             patch.object(handles, "_handle_for", return_value=handle):
            paint = noon.ImagePaint(bitmap)
            self.assertIs(paint._definition, candidate)
            factory.fromImage.assert_called_once_with(handle)
            candidate.setSampling.assert_not_called()
            noon.ImagePaint(bitmap, sampling="nearest")
            candidate.setSampling.assert_called_once_with("nearest")
            factory.rgba8.assert_not_called()
