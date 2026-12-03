"""Project Rust-owned failure metadata into Python exceptions.

This module performs no admission, handle validation or message classification.
Unmarked exceptions retain their original identity; the optional browser host
observes their original JS error before projection.
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import NoReturn


@dataclass(frozen=True)
class NoonErrorCause:
    """Structured engine diagnostic with a category, code, and message."""
    category: str
    code: str
    message: str
    cause: NoonErrorCause | None = None


class NoonError(Exception):
    """A shared-engine failure, retaining the exact original JS exception."""

    def __init__(self, diagnostic: NoonErrorCause, js_error: object, operation: str | None):
        """Preserve a structured diagnostic and the operation that raised it."""
        super().__init__(diagnostic.message)
        self.category = diagnostic.category
        self.code = diagnostic.code
        self.rust_cause = diagnostic.cause
        self.js_error = js_error
        self.operation = operation


class NoonValueError(NoonError, ValueError):
    """The engine rejected an argument or value."""
    pass


class NoonIndexError(NoonError, IndexError):
    pass


class NoonForeignHandleError(NoonError, ValueError):
    """A handle belongs to a different scene or owner."""
    pass


class NoonStaleHandleError(NoonError, ReferenceError):
    """The handle no longer identifies a valid engine object."""
    pass


class NoonMissingResourceError(NoonError, LookupError):
    """The requested resource could not be found."""
    pass


class NoonUnsupportedError(NoonError, NotImplementedError):
    """The requested operation or options are unsupported by this path."""
    pass


class NoonPendingError(NoonError, RuntimeError):
    """The requested result is still pending."""
    pass


class NoonStalePublicationError(NoonError, RuntimeError):
    """The observation or operation refers to an outdated publication."""
    pass


class NoonCallbackError(NoonError, RuntimeError):
    """Authoring or execution through a host callback failed."""
    pass


class NoonOwnershipError(NoonError, RuntimeError):
    """The engine rejected an ownership transfer or recovery operation."""
    def take_player(self):
        """Consume the original Rust rejection and recover its exact player.

        Rust's existing takePlayer operation remains the only ownership authority;
        Python neither copies the player nor tracks an independent lease state.
        """
        return self.js_error.takePlayer()


class MultiAnimationOverrideException(Exception):
    """Raised when a class registers more than one override for an animation."""


_EXCEPTION_TYPES = {
    "invalid_input": NoonValueError,
    "index_error": NoonIndexError,
    "foreign_handle": NoonForeignHandleError,
    "stale_handle": NoonStaleHandleError,
    "missing_resource": NoonMissingResourceError,
    "unsupported_operation": NoonUnsupportedError,
    "pending_work": NoonPendingError,
    "stale_publication": NoonStalePublicationError,
    "callback_failure": NoonCallbackError,
    "ownership": NoonOwnershipError,
}

def _diagnostic(value: object) -> NoonErrorCause | None:
    if getattr(value, "noonErrorVersion", None) != 1:
        return None
    category = getattr(value, "category", None)
    code = getattr(value, "code", None)
    message = getattr(value, "message", None)
    if not all(isinstance(field, str) for field in (category, code, message)):
        return None
    cause = getattr(value, "cause", None)
    return NoonErrorCause(category, code, message, _diagnostic(cause))


def is_effect_preparation_required(error: Exception) -> bool:
    diagnostic = map_engine_error(error)
    while diagnostic is not None:
        if getattr(diagnostic, "code", None) == "publication.effect_preparation_required":
            return True
        diagnostic = getattr(diagnostic, "rust_cause", None) or getattr(diagnostic, "cause", None)
    return False


def map_engine_error(error: Exception, *, operation: str | None = None) -> Exception:
    """Map only the typed Noon boundary. Unknown/ordinary Python errors pass through."""
    if isinstance(error, NoonError):
        return error
    original = getattr(error, "js_error", error)
    diagnostic = _diagnostic(original)
    if diagnostic is None:
        return error
    exception_type = _EXCEPTION_TYPES.get(diagnostic.category, NoonError)
    return exception_type(diagnostic, original, operation)


def raise_engine_error(error: Exception, *, operation: str | None = None) -> NoReturn:
    original = getattr(error, "js_error", None)
    if original is not None:
        try:
            from _noon_host import noonReportEngineTrap
        except ImportError:
            pass
        else:
            # The host checks the actual JS error type, never Python wording.
            noonReportEngineTrap(original)
    mapped = map_engine_error(error, operation=operation)
    if mapped is error:
        raise error
    raise mapped from error


def engine_call(function, *args, operation: str | None = None):
    """Explicit callsite adapter; successful calls and their return values are unchanged."""
    try:
        result = function(*args)
    except Exception as error:
        raise_engine_error(error, operation=operation)
    return result


async def engine_await(awaitable, *, operation: str | None = None):
    """Preserve typed failures on the existing portable continuation boundary."""
    try:
        return await awaitable
    except Exception as error:
        raise_engine_error(error, operation=operation)
