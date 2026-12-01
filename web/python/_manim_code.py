"""Manim-shaped Code authoring over Noon’s shared Rust code and text pipeline."""
from array import array
from collections.abc import Mapping
from numbers import Real
from operator import index as _index
from pathlib import Path

from _noon_errors import engine_call
import noon as _base
import _manim_compat as _compat
from _manim_semantic_handles import (
    _attach_shared_family, _attach_shared_handle, _fork_group_wrapper_references,
    _path_authoring_context,
)
from _manim_typst import NativeFontFace, Text

try:
    from _noon_host import noonCodeOptions as _new_code_options
    from _noon_host import noonCreateAuthoringCodeHandle as _create_code
    from _noon_host import noonCodeFromFamily as _code_from_family
    from _noon_host import noonCodeStylesList as _code_styles_list
    from _noon_host import noonCodeLanguagesList as _code_languages_list
except ImportError:
    _new_code_options = _create_code = _code_from_family = None
    _code_styles_list = _code_languages_list = None


def _integer(name, value):
    if isinstance(value, bool):
        raise TypeError(f"{name} must be an integer")
    try:
        return _index(value)
    except TypeError as error:
        raise TypeError(f"{name} must be an integer") from error


def _config(name, defaults, supplied, allowed):
    if supplied is not None and not isinstance(supplied, Mapping):
        raise TypeError(f"{name} must be a mapping")
    result = {**defaults, **({} if supplied is None else supplied)}
    unknown = set(result) - allowed
    if unknown:
        raise NotImplementedError(f"unsupported {name} option(s): " + ", ".join(sorted(unknown)))
    return result


def _handle_key(handle):
    return f"{int(handle.semanticSlot)}:{int(handle.semanticGeneration)}"


class Code(_compat.VGroup):
    """Retained, syntax-colored source lines with native tab and gutter layout.

    Indentation and empty lines are preserved. This display object does not
    format source code. Use ``get_languages_list`` and ``get_styles_list`` for
    the shared engine’s supported language and theme profiles.
    """

    default_paragraph_config = {
        "font": "Monospace", "font_size": 24, "line_spacing": 0.5,
        "disable_ligatures": True,
    }
    default_background_config = {
        "buff": 0.3, "fill_color": None, "stroke_color": _base.WHITE,
        "corner_radius": 0.2, "stroke_width": 1, "fill_opacity": 1,
        "stroke_opacity": 1,
    }

    def __init__(
        self, code_file=None, code_string=None, language=None,
        formatter_style="vim", tab_width=4, add_line_numbers=True,
        line_numbers_from=1, background="rectangle", background_config=None,
        paragraph_config=None, *, reserved_source=None, syntax_colors=None,
        token_colors=None, line_number_config=None, line_capacity=None,
    ):
        if _create_code is None or _new_code_options is None:
            raise RuntimeError("Code requires Noon’s shared Rust authoring runtime")
        if code_file is not None:
            # Filesystem access is a host-language input boundary. All source
            # normalization, lexing, theme selection and layout stay in Rust.
            path = Path(code_file)
            source = path.read_text(encoding="utf-8")
            source_path = str(path)
        elif code_string is not None:
            if not isinstance(code_string, str):
                raise TypeError("code_string must be a string")
            source, source_path = code_string, None
        else:
            raise ValueError("Code requires code_string or code_file")
        if reserved_source is not None and not isinstance(reserved_source, str):
            raise TypeError("reserved_source must be a string or None")
        if language is not None and not isinstance(language, str):
            raise TypeError("language must be a string or None")
        if not isinstance(formatter_style, str):
            raise NotImplementedError("Code uses native named themes; Python Pygments Style classes are unsupported")
        if not isinstance(add_line_numbers, bool):
            raise TypeError("add_line_numbers must be a bool")
        if not isinstance(background, str):
            raise TypeError("background must be a string")
        tab_width = _integer("tab_width", tab_width)
        line_numbers_from = _integer("line_numbers_from", line_numbers_from)
        paragraph = _config("paragraph_config", self.default_paragraph_config, paragraph_config,
                            {"font", "font_size", "line_spacing", "disable_ligatures", "color"})
        panel = _config("background_config", self.default_background_config, background_config,
                        {"buff", "corner_radius", "fill_color", "fill_opacity",
                         "stroke_color", "stroke_width", "stroke_opacity"})
        syntax = _config("syntax_colors", {}, syntax_colors,
                         {"foreground", "comment", "keyword", "number", "string", "operator"})
        if token_colors is not None and not isinstance(token_colors, Mapping):
            raise TypeError("token_colors must be a mapping")
        numbers = _config("line_number_config", {}, line_number_config,
                          {"font_size", "color", "min_digits"})
        number_size = numbers.get("font_size")
        if number_size is not None:
            if isinstance(number_size, bool) or not isinstance(number_size, Real):
                raise TypeError("line_number_config font_size must be a number")
            number_size = float(number_size)
        number_digits = _integer("line_number_config min_digits", numbers.get("min_digits", 1))
        number_color = numbers.get("color")
        font = paragraph["font"]
        font_face = font if isinstance(font, NativeFontFace) else None
        font_family = font_face.family if font_face is not None else font
        if not isinstance(font_family, str):
            raise TypeError("paragraph_config font must be a string or NativeFontFace")
        if not isinstance(paragraph["disable_ligatures"], bool):
            raise TypeError("disable_ligatures must be a bool")
        font_size, line_spacing = float(paragraph["font_size"]), float(paragraph["line_spacing"])
        stroke = _compat._as_color("stroke_color", panel["stroke_color"])
        fill = panel["fill_color"]
        if fill is not None:
            fill = _compat._as_color("fill_color", fill)
        context = _path_authoring_context()
        options = engine_call(_new_code_options, language, source_path, formatter_style,
                              tab_width, add_line_numbers, line_numbers_from, background)
        try:
            if reserved_source is not None:
                engine_call(options.setReservedSource, reserved_source)
            if line_capacity is not None:
                engine_call(options.setLineCapacity, _integer("line_capacity", line_capacity))
            engine_call(options.setParagraph, font_family, font_size, line_spacing,
                        paragraph["disable_ligatures"],
                        None if font_face is None else font_face._clone_for_text())
            if line_number_config is not None:
                engine_call(options.setLineNumberLayout, number_digits, number_size)
                if number_color is not None:
                    parsed = _compat._as_color("line_number_config color", number_color)
                    engine_call(options.setLineNumberColor, parsed.red, parsed.green, parsed.blue, parsed.alpha)
            for key, value in syntax.items():
                parsed = _compat._as_color("syntax_colors", value)
                engine_call(options.setSyntaxColor, key, parsed.red, parsed.green, parsed.blue, parsed.alpha)
            for key, value in ({} if token_colors is None else token_colors).items():
                if not isinstance(key, str):
                    raise TypeError("token_colors selectors must be strings")
                parsed = _compat._as_color("token_colors", value)
                engine_call(options.setTokenColor, key, parsed.red, parsed.green, parsed.blue, parsed.alpha)
            engine_call(options.setBackgroundGeometry, float(panel["buff"]), float(panel["corner_radius"]))
            engine_call(options.setBackgroundOpacity, float(panel["fill_opacity"]))
            if fill is not None:
                engine_call(options.setBackgroundFill, fill.red, fill.green, fill.blue, fill.alpha)
            engine_call(options.setBackgroundStroke, stroke.red, stroke.green, stroke.blue, stroke.alpha,
                        float(panel["stroke_width"]) * 0.01, float(panel["stroke_opacity"]))
        except BaseException:
            options.free()
            raise
        # The WASM constructor consumes options even on a rejected admission.
        # Do not free its moved wrapper a second time.
        handle = engine_call(_create_code, source, options, context)
        self._code_font = font_family
        self._code_font_face = font_face
        self._code_font_size = font_size
        self._code_number_size = font_size if number_size is None else number_size
        self._code_line_spacing = line_spacing
        self._initialize_code(handle, context)

    def _initialize_code(self, handle, context):
        self._code_handle = handle
        _attach_shared_family(self, engine_call(handle.family), context)
        known = self._semantic_member_wrappers
        self.background = known[_handle_key(engine_call(handle.background))]
        self.highlights = known[_handle_key(engine_call(handle.highlights))]
        self.code_lines = known[_handle_key(engine_call(handle.codeLines))]
        numbers = engine_call(handle.lineNumbers)
        if numbers is not None:
            self.line_numbers = known[_handle_key(numbers)]
            self._text_wrappers(self.line_numbers, engine_call(handle.lineNumberSources), context,
                                default_size=self._code_number_size)
        else:
            self.__dict__.pop("line_numbers", None)
        self._text_wrappers(self.code_lines, engine_call(handle.lineSources), context)

    def _text_wrappers(self, family, sources, context, *, default_size=None):
        # Observe Rust source rows once. Python only gives the returned handles
        # their public Text wrapper class; it neither calculates rows nor places
        # glyphs. Existing wrappers survive copy rehydration and preserve aliases.
        members, sources = family.submobjects, list(sources)
        if len(members) != len(sources):
            raise RuntimeError("Code line handles and source observations disagree")
        for member, source in zip(members, sources):
            wrapper = member if isinstance(member, Text) else object.__new__(Text)
            self._initialize_row(wrapper, member._semantic_handle, source, context, default_size)
            family._semantic_member_wrappers[_handle_key(member._semantic_handle)] = wrapper

    def _rehydrate_semantic_family_handle(self):
        if _code_from_family is None:
            raise RuntimeError("Code requires Noon’s shared Rust authoring runtime")
        self._initialize_code(engine_call(_code_from_family, self._semantic_family_handle),
                              getattr(self, "_canonical_live_target_context", None))

    @property
    def code_string(self):
        """The current normalized source as observed from retained Rust rows."""
        return "\n".join(str(source) for source in engine_call(self._code_handle.lineSources))

    def replace_line(self, index, source):
        """Replace one allocated row and return the previous and current Text.

        The new row must fit the measured layout. The previous row's other
        memberships survive, so it can still participate in an exit animation.
        """
        from _noon_host import noonReplaceCodeLine

        index = _integer("index", index)
        if not isinstance(source, str):
            raise TypeError("source must be a string")
        context = _path_authoring_context(self)
        replacement = engine_call(noonReplaceCodeLine, self._code_handle, index, source, context,
                                  operation="Code.replace_line")
        try:
            previous_handle = engine_call(replacement.previous)
            current_handle = engine_call(replacement.current)
        finally:
            replacement.free()
        _fork_group_wrapper_references(self.code_lines)
        previous = self._remove_row_wrapper(previous_handle, context)
        current = self._row_wrapper(current_handle, context)
        self.code_lines._semantic_member_wrappers[_handle_key(current_handle)] = current
        scene = getattr(previous, "_scene", None) or getattr(self, "_scene", None)
        if scene is not None:
            from _manim_scene import _associate_published_wrappers
            _associate_published_wrappers(scene, (previous, current), operation="Code.replace_line")
        return previous, current

    def splice_lines(self, start, stop, replacement):
        """Replace a zero-based half-open range and return (removed, inserted) Text tuples.

        An empty range inserts. An empty replacement deletes. Surviving rows
        keep their handles and move to their new slots within the reserved panel.
        """
        from _noon_host import array_value, noonSpliceCodeLines

        start, stop = _integer("start", start), _integer("stop", stop)
        if isinstance(replacement, str):
            raise TypeError("replacement must be a sequence of row strings")
        rows = list(replacement)
        if any(not isinstance(row, str) for row in rows):
            raise TypeError("replacement must be a sequence of row strings")
        context = _path_authoring_context(self)
        numbers = getattr(self, "line_numbers", None)
        change = len(rows) - (stop - start)
        old_numbers = numbers.submobjects if numbers is not None and change else None
        edited = engine_call(noonSpliceCodeLines, self._code_handle, start, stop, array_value(rows),
                             context, operation="Code.splice_lines")
        try:
            removed_handles = list(engine_call(edited.removed))
            inserted_handles = list(engine_call(edited.inserted))
        finally:
            edited.free()

        if removed_handles or inserted_handles:
            _fork_group_wrapper_references(self.code_lines)
        removed = tuple(self._remove_row_wrapper(handle, context) for handle in removed_handles)
        inserted = tuple(self._row_wrapper(handle, context) for handle in inserted_handles)
        known = self.code_lines._semantic_member_wrappers
        for row in inserted:
            known[_handle_key(row._semantic_handle)] = row

        changed_numbers = []
        if old_numbers is not None:
            _fork_group_wrapper_references(numbers)
            known_numbers = numbers._semantic_member_wrappers
            if change < 0:
                changed_numbers = old_numbers[change:]
                for row in changed_numbers:
                    known_numbers.pop(_handle_key(row._semantic_handle))
            else:
                family_handle = numbers._semantic_family_handle
                for index in range(len(old_numbers), len(old_numbers) + change):
                    handle = engine_call(family_handle.memberMobject, index)
                    row = self._row_wrapper(handle, context, default_size=self._code_number_size)
                    known_numbers[_handle_key(handle)] = row
                    changed_numbers.append(row)
        scene = next((row._scene for row in removed if row._scene is not None),
                     self.background.submobjects[0]._scene)
        if scene is not None:
            from _manim_scene import _associate_published_wrappers
            _associate_published_wrappers(scene, (*removed, *inserted, *changed_numbers),
                                          operation="Code.splice_lines")
        return removed, inserted

    def _remove_row_wrapper(self, handle, context):
        row = self.code_lines._semantic_member_wrappers.pop(_handle_key(handle), None)
        if row is None:
            return self._row_wrapper(handle, context)
        row._source = str(engine_call(handle.textSource))
        return row

    def _row_wrapper(self, handle, context, *, default_size=None):
        row = object.__new__(Text)
        self._initialize_row(row, handle, engine_call(handle.textSource), context, default_size)
        return row

    def _initialize_row(self, wrapper, handle, source, context, default_size=None):
        font_size = getattr(wrapper, "_font_size", self._code_font_size if default_size is None else default_size)
        wrapper._initialize_text(str(source), font_size, handle, _base.WHITE, 1.0,
                                 presentation_applied=True)
        wrapper._font = getattr(wrapper, "_font", self._code_font)
        wrapper._font_face = getattr(wrapper, "_font_face", self._code_font_face)
        wrapper._line_spacing = getattr(wrapper, "_line_spacing", self._code_line_spacing)
        if context is not None:
            wrapper._canonical_live_target_context = context

    def get_highlighted_lines(
        self, start, stop=None, *, include_line_numbers=False,
        padding=None, color=None, fill_opacity=None,
    ):
        """Create a detached rectangle for a zero-based half-open row range.

        Omit stop to select one row. Blank lines keep their allocated height.
        The rectangle inherits the current Code pose and can be animated.
        """
        return self._line_region(start, stop, include_line_numbers, padding,
                                 color, fill_opacity, attached=False)

    def highlight_lines(
        self, start, stop=None, *, include_line_numbers=False,
        padding=None, color=None, fill_opacity=None,
    ):
        """Attach a row highlight below the text so it follows the Code object."""
        return self._line_region(start, stop, include_line_numbers, padding,
                                 color, fill_opacity, attached=True)

    def _line_region(self, start, stop, include_line_numbers, padding, color, fill_opacity, *, attached):
        from _noon_host import array_value, noonCodeHighlightOptions, noonCreateCodeLineRegion

        start = _integer("start", start)
        stop = None if stop is None else _integer("stop", stop)
        if not isinstance(include_line_numbers, bool):
            raise TypeError("include_line_numbers must be a bool")
        for name, value in (("padding", padding), ("fill_opacity", fill_opacity)):
            if value is not None and (isinstance(value, bool) or not isinstance(value, Real)):
                raise TypeError(f"{name} must be a number")
        padding = None if padding is None else float(padding)
        fill_opacity = None if fill_opacity is None else float(fill_opacity)
        rgba = None
        if color is not None:
            color = _compat._as_color("color", color)
            rgba = array_value(memoryview(array("d", (color.red, color.green, color.blue, color.alpha))))
        context = _path_authoring_context(self)
        options = engine_call(noonCodeHighlightOptions, include_line_numbers, padding, fill_opacity, rgba)
        try:
            handle = engine_call(noonCreateCodeLineRegion, self._code_handle, start, stop, options, attached, context)
        finally:
            free = getattr(options, "free", None)
            if free is not None:
                free()
        rectangle = object.__new__(_compat.Rectangle)
        _attach_shared_handle(rectangle, handle)
        if context is not None:
            rectangle._canonical_live_target_context = context
        if attached:
            self.highlights._semantic_member_wrappers[_handle_key(handle)] = rectangle
        return rectangle

    @staticmethod
    def get_styles_list():
        if _code_styles_list is None:
            raise RuntimeError("Code requires Noon’s shared Rust authoring runtime")
        return [str(name) for name in engine_call(_code_styles_list)]

    @staticmethod
    def get_languages_list():
        if _code_languages_list is None:
            raise RuntimeError("Code requires Noon’s shared Rust authoring runtime")
        return [str(name) for name in engine_call(_code_languages_list)]

    @staticmethod
    def get_pygments_style(style):
        raise NotImplementedError("Code uses native named themes and does not construct Python Pygments Style classes")
