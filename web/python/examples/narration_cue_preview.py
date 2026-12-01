"""Three visual moves timed by the WAV and cue sheet in the browser editor."""
from noon import BLUE, GOLD, GREEN, PreparedNarration, RIGHT, Scene, Square

result = Scene()
tracks = {}
for name, color, y in zip(
    ("first", "second", "third"), (BLUE, GOLD, GREEN), (1.5, 0, -1.5),
):
    marker = Square(side_length=0.65, color=color).set_fill(color, opacity=1)
    track = result.value_tracker(0)
    result.add(marker)
    result.bind_position(marker, track, direction=RIGHT, offset=(-3, y, 0))
    tracks[name] = track

result.declare_wait(0.35)
clip = result.narrate(PreparedNarration.from_upload())
ordered = sorted(tracks, key=clip.cue_time)
for index, name in enumerate(ordered):
    cue_start = clip.cue_time(name)
    cue_end = clip.cue_end_time(name)
    if index + 1 < len(ordered):
        cue_end = min(cue_end, clip.cue_time(ordered[index + 1]))
    if cue_end <= cue_start:
        raise ValueError("Give each starter cue a different start time.")
    result.wait_for_narration_cue(clip, name)
    result.declare_value(tracks[name], 6, run_time=cue_end - cue_start)
result.wait_for_narration(clip)
