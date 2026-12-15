"""Three visual reveals tied to one recording's manually placed cues.

The recording uses short tone bursts so timing can be checked precisely without
an external audio asset. Set USE_REVISED_CUES to compare a cue-only edit. In a
narrated scene, prepare the recording once with PreparedNarration.from_wav.
"""
from math import sin, tau

from noon import AudioSource, BLUE, GOLD, GREEN, PreparedNarration, RIGHT, Scene, Square


USE_REVISED_CUES = False
PULSES = {
    "first": (0.25, 0.5),
    "second": (1.0, 1.25),
    "third": (2.0, 2.25),
}
REVISED = {
    "first": (0.5, 0.75),
    "second": (1.5, 1.75),
    "third": (2.5, 2.75),
}


def make_recording():
    sample_rate = 8_000
    samples = [0.0] * (3 * sample_rate)
    for frequency, (start, end) in zip((440, 550, 660), PULSES.values()):
        length = round((end - start) * sample_rate)
        at = round(start * sample_rate)
        for sample in range(length):
            envelope = min(sample, length - sample, 80) / 80
            samples[at + sample] = 0.3 * envelope * sin(tau * frequency * sample / sample_rate)
    return PreparedNarration.from_audio(
        AudioSource.from_interleaved(samples, sample_rate=sample_rate),
        spoken_text="Three tone bursts",
    )


result = Scene()
tracks = {}
for name, color, y in zip(PULSES, (BLUE, GOLD, GREEN), (1.5, 0, -1.5)):
    track = result.value_tracker(0)
    marker = Square(side_length=0.65, color=color).set_fill(color, opacity=1)
    result.add(marker)
    result.bind_position(marker, track, direction=RIGHT, offset=(-3, y, 0))
    tracks[name] = track

result.declare_wait(0.5)
clip = result.narrate(make_recording().with_cues(REVISED if USE_REVISED_CUES else PULSES))
for name, track in tracks.items():
    result.wait_for_narration_cue(clip, name)
    result.declare_value(track, 6, run_time=clip.cue_end_time(name) - clip.cue_time(name))
result.wait_for_narration(clip)
