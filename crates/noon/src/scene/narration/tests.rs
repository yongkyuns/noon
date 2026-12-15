use super::*;
use crate::{AudioResource, RateFunction, SemanticVec3};

fn cue(name: &str, start: f64, end: f64) -> NarrationCue {
    NarrationCue::manual(name, start, end).unwrap()
}

fn recording() -> PreparedNarration {
    PreparedNarration::new(
        AudioResource::from_interleaved(8_000, 1, vec![0.125; 32_000], 128_000).unwrap(),
        "First, second, third.",
        "",
        vec![
            cue("first", 0.25, 0.5),
            cue("second", 1.0, 1.25),
            cue("third", 2.0, 2.25),
        ],
    )
    .unwrap()
}

#[test]
fn moving_three_cues_reuses_pcm_and_retimes_visuals_on_the_same_timeline() {
    let recording = recording();
    let revised = recording
        .with_cues(vec![
            cue("first", 0.5, 0.75),
            cue("second", 1.5, 1.75),
            cue("third", 3.0, 3.25),
        ])
        .unwrap();
    assert_eq!(
        recording.audio().samples().as_ptr(),
        revised.audio().samples().as_ptr()
    );

    for (audio, times) in [(&recording, [0.75, 1.5, 2.5]), (&revised, [1.0, 2.0, 3.5])] {
        let mut scene = Scene::new();
        scene.wait(0.5).unwrap();
        let clip = scene.narrate(audio).unwrap();
        let marker = scene.square(0.5).unwrap();
        scene.add(&marker).unwrap();
        let tracker = scene.value_tracker(0.0).unwrap();
        let position = scene
            .position_from_tracker(
                &tracker,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::ZERO,
            )
            .unwrap();
        scene.bind_position(&marker, &position).unwrap();
        for (index, (name, target)) in ["first", "second", "third"]
            .into_iter()
            .zip(times)
            .enumerate()
        {
            scene.wait_for_narration_cue(&clip, name).unwrap();
            assert_eq!(scene.time(), target);
            scene
                .play_value(&tracker, (index + 1) as f64)
                .rate_func(RateFunction::Linear)
                .run_time(clip.cue_end_time(name).unwrap() - target)
                .unwrap();
        }
        assert_eq!(
            clip.cue_span("first", "third").unwrap(),
            times[2] - times[0]
        );
        assert!(clip.cue_span("third", "first").is_err());
        let before = scene.time();
        scene.wait_for_narration_cue(&clip, "first").unwrap();
        assert_eq!(scene.time(), before);
        scene.wait_for_narration(&clip).unwrap();
        assert_eq!(scene.time(), 4.5);

        let mut forward = scene.execution_session().unwrap();
        let mut direct = scene.execution_session().unwrap();
        for (index, time) in times.into_iter().enumerate() {
            forward.advance_to(time + 0.125).unwrap();
            direct.seek(time + 0.125).unwrap();
            assert_eq!(forward.frame().objects, direct.frame().objects);
            assert_eq!(
                direct.frame().objects[0].transform.translation.x,
                index as f32 + 0.5,
            );
            let voices = direct.audio_playback().unwrap().collect::<Vec<_>>();
            assert_eq!(voices.len(), 1);
            assert_eq!(voices[0].source_offset, time + 0.125 - 0.5);
        }
    }
}

#[test]
fn invalid_cues_and_foreign_or_removed_clips_leave_authoring_time_unchanged() {
    let original = recording();
    assert!(original
        .with_cues(vec![cue("a", 1.0, 1.5), cue("a", 2.0, 3.0)])
        .is_err());
    assert!(original.with_cues(vec![cue("a", 4.0, 4.5)]).is_err());
    let mut scene = Scene::new();
    let clip = scene.narrate(&original).unwrap();
    let mut other = Scene::new();
    assert!(other.wait_for_narration(&clip).is_err());
    assert_eq!(other.time(), 0.0);
    assert!(scene.wait_for_narration_cue(&clip, "missing").is_err());
    let mut transaction = SemanticMutationTransaction::new();
    transaction.remove_node(clip.node_id());
    scene.apply_semantic_transaction(transaction).unwrap();
    assert!(scene.wait_for_narration_cue_end(&clip, "first").is_err());
    assert_eq!(scene.time(), 0.0);
}

#[test]
fn pcm16_wav_decodes_with_frame_rate_and_original_levels() {
    let wav = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x04\0\0\0\0\x80\0\x40";
    let recording = PreparedNarration::from_wav(wav, "test", "", vec![]).unwrap();
    assert_eq!(recording.audio().sample_rate(), 8_000);
    assert_eq!(recording.audio().samples(), [-1.0, 0.5]);
    assert!(PreparedNarration::from_wav(&wav[..wav.len() - 1], "test", "", vec![]).is_err());
}
