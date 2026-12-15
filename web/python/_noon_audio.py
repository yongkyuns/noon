"""Finite audio syntax over shared Rust resources, clips, and authored time.

Only argument conversion and opaque handle references live here. Source PCM is
prepared once; Rust owns admission, trim/loop/fade interpretation, mixing, and
the execution clock. These declarations precede playback and do not change the
ordinary Scene.play/Scene.wait continuation contract.
"""
from __future__ import annotations

from array import array
from enum import Enum
from numbers import Real
from operator import index

from _noon_errors import engine_call


def _number(value, name):
    if isinstance(value, bool) or not isinstance(value, Real):
        raise TypeError(f"{name} must be a number, not a boolean or string")
    try:
        return float(value)
    except OverflowError as error:
        raise ValueError(f"{name} is outside the host numeric range") from error


def _integer(value, name, maximum):
    if isinstance(value, bool):
        raise TypeError(f"{name} must be an integer, not a boolean")
    value = index(value)
    # Prevent the WASM boundary's integer coercion from wrapping/truncating.
    # Resource format and clip range validation remain in shared Rust.
    if not 0 <= value <= maximum:
        raise ValueError(f"{name} is outside the WASM integer range")
    return value


def _host():
    try:
        from _noon_host import noonAudioSource
    except ImportError as error:
        raise RuntimeError("audio requires the shared Rust authoring host") from error
    return noonAudioSource


class AudioSource:
    """Prepared immutable mono/stereo PCM owned by Rust.

    Use small_discovery() for the bundled original CC0 music, or
    from_interleaved() for already-decoded PCM. A reused source crosses the
    Python/Rust boundary only once; clip attachment shares its Rust payload.
    """
    __slots__ = ("_handle",)

    def __init__(self):
        """Construct sources with small_discovery or from_interleaved. Direct construction
        raises TypeError.
        """
        raise TypeError("use AudioSource.small_discovery() or AudioSource.from_interleaved()")

    @classmethod
    def _from_handle(cls, handle):
        source = object.__new__(cls)
        source._handle = handle
        return source

    @classmethod
    def small_discovery(cls):
        """Prepare the original 80-second stereo composition at 24 kHz."""
        return cls._from_handle(engine_call(_host().smallDiscovery, operation="AudioSource.small_discovery"))

    @classmethod
    def from_interleaved(cls, samples, *, sample_rate, channels=1):
        """Copy interleaved float PCM into an immutable shared Rust resource.

        sample_rate is in Hz; channels is 1 or 2. Stereo samples alternate
        left/right. Rust rejects nonfinite PCM and retains the original levels,
        with no automatic normalization or clipping. File decoding is separate.
        """
        rate = _integer(sample_rate, "sample_rate", 0xffffffff)
        count = _integer(channels, "channels", 0xffff)
        host = _host()
        from _noon_host import _native_active
        pcm = samples if isinstance(samples, array) and samples.typecode == "f" else array("f", samples)
        buffer = memoryview(pcm)
        if not _native_active():
            from pyodide.ffi import to_js
            buffer = to_js(buffer)
        return cls._from_handle(engine_call(
            host.fromInterleaved, buffer, rate, count,
            operation="AudioSource.from_interleaved",
        ))

    @property
    def sample_rate(self):
        """The number of audio frames per second."""
        return int(self._handle.sampleRate)

    @property
    def channels(self):
        """The number of channels in each frame."""
        return int(self._handle.channels)

    @property
    def frames(self):
        """The number of multichannel frames in the source."""
        return int(self._handle.frames)

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        memo[id(self)] = self
        return self


class AudioClip:
    """Opaque alias of one Rust-owned semantic clip; no Python clip state."""
    __slots__ = ("_handle",)

    def __init__(self):
        """Use Scene.audio to schedule and obtain a clip. Direct construction raises TypeError."""
        raise TypeError("obtain an AudioClip from Scene.audio()")

    @classmethod
    def _from_handle(cls, handle):
        clip = object.__new__(cls)
        clip._handle = handle
        return clip

    @property
    def start_time(self):
        """The clip's start on the authored timeline in seconds."""
        return float(engine_call(lambda: self._handle.startTime, operation="AudioClip.start_time"))

    @property
    def end_time(self):
        """The clip's end on the authored timeline in seconds."""
        return float(engine_call(lambda: self._handle.endTime, operation="AudioClip.end_time"))

    @property
    def duration(self):
        """The scheduled clip duration in seconds."""
        return float(engine_call(lambda: self._handle.duration, operation="AudioClip.duration"))

    def __copy__(self):
        return self

    def __deepcopy__(self, memo):
        memo[id(self)] = self
        return self


class PreparedNarration:
    """An immutable recording with manually authored, source-relative cues."""

    __slots__ = ("_handle",)

    def __init__(self):
        raise TypeError("use PreparedNarration.from_wav() or PreparedNarration.from_audio()")

    @classmethod
    def _from_handle(cls, handle):
        narration = object.__new__(cls)
        narration._handle = handle
        return narration

    @classmethod
    def from_wav(cls, wav, *, spoken_text, caption_text=""):
        """Prepare PCM16 mono or stereo WAV bytes once."""
        from _noon_host import byte_buffer, noonPreparedNarration
        return cls._from_handle(engine_call(
            noonPreparedNarration.fromWav, byte_buffer(memoryview(wav).cast("B")),
            _text(spoken_text), _text(caption_text), operation="PreparedNarration.from_wav",
        ))

    @classmethod
    def from_audio(cls, source, *, spoken_text, caption_text=""):
        """Reuse an already prepared AudioSource."""
        if not isinstance(source, AudioSource):
            raise TypeError("PreparedNarration.from_audio requires an AudioSource")
        from _noon_host import noonPreparedNarration
        return cls._from_handle(engine_call(
            noonPreparedNarration.fromAudio, source._handle, _text(spoken_text),
            _text(caption_text), operation="PreparedNarration.from_audio",
        ))

    def with_cues(self, cues):
        """Return new timings for the same recording from {name: (start, end)}."""
        from _noon_host import array_value
        names, starts, ends = [], array("d"), array("d")
        for name, (start, end) in cues.items():
            names.append(_text(name))
            starts.append(_number(start, "cue start"))
            ends.append(_number(end, "cue end"))
        return self._from_handle(engine_call(
            self._handle.withCues, array_value(names), array_value(memoryview(starts)),
            array_value(memoryview(ends)), operation="PreparedNarration.with_cues",
        ))


def _text(value):
    if not isinstance(value, str):
        raise TypeError("narration text and cue names must be strings")
    return value


class NarrationHandle:
    """Scene-relative recording and cue times, in seconds."""

    __slots__ = ("_handle",)

    def __init__(self):
        raise TypeError("obtain a NarrationHandle from Scene.narrate()")

    @classmethod
    def _from_handle(cls, handle):
        narration = object.__new__(cls)
        narration._handle = handle
        return narration

    @property
    def start_time(self):
        return float(self._handle.startTime)

    @property
    def end_time(self):
        return float(self._handle.endTime)

    def cue_time(self, name):
        return float(engine_call(self._handle.cueTime, _text(name), operation="NarrationHandle.cue_time"))

    def cue_end_time(self, name):
        return float(engine_call(self._handle.cueEndTime, _text(name), operation="NarrationHandle.cue_end_time"))

    def cue_span(self, start, end):
        """Return the duration between the starts of two cues."""
        return float(engine_call(
            self._handle.cueSpan, _text(start), _text(end), operation="NarrationHandle.cue_span",
        ))


def narrate(scene, narration):
    from _manim_scene import _context
    if not isinstance(narration, PreparedNarration):
        raise TypeError("Scene.narrate requires a PreparedNarration")
    return NarrationHandle._from_handle(engine_call(
        _context(scene).narrate, narration._handle, operation="Scene.narrate",
    ))


def _wait_for_cue(scene, narration, method, operation, *names):
    from _manim_scene import _context
    if not isinstance(narration, NarrationHandle):
        raise TypeError(f"{operation} requires a NarrationHandle")
    engine_call(
        getattr(_context(scene), method), narration._handle, *map(_text, names),
        operation=operation,
    )
    return scene


class PlaybackControl(Enum):
    """Viewer requests emitted by the ordinary Rust click/input publication."""
    TOGGLE_PLAYBACK = "toggle_playback"
    RESTART = "restart"
    PREVIOUS_SECTION = "previous_section"
    NEXT_SECTION = "next_section"
    TOGGLE_AUDIO_MUTED = "toggle_audio_muted"


def audio(scene, source, *, start_time=0.0, source_start_frame=0,
          source_end_frame=None, duration=None, loop=False, gain=1.0,
          fade_in=0.0, fade_out=0.0):
    if not isinstance(source, AudioSource):
        raise TypeError("Scene.audio requires an AudioSource")
    if not isinstance(loop, bool):
        raise TypeError("loop must be a boolean")
    arguments = (
        _number(start_time, "start_time"),
        _integer(source_start_frame, "source_start_frame", 0xffffffff),
        None if source_end_frame is None else _integer(source_end_frame, "source_end_frame", 0xffffffff),
        None if duration is None else _number(duration, "duration"),
        loop,
        _number(gain, "gain"),
        _number(fade_in, "fade_in"),
        _number(fade_out, "fade_out"),
    )
    from _noon_host import noonAudioClipOptions
    from _manim_scene import _context
    options = engine_call(noonAudioClipOptions, *arguments, operation="Scene.audio")
    try:
        return AudioClip._from_handle(engine_call(
            _context(scene).audio, source._handle, options, operation="Scene.audio",
        ))
    finally:
        options.free()


def on_click_playback(scene, target, action):
    import noon
    from _manim_scene import _context
    if not isinstance(target, noon.Mobject) or target._scene is not scene:
        raise ValueError("playback control target must belong to this Scene")
    if not isinstance(action, PlaybackControl):
        raise TypeError("playback action must be a PlaybackControl")
    handle = getattr(target, "_semantic_handle", None)
    if handle is None:
        raise ValueError("playback control requires an ordinary shared Mobject handle")
    engine_call(_context(scene).onClickPlayback, handle, action.value, operation="Scene.on_click_playback")
    return scene
