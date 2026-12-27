//! Qwen interruption cases ported from the Realtime Web UI at `99214dfc`
//! (`tests/examples/test_realtime_web_profiles.cjs`), followed by cases from
//! `docs/testing.md` that the Web UI does not cover.

mod support;

use omni_core::{Anomaly, Input, Rendered};
use serde_json::json;
use support::*;

const SECOND: usize = RATE as usize;

// --- Ported from the Web UI ---

/// "Qwen speech interrupts actual playback after generation completed=..."
#[test]
fn speech_stops_playback_whether_or_not_generation_finished() {
    for generated in [false, true] {
        let mut replay = Replay::qwen().playing_old();
        if generated {
            replay.server(audio_done("old"));
            replay.server(done("old", "completed"));
        }
        replay.server(speech_started());

        replay.assert_silent();
        assert!(replay.session.microphone_upload_enabled());
        // 128 of 24,000 frames were heard. The queued rest must not count.
        assert_eq!(replay.acks(), [("old", 5)], "generated={generated}");
        assert_eq!(replay.interrupted, ["old"]);
        assert!(replay.completed.is_empty());
    }
}

/// "Qwen cancellation preempts pending decode and does not delay the next response"
#[test]
fn next_reply_does_not_wait_for_an_interrupted_decode() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(wav("old"));
    assert_eq!(replay.decodes.len(), 1);
    replay.server(done("old", "cancelled"));
    replay.assert_silent();

    replay.server(created("new"));
    replay.server(audio("new", NEW));
    assert_eq!((replay.active(), replay.buffered()), (Some("new"), SECOND));

    replay.finish_decode(LATE);
    assert_eq!((replay.active(), replay.buffered()), (Some("new"), SECOND));
    assert_eq!(replay.render(SECOND), vec![NEW; SECOND]);
}

/// "Qwen interruption rejects queued and late audio for the cancelled response"
#[test]
fn late_audio_for_an_interrupted_reply_is_dropped() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(audio("old", OLD));
    replay.server(done("old", "cancelled"));
    replay.server(audio("old", LATE));
    replay.assert_silent();
}

/// "late cancellation of an old Qwen response does not clear a newer response"
#[test]
fn late_cancellation_leaves_the_next_reply_alone() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(done("old", "cancelled"));
    replay.server(created("new"));
    replay.server(audio("new", NEW));
    replay.server(cleared("old"));
    replay.server(done("old", "cancelled"));

    assert_eq!((replay.active(), replay.buffered()), (Some("new"), SECOND));
    assert_eq!(replay.interrupted, ["old"]);
}

/// "late old-response controls cannot invalidate a newer pending decode"
#[test]
fn late_cancellation_leaves_the_next_decode_alone() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(speech_started());
    replay.server(created("new"));
    replay.server(wav("new"));
    replay.server(cleared("old"));
    replay.server(done("old", "cancelled"));

    replay.finish_decode(NEW);
    assert_eq!((replay.active(), replay.buffered()), (Some("new"), SECOND));
}

/// "normal completion still waits for decoding before draining playback"
#[test]
fn normal_completion_waits_for_a_pending_decode() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(wav("old"));
    replay.server(audio_done("old"));
    replay.server(done("old", "completed"));
    replay.finish_decode(LATE);
    assert_eq!(replay.buffered(), 47_872);
    assert!(replay.completed.is_empty());

    replay.render(47_872);
    assert_eq!(replay.acks(), [("old", 2000)]);
    assert_eq!(replay.completed, ["old"]);
}

/// "interrupting an old decode preserves a newer response already waiting in
/// the event queue"
#[test]
fn interrupting_a_reply_releases_the_one_waiting_behind_it() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(wav("old"));
    replay.server(created("new"));
    replay.server(audio("new", NEW));
    replay.server(cleared("old"));
    assert_eq!((replay.active(), replay.buffered()), (Some("new"), SECOND));

    replay.finish_decode(LATE);
    assert_eq!(replay.buffered(), SECOND);
}

/// "VAD keeps uploading while generating and waits for response.done after
/// audio drain"
#[test]
fn reply_completes_only_after_playback_and_generation_both_end() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(audio_done("old"));
    replay.render(SECOND);
    assert_eq!(replay.acks(), [("old", 1000)]);
    assert!(replay.completed.is_empty(), "response.done has not arrived");
    replay.server(done("old", "completed"));
    assert_eq!(replay.completed, ["old"]);
    assert!(replay.session.microphone_upload_enabled());
}

// --- From docs/testing.md ---

#[test]
fn old_decode_cannot_stand_in_for_the_next_replys_decode() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(wav("old"));
    replay.server(speech_started());
    replay.server(created("new"));
    replay.server(wav("new"));

    replay.finish_decode(LATE);
    assert_eq!((replay.active(), replay.buffered()), (None, 0));
    replay.finish_decode(NEW);
    assert_eq!(replay.render(SECOND), vec![NEW; SECOND]);
}

#[test]
fn duplicate_completion_events_complete_a_reply_once() {
    let mut replay = Replay::qwen().playing_old();
    for _ in 0..2 {
        replay.server(audio_done("old"));
        replay.server(done("old", "completed"));
    }
    replay.render(SECOND);
    replay.server(done("old", "completed"));
    replay.server(speech_started());
    assert_eq!(replay.completed, ["old"]);
    assert!(replay.interrupted.is_empty());
    assert_eq!(replay.acks(), [("old", 1000)]);
}

#[test]
fn old_player_reports_do_not_change_the_next_replys_progress() {
    let mut replay = Replay::qwen();
    replay.hold_reports = true;
    replay.server(created("old"));
    replay.server(audio("old", OLD));
    replay.render(128);
    let old = replay.session.now_playing().unwrap().id;

    // The next reply starts before the player reports anything about the old one.
    replay.server(speech_started());
    replay.server(created("new"));
    replay.server(audio("new", NEW));
    assert_eq!(replay.render(256), vec![NEW; 256]);
    assert!(replay.acks().is_empty());
    replay.release_reports();

    let rendered = |frames| Rendered {
        frames,
        sample_rate: RATE,
    };
    let playing = replay.session.now_playing().unwrap();
    assert_eq!(playing.id.response_id, "new");
    assert_eq!(playing.rendered, Some(rendered(256)));
    assert_eq!(replay.acks(), [("old", 5)]);

    // Repeating the stale reports settles nothing twice.
    replay.input(Input::PlaybackProgress {
        id: old.clone(),
        rendered: rendered(9999),
    });
    replay.input(Input::PlaybackEnded {
        id: old,
        rendered: rendered(9999),
    });
    assert_eq!(replay.session.now_playing(), Some(playing));
    assert_eq!(replay.acks(), [("old", 5)]);
    assert_eq!(replay.buffered(), SECOND - 256);
}

#[test]
fn queue_that_empties_just_before_a_stop_is_acknowledged_once() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(done("old", "completed"));
    replay.hold_reports = true;
    replay.render(SECOND);
    replay.server(speech_started());
    replay.release_reports();
    assert_eq!(replay.acks(), [("old", 1000)]);
    assert_eq!(replay.interrupted, ["old"]);
    assert!(replay.completed.is_empty());
}

#[test]
fn replies_play_in_order_when_generation_runs_ahead_of_playback() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(done("old", "completed"));
    replay.server(created("new"));
    replay.server(audio("new", NEW));
    replay.server(done("new", "completed"));
    assert_eq!(replay.active(), Some("old"));

    assert_eq!(replay.render(SECOND - 128), vec![OLD; SECOND - 128]);
    assert_eq!(replay.render(SECOND), vec![NEW; SECOND]);
    assert_eq!(replay.acks(), [("old", 1000), ("new", 1000)]);
    assert_eq!(replay.completed, ["old", "new"]);
}

#[test]
fn speech_also_silences_a_reply_waiting_its_turn() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(done("old", "completed"));
    replay.server(created("new"));
    replay.server(audio("new", NEW));
    replay.server(speech_started());
    replay.assert_silent();
    assert_eq!(replay.interrupted, ["old", "new"]);
    assert_eq!(
        replay.acks(),
        [("old", 5)],
        "the second reply was never heard"
    );
}

#[test]
fn failed_decode_does_not_block_the_rest_of_the_reply() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(wav("old"));
    replay.server(audio("old", OLD));
    replay.server(done("old", "completed"));
    let id = replay.decodes.remove(0);
    replay.input(Input::Decoded { id, pcm: None });
    replay.render(2 * SECOND - 128);
    assert_eq!(replay.completed, ["old"]);
    assert_eq!(
        replay.anomalies,
        [Anomaly::UndecodableAudio {
            response_id: "old".into()
        }]
    );
}

#[test]
fn audio_without_a_response_id_is_flagged() {
    let mut replay = Replay::qwen().playing_old();
    let mut anonymous = audio("", LATE);
    anonymous.as_object_mut().unwrap().remove("response_id");
    replay.server(anonymous.clone());
    assert_eq!(replay.buffered(), 2 * SECOND - 128);

    // With every reply interrupted there is nothing safe to attach it to.
    replay.server(speech_started());
    replay.server(anonymous);
    replay.assert_silent();
    let flagged = |assigned_to| Anomaly::UnidentifiedAudio { assigned_to };
    assert_eq!(
        replay.anomalies,
        [flagged(Some("old".into())), flagged(None)]
    );
}

#[test]
fn microphone_uploads_through_an_interruption_and_stops_when_muted() {
    let mut replay = Replay::qwen().playing_old();
    let uploads = |replay: &Replay| {
        let is_append = |e: &&serde_json::Value| e["type"] == "input_audio_buffer.append";
        replay.sent.iter().filter(is_append).count()
    };
    replay.input(Input::Captured(pcm(1)));
    replay.server(speech_started());
    replay.input(Input::Captured(pcm(1)));
    assert_eq!(uploads(&replay), 2);

    replay.input(Input::SetMuted(true));
    replay.input(Input::Captured(pcm(1)));
    assert_eq!(uploads(&replay), 2);

    replay.input(Input::SetMuted(false));
    replay.input(Input::Captured(pcm(1)));
    assert_eq!(uploads(&replay), 3);
}

#[test]
fn acknowledgement_matches_the_web_ui_wire_format() {
    let mut replay = Replay::qwen().playing_old();
    replay.server(speech_started());
    assert_eq!(
        replay.sent,
        [json!({
            "type": "playback.ack",
            "response_id": "old",
            "item_id": "item_old",
            "played_ms": 5,
            "committed_ms": 5,
        })]
    );
}
