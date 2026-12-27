mod common;
use common::*;

#[test]
fn windows_can_make_and_play_test_clips() {
    for codec in [Codec::H264, Codec::Hevc] {
        let played = play(&clip(codec, 1, 6)).unwrap();
        assert_eq!(played.video_frames, 6 * FPS, "{codec:?}");
        assert!((played.video_end - 6.0).abs() < 0.1, "{played:?}");
        assert!((played.audio_end - 6.0).abs() < 0.1, "{played:?}");
    }
}
