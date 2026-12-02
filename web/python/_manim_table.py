"""Thin Table facades over Noon’s retained Rust table families."""
from operator import index as _index
from math import isfinite as _isfinite

from _noon_errors import engine_call
import noon as _base
import _manim_compat as _compat
from _manim_semantic_handles import (
    _attach_shared_family,
    _attach_shared_handle,
    _family_wrapper_key,
    _handle_for,
    _path_authoring_context,
    _is_missing_handle,
    _shared_handle_key as _handle_key,
)

try:
    from _noon_host import noonIsAuthoringFamilyHandle as _is_family_handle
except ImportError:
    _is_family_handle = None

try:
    from _noon_host import noonCreateAuthoringTableHandle as _create_table
    from _noon_host import noonCreateAuthoringMathTableHandle as _create_math_table
    from _noon_host import noonCreateAuthoringIntegerTableHandle as _create_integer_table
    from _noon_host import noonCreateAuthoringDecimalTableHandle as _create_decimal_table
    from _noon_host import noonCreateAuthoringMobjectTableHandle as _create_mobject_table
    from _noon_host import noonCreateAuthoringTableWithLabelsHandle as _create_table_with_labels
    from _noon_host import noonHighlightTableCell as _highlight_table
    from _noon_host import noonGetHighlightedTableCell as _get_highlighted_table
    from _noon_host import noonTableFromFamily as _table_from_family
    from _noon_host import noonTableCell as _table_cell
except ImportError:
    _table_from_family = None
    _create_table = _create_math_table = _create_integer_table = None
    _create_decimal_table = _create_mobject_table = _create_table_with_labels = None
    _highlight_table = _get_highlighted_table = _table_cell = None


_OPTION_NAMES = {
    "v_buff", "h_buff", "include_outer_lines", "include_inner_lines",
    "line_config", "arrange_in_grid_config",
}
_LINE_CONFIG_NAMES = {
    "color", "stroke_color", "stroke_width", "stroke_opacity", "joint_type", "cap_style"
}
_DECIMAL_CONFIG_NAMES = {
    "num_decimal_places", "include_sign", "group_with_commas", "show_ellipsis", "unit"
}
_UNSET = object()


def _options(kwargs):
    unknown = set(kwargs) - _OPTION_NAMES
    if unknown:
        raise NotImplementedError("unsupported Table option(s): " + ", ".join(sorted(unknown)))
    line_config = kwargs.get("line_config", {})
    if not isinstance(line_config, dict):
        raise TypeError("line_config must be a dict")
    unknown_line_config = set(line_config) - _LINE_CONFIG_NAMES
    if unknown_line_config:
        raise NotImplementedError(
            "unsupported Table line_config option(s): "
            + ", ".join(sorted(unknown_line_config))
        )
    line_color = line_config.get("stroke_color", line_config.get("color", _base.WHITE))
    line_color = _compat._as_color("line_config color", line_color)
    # Match the renderer's shared Manim Cairo width conversion (default 4 -> .04).
    line_width = _compat._manim_stroke_width(line_config.get("stroke_width", 4.0))
    line_opacity = _compat._opacity(
        "line_config.stroke_opacity", line_config.get("stroke_opacity", 1.0)
    )
    line_join = _table_style_enum(
        "line_config.joint_type", line_config.get("joint_type", "auto"),
        {"auto", "round", "miter", "bevel"}, "miter",
    )
    line_cap = _table_style_enum(
        "line_config.cap_style", line_config.get("cap_style", "auto"),
        {"auto", "round", "butt", "square"}, "butt",
    )
    grid_config = kwargs.get("arrange_in_grid_config", {})
    if not isinstance(grid_config, dict):
        raise TypeError("arrange_in_grid_config must be a dict")
    unknown_grid_config = set(grid_config) - {"cell_alignment"}
    if unknown_grid_config:
        raise NotImplementedError(
            "unsupported Table arrange_in_grid_config option(s): "
            + ", ".join(sorted(unknown_grid_config))
        )
    alignment = grid_config.get("cell_alignment", _base.ORIGIN)
    if isinstance(alignment, (str, bytes, dict)):
        raise TypeError("arrange_in_grid_config.cell_alignment must be a 2D or 3D vector")
    try:
        alignment = tuple(float(value) for value in alignment)
    except (TypeError, ValueError) as error:
        raise TypeError("arrange_in_grid_config.cell_alignment must be a 2D or 3D vector") from error
    if len(alignment) not in (2, 3):
        raise ValueError("arrange_in_grid_config.cell_alignment must have 2 or 3 coordinates")
    if not all(_isfinite(value) for value in alignment):
        raise ValueError("arrange_in_grid_config.cell_alignment coordinates must be finite")
    return (
        kwargs.get("v_buff", .8),
        kwargs.get("h_buff", 1.3),
        kwargs.get("include_outer_lines", False),
        kwargs.get("include_inner_lines", True),
        line_color.red,
        line_color.green,
        line_color.blue,
        line_color.alpha,
        line_width,
        line_opacity,
        line_join,
        line_cap,
        alignment[0],
        alignment[1],
    )


def _table_style_enum(name, value, allowed, auto_value):
    if value is None:
        value = "auto"
    elif hasattr(value, "value") and isinstance(value.value, str):
        value = value.value
    elif hasattr(value, "name") and isinstance(value.name, str):
        value = value.name
    if not isinstance(value, str):
        raise TypeError(f"{name} must be a string or Manim enum")
    value = value.rsplit(".", 1)[-1].lower()
    if value not in allowed:
        raise ValueError(f"{name} must be one of {', '.join(sorted(allowed))}")
    return auto_value if value == "auto" else value


def _decimal_format(config):
    if config is _UNSET:
        config = {"num_decimal_places": 1}
    elif not isinstance(config, dict):
        raise TypeError("element_to_mobject_config must be a dict")
    unknown = set(config) - _DECIMAL_CONFIG_NAMES
    if unknown:
        raise NotImplementedError(
            "unsupported DecimalTable element option(s): " + ", ".join(sorted(unknown))
        )
    places = config.get("num_decimal_places", 2)
    if isinstance(places, bool):
        raise TypeError("num_decimal_places must be an integer")
    try:
        places = _index(places)
    except TypeError as error:
        raise TypeError("num_decimal_places must be an integer") from error
    if not 0 <= places <= 12:
        raise ValueError("num_decimal_places must be between 0 and 12")
    unit = config.get("unit")
    if unit is not None and not isinstance(unit, str):
        raise TypeError("DecimalTable unit must be a string or None")
    return (
        places,
        bool(config.get("include_sign", False)),
        bool(config.get("group_with_commas", True)),
        bool(config.get("show_ellipsis", False)),
        unit,
    )


def _use_custom_element_converter(owner, rows, kwargs, config=_UNSET, *, require_converter=False):
    converter = kwargs.pop("element_to_mobject", _UNSET)
    if config is _UNSET:
        config = kwargs.pop("element_to_mobject_config", _UNSET)
    if converter is _UNSET:
        if require_converter and config is not _UNSET:
            if not isinstance(config, dict):
                raise TypeError("element_to_mobject_config must be a dict")
            if config:
                raise NotImplementedError(
                    f"{type(owner).__name__} element_to_mobject_config requires an explicit shared-Mobject converter"
                )
        return False
    if not callable(converter):
        raise TypeError(f"{type(owner).__name__} element_to_mobject must be callable")
    if config is _UNSET:
        config = {}
    if not isinstance(config, dict):
        raise TypeError("element_to_mobject_config must be a dict")
    MobjectTable.__init__(
        owner,
        rows,
        element_to_mobject=converter,
        element_to_mobject_config=config,
        **kwargs,
    )
    return True


def _rows(values, convert):
    return [[convert(value) for value in row] for row in values]


def _label_handle(value, kind="Table"):
    if not isinstance(value, _base.Mobject):
        raise TypeError(f"{kind} labels must be shared Mobjects")
    family = getattr(value, "_semantic_family_handle", None)
    if family is not None:
        return family
    handle = _handle_for(value)
    if handle is None:
        raise TypeError(f"{kind} labels require current shared semantic identities")
    return handle


def _cell_position(handle, pos):
    # Rust snapshots each axis before Python evaluates that sequence operand.
    # range applies CPython's integer/index protocol; it owns no table members.
    rows = engine_call(handle.cellRows)
    row = range(int(engine_call(rows.length)))[pos[0] - 1]
    columns = engine_call(rows.selectRow, str(row))
    column = range(int(engine_call(columns.length)))[pos[1] - 1]
    return columns, str(column)


class Table(_compat.VGroup):
    """A normal retained family: entries, lines and highlights remain Rust handles."""
    def __init__(self, table, **kwargs):
        """Lay out a rectangular grid of entries. Use row_labels and col_labels to label the
        axes of the table.
        """
        if _use_custom_element_converter(self, table, kwargs, require_converter=True):
            return
        row_label_mobjects = kwargs.pop("row_labels", None)
        column_label_mobjects = kwargs.pop("col_labels", None)
        top_left_entry = kwargs.pop("top_left_entry", None)
        if row_label_mobjects is not None:
            row_label_mobjects = list(row_label_mobjects)
        if column_label_mobjects is not None:
            column_label_mobjects = list(column_label_mobjects)
        if _create_table is None:
            raise RuntimeError("Table requires Noon’s shared Rust authoring runtime")
        context = _path_authoring_context()
        if row_label_mobjects is not None or column_label_mobjects is not None or top_left_entry is not None:
            if _create_table_with_labels is None:
                raise RuntimeError("Table labels require Noon’s shared Rust authoring runtime")
            handle = engine_call(
                _create_table_with_labels,
                _rows(table, str),
                None if row_label_mobjects is None else [_label_handle(value) for value in row_label_mobjects],
                None if column_label_mobjects is None else [_label_handle(value) for value in column_label_mobjects],
                [_label_handle(top_left_entry)] if top_left_entry is not None else [],
                *_options(kwargs),
                context,
            )
        else:
            handle = engine_call(_create_table, _rows(table, str), *_options(kwargs), context)
        self._initialize_table(handle, context)
        self.row_labels = row_label_mobjects or None
        self.col_labels = column_label_mobjects or None
        self.top_left_entry = top_left_entry
        self._remember_query_wrappers([*(row_label_mobjects or []), *(column_label_mobjects or []), top_left_entry])
        self._reuse_query_wrappers(self)

    @staticmethod
    def _label_handle(value):
        return _label_handle(value, "Table")

    def _initialize_table(self, handle, context):
        self._table_handle = handle
        self._table_query_wrappers = {}
        self._horizontal_lines_cache = None
        self._vertical_lines_cache = None
        if not hasattr(self, "row_labels"):
            self.row_labels = None
        if not hasattr(self, "col_labels"):
            self.col_labels = None
        if not hasattr(self, "top_left_entry"):
            self.top_left_entry = None
        _attach_shared_family(self, engine_call(handle.family), context)
        self._remember_query_wrappers(self._semantic_member_wrappers.values())
        self._remember_query_wrappers([*(self.row_labels or []), *(self.col_labels or []), self.top_left_entry])

    def _rehydrate_semantic_family_handle(self):
        if _table_from_family is None:
            raise RuntimeError("Table requires Noon’s shared Rust authoring runtime")
        self._initialize_table(
            engine_call(_table_from_family, self._semantic_family_handle),
            getattr(self, "_canonical_live_target_context", None),
        )

    def _remember_query_wrappers(self, values):
        # This registry preserves language wrapper identity; Rust supplies every
        # membership, order, position and layout observation.
        stack = list(values)
        seen = set()
        while stack:
            value = stack.pop()
            if not isinstance(value, _base.Mobject) or id(value) in seen:
                continue
            seen.add(id(value))
            self._table_query_wrappers[_family_wrapper_key(value)] = value
            stack.extend(getattr(value, "_semantic_member_wrappers", {}).values())

    def _reuse_query_wrappers(self, root):
        # Reconcile only host identities. Every member and its order still comes
        # from the Rust family handle, including the unpainted query views.
        stack = [root]
        seen = set()
        while stack:
            wrapper = stack.pop()
            if id(wrapper) in seen:
                continue
            seen.add(id(wrapper))
            members = getattr(wrapper, "_semantic_member_wrappers", {})
            for key, member in list(members.items()):
                known = self._table_query_wrappers.get(key)
                if known is not None:
                    members[key] = known
                else:
                    self._table_query_wrappers[key] = member
                stack.append(members[key])

    def _query_entry_wrapper(self, handle, peers=None):
        key = _handle_key(handle)
        wrapper = self._table_query_wrappers.get(key)
        if wrapper is None and peers is not None:
            wrapper = peers.get(key)
            if wrapper is not None:
                self._table_query_wrappers[key] = wrapper
        if wrapper is not None:
            return wrapper
        context = getattr(self, "_canonical_live_target_context", None)
        if engine_call(_is_family_handle, handle):
            wrapper = object.__new__(_compat.VGroup)
            _attach_shared_family(wrapper, handle, context)
        else:
            wrapper = object.__new__(_compat.VMobject)
            _attach_shared_handle(wrapper, handle)
            if context is not None:
                wrapper._canonical_live_target_context = context
        self._table_query_wrappers[key] = wrapper
        self._reuse_query_wrappers(wrapper)
        return wrapper

    def _query_entries(self, method):
        return _compat.VGroup(*[
            self._query_entry_wrapper(handle)
            for handle in engine_call(getattr(self._table_handle, method))
        ])

    def _positioned_entry(self, pos, without_labels):
        selection = engine_call(self._table_handle.entrySelection, without_labels)
        stride = int(engine_call(selection.rowStride))
        offset = int(engine_call(selection.columnOffset))
        # The captured rule and identity selection are Rust-owned. Python must
        # execute its operand/index protocols (including arbitrary user hooks)
        # rather than coerce each coordinate before evaluating the expression.
        index = stride * (pos[0] - 1) + pos[1] - offset
        index = range(int(engine_call(selection.length)))[index]
        handle = engine_call(selection.selectNormalizedIndex, index)
        if _is_missing_handle(handle):
            raise IndexError("list index out of range")
        if _handle_key(handle) in self._table_query_wrappers:
            return self._query_entry_wrapper(handle)
        # An operand callback may have appended an existing Python wrapper to
        # this view. Resolve just that host identity, without walking siblings.
        method = "bodyEntriesFamily" if without_labels else "entriesFamily"
        family = engine_call(getattr(self._table_handle, method))
        parent = self._table_query_wrappers.get(_handle_key(family))
        return self._query_entry_wrapper(handle, getattr(parent, "_semantic_member_wrappers", None))

    def get_entries_without_labels(self, pos=None):
        """Return all body entries, or the body entry at the one-based position pos."""
        if pos is None:
            return self._canonical_entry_group("bodyEntriesFamily")
        return self._positioned_entry(pos, True)

    def get_entries(self, pos=None):
        """Return the entry group with labels, or the entry at the supplied one-based position."""
        if pos is None:
            return self._canonical_entry_group("entriesFamily")
        return self._positioned_entry(pos, False)

    def _canonical_entry_group(self, method):
        wrapper = self._query_entry_wrapper(engine_call(getattr(self._table_handle, method)))
        # The generic family bridge initially wraps internal groups as Group.
        # Keep that same identity while exposing Table's Python vector class.
        if type(wrapper) is _compat.Group:
            wrapper.__class__ = _compat.VGroup
        return wrapper

    def _entry_family(self):
        return self._query_entry_wrapper(engine_call(self._table_handle.entryFamily))

    def _line_family(self):
        return self.submobjects[2]

    def _line_group(self, method_name, cache_name):
        cached = getattr(self, cache_name)
        if cached is not None:
            return cached
        known = {
            _handle_key(_handle_for(item)): item
            for item in self._line_family().submobjects
        }
        handles = engine_call(getattr(self._table_handle, method_name))
        group = _compat.VGroup(*[known[_handle_key(handle)] for handle in handles])
        setattr(self, cache_name, group)
        return group

    def get_horizontal_lines(self):
        """Return the table's horizontal divider objects."""
        return self._line_group("getHorizontalLines", "_horizontal_lines_cache")

    def get_vertical_lines(self):
        """Return the table's vertical divider objects."""
        return self._line_group("getVerticalLines", "_vertical_lines_cache")

    def _query_grid(self, method):
        return _compat.VGroup(*[
            _compat.VGroup(*[self._query_entry_wrapper(handle) for handle in row])
            for row in engine_call(getattr(self._table_handle, method))
        ])

    def get_rows(self):
        """Return the table entries grouped in row order."""
        return self._query_grid("rows")

    def get_columns(self):
        """Return the table entries grouped in column order."""
        return self._query_grid("columns")

    def get_row_labels(self):
        """Return the row label objects in display order."""
        return self._query_entries("rowLabels")

    def get_col_labels(self):
        """Return the column label objects in display order."""
        return self._query_entries("columnLabels")

    def get_labels(self):
        """Return all table label objects."""
        return self._query_entries("labels")

    def _rectangle_wrapper(self, handle):
        wrapper = object.__new__(_compat.Rectangle)
        _attach_shared_handle(wrapper, handle)
        context = getattr(self, "_canonical_live_target_context", None)
        if context is not None:
            wrapper._canonical_live_target_context = context
        return wrapper

    def get_cell(self, pos=(1, 1), **kwargs):
        """Return a mobject representing the bounds of the specified one-based cell. Custom
        styling options are unsupported.
        """
        if kwargs:
            raise NotImplementedError("cell styling is owned by the Rust table API")
        if _table_cell is None:
            raise RuntimeError("Table requires Noon’s shared Rust authoring runtime")
        context = _path_authoring_context(self)
        selection, column = _cell_position(self._table_handle, pos)
        return self._rectangle_wrapper(engine_call(_table_cell, context, selection, column))

    def get_highlighted_cell(self, pos=(1, 1), color=_base.PURE_YELLOW, **kwargs):
        """Create a separate highlight for a one-based cell with a fill opacity of 0.75 by
        default.
        """
        opacity = float(kwargs.pop("fill_opacity", 0.75))
        if kwargs:
            raise NotImplementedError("unsupported highlighted-cell option(s): " + ", ".join(sorted(kwargs)))
        color = _compat._as_color("color", color)
        if _get_highlighted_table is None:
            raise RuntimeError("Table requires Noon’s shared Rust authoring runtime")
        context = _path_authoring_context(self)
        selection, column = _cell_position(self._table_handle, pos)
        return self._rectangle_wrapper(engine_call(
            _get_highlighted_table,
            context,
            selection,
            column, color.red, color.green, color.blue, color.alpha, opacity,
        ))

    def add_highlighted_cell(self, pos=(1, 1), color=_base.PURE_YELLOW, **kwargs):
        """Add a highlight to the table at a one-based cell position."""
        opacity = float(kwargs.pop("fill_opacity", 0.75))
        if kwargs:
            raise NotImplementedError("unsupported highlighted-cell option(s): " + ", ".join(sorted(kwargs)))
        if _highlight_table is None:
            raise RuntimeError("Table requires Noon’s shared Rust authoring runtime")
        color = _compat._as_color("color", color)
        context = _path_authoring_context(self)
        selection, column = _cell_position(self._table_handle, pos)
        handle = engine_call(
            _highlight_table,
            context,
            selection,
            column, color.red, color.green, color.blue, color.alpha, opacity,
        )
        highlight = self._rectangle_wrapper(handle)
        self.submobjects[0]._semantic_member_wrappers[_family_wrapper_key(highlight)] = highlight
        return self


class MathTable(Table):
    """A table with entries rendered as math."""
    def __init__(self, table, **kwargs):
        """Build a table of math entries from the supplied rows. The default converter uses
        math typesetting.
        """
        if _use_custom_element_converter(self, table, kwargs, require_converter=True):
            return
        if _create_math_table is None:
            raise RuntimeError("MathTable requires Noon’s shared Rust authoring runtime")
        context = _path_authoring_context()
        self._initialize_table(engine_call(_create_math_table, _rows(table, str), *_options(kwargs), context), context)


class IntegerTable(Table):
    """A table with integer-valued entries."""
    def __init__(self, table, **kwargs):
        """Build a table from rows of integers using the integer display converter by default."""
        if _use_custom_element_converter(self, table, kwargs, require_converter=True):
            return
        if _create_integer_table is None:
            raise RuntimeError("IntegerTable requires Noon’s shared Rust authoring runtime")
        context = _path_authoring_context()
        self._initialize_table(engine_call(_create_integer_table, _rows(table, float), *_options(kwargs), context), context)


class DecimalTable(Table):
    """A table with formatted decimal entries."""
    def __init__(self, table, element_to_mobject=_UNSET,
                 element_to_mobject_config=_UNSET, **kwargs):
        """Build a table using decimal formatting by default. Supply element_to_mobject to
        use a custom converter.
        """
        if _use_custom_element_converter(
            self,
            table,
            {**kwargs, "element_to_mobject": element_to_mobject}
            if element_to_mobject is not _UNSET else kwargs,
            element_to_mobject_config,
        ):
            return
        if _create_decimal_table is None:
            raise RuntimeError("DecimalTable requires Noon’s shared Rust authoring runtime")
        context = _path_authoring_context()
        self._initialize_table(engine_call(
            _create_decimal_table,
            _rows(table, float),
            *_decimal_format(element_to_mobject_config),
            *_options(kwargs),
            context,
        ), context)


class MobjectTable(Table):
    """A table whose cells hold mobjects supplied by the caller."""
    def __init__(self, table, **kwargs):
        """Lay out the given rows of mobjects. The default converter uses each object as
        supplied.
        """
        element_to_mobject = kwargs.pop("element_to_mobject", lambda value: value)
        element_to_mobject_config = kwargs.pop("element_to_mobject_config", {})
        if not callable(element_to_mobject):
            raise TypeError("MobjectTable element_to_mobject must be callable")
        if not isinstance(element_to_mobject_config, dict):
            raise TypeError("element_to_mobject_config must be a dict")
        row_label_mobjects = kwargs.pop("row_labels", None)
        column_label_mobjects = kwargs.pop("col_labels", None)
        if row_label_mobjects is not None:
            row_label_mobjects = list(row_label_mobjects)
        if column_label_mobjects is not None:
            column_label_mobjects = list(column_label_mobjects)
        top_left_entry = kwargs.pop("top_left_entry", None)
        if _create_mobject_table is None:
            raise RuntimeError("MobjectTable requires Noon’s shared Rust authoring runtime")
        source_rows = [
            [element_to_mobject(value, **element_to_mobject_config) for value in row]
            for row in table
        ]
        def handle(value):
            if not isinstance(value, _base.Mobject):
                raise TypeError("MobjectTable entries must be shared Mobjects or Groups")
            family = getattr(value, "_semantic_family_handle", None)
            if family is not None:
                return family
            semantic = _handle_for(value)
            if semantic is None:
                raise TypeError("MobjectTable entries require current shared semantic identities")
            return semantic
        row_labels = None if row_label_mobjects is None else [self._label_handle(value) for value in row_label_mobjects]
        column_labels = None if column_label_mobjects is None else [self._label_handle(value) for value in column_label_mobjects]
        top_left_entry_handle = (
            self._label_handle(top_left_entry) if top_left_entry is not None else None
        )
        context = _path_authoring_context()
        self._initialize_table(
            engine_call(
                _create_mobject_table,
                _rows(source_rows, handle),
                row_labels,
                column_labels,
                [top_left_entry_handle] if top_left_entry_handle is not None else [],
                *_options(kwargs),
                context,
            ),
            context,
        )
        self.row_labels = row_label_mobjects or None
        self.col_labels = column_label_mobjects or None
        self.top_left_entry = top_left_entry
        self._remember_query_wrappers(value for row in source_rows for value in row)
        self._remember_query_wrappers([*(row_label_mobjects or []), *(column_label_mobjects or []), top_left_entry])
        self._reuse_query_wrappers(self)

    @staticmethod
    def _label_handle(value):
        return _label_handle(value, "MobjectTable")
