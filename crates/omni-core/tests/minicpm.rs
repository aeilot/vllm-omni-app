//! MiniCPM-o native duplex: playback, user interruptions and typed text.

mod support;

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use omni_core::profile::{MiniCpmNative, TextUnavailable};
use omni_core::{Input, Pcm};
use serde_json::{Value, json};
use support::*;

const SECOND: usize = RATE as usize;
const UNIT: usize = 16_000;
const CORRECTION: &str = "Change my destination to Osaka.";

fn mic(samples: std::ops::Range<i16>) -> Input {
    Input::Captured(Pcm {
        samples: samples.collect(),
        sample_rate: 16_000,
    })
}

fn text(reply: bool) -> Input {
    Input::Text {
        text: CORRECTION.into(),
        reply,
    }
}

fn uploaded(events: &[Value]) -> Vec<i16> {
    events
        .iter()
        .filter(|event| event["type"] == "input_audio_buffer.append")
        .flat_map(|event| BASE64.decode(event["audio"].as_str().unwrap()).unwrap())
        .collect::<Vec<u8>>()
        .chunks(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

/// What the model receives, in order.
#[derive(Debug, PartialEq)]
enum Unit {
    Text(String),
    Audio(Vec<i16>),
}

/// Applies the submission rules checked upstream in
/// `tests/engine/duplex/test_text_input.py`: complete audio units go in order,
/// text goes at once, and a partial unit waits for more audio.
fn model_input(events: &[Value]) -> (Vec<Unit>, Vec<i16>) {
    let (mut units, mut partial) = (Vec::new(), Vec::new());
    for event in events {
        match event["type"].as_str().unwrap() {
            "input_audio_buffer.append" => {
                partial.extend(uploaded(std::slice::from_ref(event)));
                while partial.len() >= UNIT {
                    units.push(Unit::Audio(partial.drain(..UNIT).collect()));
                }
            }
            "input.text.append" => {
                units.push(Unit::Text(event["text"].as_str().unwrap().into()));
            }
            other => panic!("text input needs no {other}"),
        }
    }
    (units, partial)
}

/// Ports "MiniCPM retains microphone upload while speaking and acknowledges
/// speaker drain".
#[test]
fn microphone_stays_open_while_the_model_speaks() {
    let mut replay = Replay::minicpm();
    replay.server(json!({"type": "response.speak", "response_id": "r1"}));
    replay.server(audio("r1", NEW));
    assert!(replay.session.microphone_upload_enabled());
    replay.server(audio_done("r1"));
    replay.server(done("r1", "completed"));
    replay.render(SECOND);
    assert_eq!(replay.acks().last(), Some(&("r1", 1000)));
    assert_eq!(replay.completed, ["r1"]);
    assert!(replay.sent_types().iter().all(|t| *t == "playback.ack"));
}

#[test]
fn playback_is_acknowledged_while_a_reply_is_still_playing() {
    let mut replay = Replay::minicpm();
    replay.server(created("r1"));
    replay.server(audio("r1", NEW));
    for _ in 0..6 {
        replay.render(SECOND / 10);
    }
    assert_eq!(replay.acks(), [("r1", 300), ("r1", 600)]);
}

#[test]
fn user_can_stop_a_reply_whether_or_not_generation_finished() {
    for generated in [false, true] {
        let mut replay = Replay::minicpm().playing_old();
        if generated {
            replay.server(done("old", "completed"));
        }
        replay.input(Input::Interrupt);
        replay.assert_silent();
        assert_eq!(
            replay.sent[0],
            json!({"type": "output_audio_buffer.clear", "response_id": "old"})
        );
        assert_eq!(replay.acks(), [("old", 5)]);
        assert!(replay.session.microphone_upload_enabled());

        // The server's own confirmation and leftovers change nothing.
        replay.server(audio("old", LATE));
        replay.server(cleared("old"));
        replay.server(done("old", "cancelled"));
        replay.assert_silent();
        assert_eq!(replay.interrupted, ["old"]);
        assert_eq!(replay.sent.len(), 2);
    }
}

#[test]
fn user_can_stop_a_reply_before_its_first_audio() {
    let mut replay = Replay::minicpm();
    replay.server(json!({"type": "response.speak", "response_id": "r1"}));
    replay.input(Input::Interrupt);
    replay.server(audio("r1", LATE));
    replay.assert_silent();
    assert_eq!(replay.sent_types(), ["output_audio_buffer.clear"]);
}

#[test]
fn stopping_with_nothing_to_stop_sends_nothing() {
    let mut replay = Replay::minicpm();
    replay.input(Input::Interrupt);
    assert!(replay.sent.is_empty());
}

#[test]
fn stopping_clears_the_newest_reply_and_silences_all() {
    let mut replay = Replay::minicpm().playing_old();
    replay.server(done("old", "completed"));
    replay.server(created("new"));
    replay.server(audio("new", NEW));
    replay.input(Input::Interrupt);
    replay.assert_silent();
    assert_eq!(replay.interrupted, ["old", "new"]);
    let clears: Vec<_> = replay
        .sent
        .iter()
        .filter(|event| event["type"] == "output_audio_buffer.clear")
        .map(|event| event["response_id"].as_str().unwrap())
        .collect();
    assert_eq!(clears, ["new"]);
}

#[test]
fn server_cancellation_stops_playback() {
    let mut replay = Replay::minicpm().playing_old();
    replay.server(done("old", "cancelled"));
    replay.assert_silent();
}

#[test]
fn unnamed_clear_confirmation_does_not_stop_the_next_reply() {
    let mut replay = Replay::minicpm().playing_old();
    replay.input(Input::Interrupt);
    replay.server(created("new"));
    replay.server(audio("new", NEW));
    replay.server(json!({"type": "output_audio_buffer.cleared"}));
    assert_eq!((replay.active(), replay.buffered()), (Some("new"), SECOND));
}

#[test]
fn typed_correction_interrupts_before_it_is_sent() {
    let mut replay = Replay::minicpm().playing_old();
    // Hold the player's report: neither event may wait for it.
    replay.hold_reports = true;
    replay.input(text(false));
    assert_eq!(
        replay.sent,
        [
            json!({"type": "output_audio_buffer.clear", "response_id": "old"}),
            json!({"type": "input.text.append", "text": CORRECTION, "force_listen": true}),
        ]
    );
    replay.release_reports();
    replay.assert_silent();
    assert_eq!(replay.acks(), [("old", 5)]);
}

#[test]
fn text_that_wants_an_answer_does_not_force_listening() {
    let mut replay = Replay::minicpm();
    replay.input(text(true));
    assert_eq!(
        replay.sent,
        [json!({"type": "input.text.append", "text": CORRECTION})]
    );
}

#[test]
fn blank_text_does_nothing() {
    let mut replay = Replay::minicpm().playing_old();
    replay.input(Input::Text {
        text: " \n".into(),
        reply: true,
    });
    assert_eq!(replay.active(), Some("old"));
    assert!(replay.sent.is_empty());
}

#[test]
fn text_between_two_parts_of_a_unit_loses_no_samples() {
    let mut replay = Replay::minicpm();
    replay.input(mic(0..8_000));
    replay.input(text(false));
    let (units, partial) = model_input(&replay.sent);
    assert_eq!(units, [Unit::Text(CORRECTION.into())]);
    assert_eq!(partial.len(), 8_000, "the partial unit stays buffered");

    replay.input(mic(8_000..16_000));
    let (units, partial) = model_input(&replay.sent);
    assert_eq!(
        units,
        [
            Unit::Text(CORRECTION.into()),
            Unit::Audio((0..16_000).collect())
        ]
    );
    assert!(partial.is_empty());
}

#[test]
fn complete_unit_reaches_the_model_before_later_text() {
    let mut replay = Replay::minicpm();
    replay.input(mic(0..16_000));
    replay.input(text(false));
    let (units, _) = model_input(&replay.sent);
    assert_eq!(
        units,
        [
            Unit::Audio((0..16_000).collect()),
            Unit::Text(CORRECTION.into())
        ]
    );
}

#[test]
fn unavailable_text_is_rejected_without_interrupting() {
    let mut connecting = Replay::new(MiniCpmNative::default());
    connecting.input(text(false));
    assert_eq!(connecting.rejected, [TextUnavailable::NotReady]);

    let mut qwen = Replay::qwen().playing_old();
    qwen.input(text(false));
    assert_eq!(qwen.rejected, [TextUnavailable::Unverified]);
    assert_eq!(qwen.active(), Some("old"));
    assert!(qwen.sent.is_empty());
}

/// Ports the audio half of "MiniCPM muted microphone sends each fresh camera
/// frame without audio or commit".
#[test]
fn muting_closes_a_partial_unit_with_silence() {
    let mut replay = Replay::minicpm();
    replay.input(mic(1..6_001));
    replay.input(Input::SetMuted(true));
    let mut expected: Vec<i16> = (1..6_001).collect();
    expected.resize(UNIT, 0);
    assert_eq!(uploaded(&replay.sent), expected);

    replay.input(mic(1..100));
    replay.input(Input::SetMuted(true));
    assert_eq!(uploaded(&replay.sent).len(), UNIT, "muted audio leaked");

    // Muting on a unit boundary has nothing to close.
    replay.input(Input::SetMuted(false));
    replay.input(Input::SetMuted(true));
    assert_eq!(uploaded(&replay.sent).len(), UNIT);
}
