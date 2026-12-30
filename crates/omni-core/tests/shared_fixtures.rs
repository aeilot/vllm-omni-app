//! Replays the cases in `fixtures`, which are meant to run unchanged against
//! other clients. `fixtures/README.md` describes the format.

mod support;

use serde_json::{Value, json};
use support::*;

fn frames(step: &Value) -> usize {
    step["frames"].as_u64().expect("a frame count") as usize
}

/// The Web UI's player renders 128 frames at a time, so a fixture has to as well.
fn whole_blocks(step: &Value) -> usize {
    let frames = frames(step);
    assert!(frames > 0 && frames.is_multiple_of(128), "{step}");
    frames
}

fn run(fixture: &Value, variant: &Value) -> Replay {
    let name = variant["name"].as_str().expect("a variant name");
    assert_eq!(
        (&fixture["profile"], &fixture["turn_mode"]),
        (&json!("qwen3-turn"), &json!("vad")),
    );
    assert_eq!(fixture["sample_rate_hz"], RATE);
    let mut replay = Replay::qwen();
    let mut rendered = 0;

    let steps = fixture["steps"].as_array().expect("steps");
    assert!(!steps.is_empty());
    for step in steps {
        match step["do"].as_str().expect("a step") {
            "receive" => replay.server(step["event"].clone()),
            "receive_audio" => {
                let id = step["response_id"].as_str().expect("a response ID");
                replay.server(audio_frames(id, OLD, frames(step)));
            }
            "receive_variant_events" => {
                for event in variant["events"].as_array().expect("events") {
                    replay.server(event.clone());
                }
            }
            "render" => {
                let output = replay.render(whole_blocks(step));
                assert!(output.iter().all(|sample| *sample != 0), "{name}: {step}");
                rendered += output.len();
            }
            "render_silence" => {
                let output = replay.render(whole_blocks(step));
                assert!(output.iter().all(|sample| *sample == 0), "{name}: {step}");
            }
            "expect" => {
                assert!(step.as_object().unwrap().len() > 1, "nothing to expect");
                let acks: Vec<_> = replay
                    .acks()
                    .into_iter()
                    .map(|(id, played_ms)| json!({"response_id": id, "played_ms": played_ms}))
                    .collect();
                for (field, expected) in step.as_object().unwrap() {
                    let actual = match field.as_str() {
                        "do" => continue,
                        "rendered_frames" => json!(rendered),
                        "queued_frames" => json!(replay.buffered()),
                        "acknowledged" => json!(acks),
                        "microphone_open" => json!(replay.session.microphone_upload_enabled()),
                        other => panic!("unknown expectation {other}"),
                    };
                    assert_eq!(actual, *expected, "{name}: {field}");
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    replay
}

/// Also covers the Web UI's "Qwen speech interrupts actual playback after
/// generation completed=...".
#[test]
fn speech_interrupts_a_reply() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/speech_interrupts_reply.json")).unwrap();
    let variants = fixture["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 2);
    for variant in variants {
        let replay = run(&fixture, variant);
        // What the core tells the app is its own business, not the fixture's.
        assert_eq!(replay.interrupted, ["old"]);
        assert!(replay.completed.is_empty());
    }
}
