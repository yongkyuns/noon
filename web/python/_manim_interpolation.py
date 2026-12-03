"""Interpolation of explicit Python user data, independent of engine playback."""
from __future__ import annotations


def interpolate(start: float | Point3D, end: float | Point3D,
                alpha: float | ColVector) -> float | ColVector | Point3D | Point3D_Array:
    """Linearly blend values or vectors, with alpha zero at start and one at end."""
    return (1 - alpha) * start + alpha * end


def integer_interpolate(start: float, end: float, alpha: float) -> tuple[int, float]:
    """Return the preceding integer index and the fraction of the way to the next index. At
    alpha one, return end minus one and fraction one.
    """
    if alpha >= 1:
        return (int(end - 1), 1.0)
    if alpha <= 0:
        return (int(start), 0)
    value = int(interpolate(start, end, alpha))
    return (value, ((end - start) * alpha) % 1)


def mid(start: float | Point3D, end: float | Point3D) -> float | Point3D:
    """Return the arithmetic midpoint between start and end."""
    return (start + end) / 2.0


def inverse_interpolate(start: float | Point3D, end: float | Point3D,
                        value: float | Point3D) -> float | Point3D:
    """Return the fraction that maps start to zero and end to one, elementwise for arrays."""
    import numpy as np
    return np.true_divide(value - start, end - start)


def match_interpolate(new_start: float, new_end: float, old_start: float,
                      old_end: float, old_value: float | Point3D) -> float | Point3D:
    """Map a value from the old interval to the corresponding point in the new interval."""
    return interpolate(new_start, new_end, inverse_interpolate(old_start, old_end, old_value))
